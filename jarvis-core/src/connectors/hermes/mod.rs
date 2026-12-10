//! Hermes Agent as an optional, isolated background worker.
//!
//! Hermes never runs inside Jarvis's environment and never sees the home folder: it lives
//! in its own Docker container with one data folder and one work folder, published on
//! 127.0.0.1 only, with capped memory, CPU and processes. Jarvis starts the container
//! when there is work and stops it when it has been idle.
//!
//! It can also live on another machine: the same container under rootless Podman, in the
//! home of a dedicated user there, reached only through an SSH tunnel.
//!
//! Nothing here is on by default: turning it on is a choice in the dashboard
//! (`profile.json` → `hermes.enabled`), and turning it off stops the container.

pub mod bridge;
pub mod profile;
pub mod runs;
pub mod skills;

use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::config::HermesConfig;
use crate::events::EventBus;
use crate::runtime::ProfileStore;
use crate::tools::exec::{self, Output, DEPTH_ENV};
use profile::{key_env, model_problem, HermesModel, HermesProfile, PROVIDERS};
use skills::{SkillShelf, CONTAINER_DIR as SKILLS_DIR};

static IMAGE_REF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9./_-]{0,200}@sha256:[0-9a-f]{64}$").expect("valid pattern"));
pub(crate) const HOST_ALIAS: &str = "host.docker.internal";
const LABEL: &str = "app=jarvis-hermes";
/// In the home of the remote user.
const REMOTE_DIR: &str = "jarvis-hermes";
const REMOTE_IDS: (u32, u32) = (10000, 10000);
const SSH_FAILED: i32 = 255;
const MIN_CONTEXT: u32 = 64_000;
/// In `.env`: a second bot from @BotFather, never Jarvis's own.
pub const TELEGRAM_TOKEN_ENV: &str = "HERMES_TELEGRAM_BOT_TOKEN";

/// What each access level lets Hermes do. Voice, desktop control, scheduling and
/// connecting accounts stay with Jarvis, so those toolsets are never listed.
fn toolsets(access: &str) -> &'static [&'static str] {
    match access {
        "browse" => &["web", "browser"],
        "work" => &["web", "file", "terminal", "todo"],
        _ => &["web"],
    }
}

/// Write a file only the user may read, in a folder only the user may open.
pub fn private_write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;
    }
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    file.write_all(text.as_bytes())?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

/// One argument for a POSIX shell (as Python's `shlex.quote`).
fn shell_quote(word: &str) -> String {
    let safe = |c: char| c.is_alphanumeric() || "_@%+=:,./-".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\"'\"'"))
    }
}

fn shell_join(words: &[String]) -> String {
    words.iter().map(|w| shell_quote(w)).collect::<Vec<_>>().join(" ")
}

fn env_value(key: &str) -> String {
    std::env::var(key).unwrap_or_default().trim().trim_matches(|c| c == '\'' || c == '"').to_string()
}

/// Hermes's own config: every approval reaches the user, nothing is learnt silently.
pub fn hermes_config(options: &HermesProfile, usable: &[&HermesModel], skills: bool) -> Value {
    let routes: Vec<Map<String, Value>> = usable
        .iter()
        .map(|entry| {
            let mut route = Map::new();
            route.insert("provider".into(), json!(entry.provider));
            route.insert("model".into(), json!(entry.model));
            if entry.provider == "custom" {
                route.insert("base_url".into(), json!(entry.base_url));
                route.insert("key_env".into(), json!(key_env("custom")));
            }
            route
        })
        .collect();
    let (first, rest) = routes.split_first().map_or((Map::new(), &[][..]), |(f, r)| (f.clone(), r));
    let mut model: Map<String, Value> = first.into_iter().map(|(k, v)| (if k == "model" { "default".into() } else { k }, v)).collect();
    if model.get("provider") == Some(&json!("custom")) {
        // What Hermes needs at least; it guesses 256k.
        model.insert("context_length".into(), json!(MIN_CONTEXT));
    }
    let mut skills_config = json!({"write_approval": true});
    if skills {
        // The skills you chose are mounted read-only: writing one fails, as it should.
        skills_config["external_dirs"] = json!([SKILLS_DIR]);
    }
    let mut api_toolsets: Vec<&str> = toolsets(&options.access).to_vec();
    api_toolsets.push("no_mcp");
    let mut config = json!({
        "model": model,
        // Hermes walks this list in order when a model cannot answer, and begins again with
        // the first one in the next task.
        "fallback_providers": rest,
        "agent": {
            "max_turns": options.max_turns,
            // Hermes also counts every move to the next model against this limit: below the
            // length of the list it gives up before reaching the end.
            "api_max_retries": rest.len().max(3),
            "auto_recovery_cycles": 1,
        },
        // A title nobody reads would cost one model request per task.
        "auxiliary": {"title_generation": {"model_upgrade_enabled": false}},
        "approvals": {
            "mode": "manual", "timeout": 120, "single_query_mode": "deny", "cron_mode": "deny",
            "unattended_mode": "deny", "approvers": [],
        },
        "memory": {"write_approval": true},
        "skills": skills_config,
        "checkpoints": {"enabled": true},
        "terminal": {"backend": "local", "cwd": "/work"},
        "platform_toolsets": {"api_server": api_toolsets},
    });
    if !options.telegram_users.is_empty() {
        // From the phone: web only, whatever the access level. Messages pass through
        // Telegram's servers without end-to-end encryption.
        config["platform_toolsets"]["telegram"] = json!(["web", "no_mcp"]);
    }
    let custom: Vec<Value> = rest
        .iter()
        .filter(|r| r.get("provider") == Some(&json!("custom")))
        .enumerate()
        .map(|(index, r)| {
            let model = r["model"].as_str().unwrap_or("");
            json!({
                "name": format!("jarvis-{index}"), "base_url": r["base_url"], "key_env": r["key_env"],
                "models": {model: {"context_length": MIN_CONTEXT}},
            })
        })
        .collect();
    if !custom.is_empty() {
        config["custom_providers"] = json!(custom);
    }
    config
}

pub struct HermesService {
    pub cfg: HermesConfig,
    profile: ProfileStore,
    bus: Option<EventBus>,
    pub root: PathBuf,
    work: PathBuf,
    /// One start or stop at a time.
    lock: tokio::sync::Mutex<()>,
    idle: Mutex<Option<tokio::task::JoinHandle<()>>>,
    install_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The SSH tunnel to the other machine, and where it goes.
    tunnel: tokio::sync::Mutex<Option<(tokio::process::Child, String)>>,
    remote_home: Mutex<String>,
    /// "" | installing | starting | stopping
    phase: Mutex<String>,
    error: Mutex<String>,
    http: reqwest::Client,
}

impl HermesService {
    pub fn new(cfg: HermesConfig, data: &Path, bus: Option<EventBus>) -> Arc<Self> {
        let root = data.join("hermes");
        Arc::new(Self {
            cfg, profile: ProfileStore::new(data), bus, work: root.join("work"), root,
            lock: tokio::sync::Mutex::new(()), idle: Mutex::default(), install_task: Mutex::default(),
            tunnel: tokio::sync::Mutex::new(None), remote_home: Mutex::default(), phase: Mutex::default(),
            error: Mutex::default(), http: reqwest::Client::new(),
        })
    }

    // -- choices ---------------------------------------------------------------------

    pub fn options(&self) -> HermesProfile {
        HermesProfile::from_value(&self.profile.load()["hermes"])
    }

    /// Change some choices; what is saved is what was read back, so bad values are fixed.
    pub fn update_options(&self, changes: &Map<String, Value>) -> Result<HermesProfile, String> {
        let mut raw = self.profile.load()["hermes"].clone();
        if !raw.is_object() {
            raw = json!({});
        }
        raw.as_object_mut().expect("an object").extend(changes.clone());
        let options = HermesProfile::from_value(&raw);
        self.profile.update(&[("hermes", options.to_value())]).map_err(|e| e.to_string())?;
        Ok(options)
    }

    /// Why Hermes cannot run with the current choices ("" when it can).
    pub fn problem(&self) -> String {
        let options = self.options();
        let place = self.place_problem(&options);
        if !place.is_empty() {
            return place;
        }
        let wanted: Vec<&HermesModel> = options.models.iter().filter(|m| m.enabled).collect();
        let Some(first) = wanted.first() else { return "أضف نموذجًا واحدًا على الأقل في إعدادات Hermes.".into() };
        // They share one key, and a key made for one server must not reach another.
        let mut urls: Vec<&str> = wanted.iter().filter(|m| m.provider == "custom").map(|m| m.base_url.as_str()).collect();
        urls.dedup();
        if urls.len() > 1 {
            return "النماذج المخصصة تتشارك مفتاحًا واحدًا، فاستخدم لها رابطًا واحدًا.".into();
        }
        if options.usable_models().is_empty() { model_problem(first) } else { String::new() }
    }

    pub fn telegram_problem(&self) -> String {
        if self.options().telegram_users.is_empty() {
            return String::new();
        }
        let token = env_value(TELEGRAM_TOKEN_ENV);
        if token.is_empty() {
            return format!("لاستخدام Telegram مع Hermes أضف {TELEGRAM_TOKEN_ENV} إلى .env (بوت جديد من BotFather).");
        }
        if token == env_value("TELEGRAM_BOT_TOKEN") {
            return "بوت Hermes يجب أن يكون غير بوت Jarvis، وإلا تضيع الرسائل بينهما.".into();
        }
        String::new()
    }

    fn telegram_ready(&self) -> bool {
        let options = self.options();
        options.enabled && !options.telegram_users.is_empty() && self.telegram_problem().is_empty()
    }

    // -- where it runs ---------------------------------------------------------------

    pub fn remote(&self) -> bool {
        self.options().place == "remote"
    }

    fn ssh_key(&self) -> PathBuf {
        crate::tools::paths::expand(&self.cfg.ssh_key)
    }

    fn place_problem(&self, options: &HermesProfile) -> String {
        if options.place == "local" {
            return if exec::which("docker").is_some() { String::new() } else { "Docker غير مثبت.".into() };
        }
        if options.remote.is_empty() {
            return "اكتب عنوان الجهاز الآخر بصيغة user@host.".into();
        }
        if exec::which("ssh").is_none() {
            return "ssh غير مثبت.".into();
        }
        if !self.ssh_key().is_file() {
            return format!("مفتاح SSH غير موجود: {}", self.cfg.ssh_key);
        }
        String::new()
    }

    fn ssh(&self, extra: &[&str]) -> Vec<String> {
        let forwarding = if extra.is_empty() { "yes" } else { "no" };
        let mut argv: Vec<String> = vec!["ssh".into(), "-i".into(), self.ssh_key().to_string_lossy().into()];
        // Only this key, no prompts, only a host whose key is already known, and nothing
        // of this machine (agent, display) is offered to the other one.
        for option in ["IdentitiesOnly=yes", "BatchMode=yes", "StrictHostKeyChecking=yes", "ForwardAgent=no",
            "ForwardX11=no", &format!("ClearAllForwardings={forwarding}"), "ConnectTimeout=8",
            "ServerAliveInterval=15", "ServerAliveCountMax=3"] {
            argv.extend(["-o".to_string(), option.to_string()]);
        }
        argv.extend(extra.iter().map(|s| s.to_string()));
        argv.extend(["--".to_string(), self.options().remote]);
        argv
    }

    async fn on_remote(&self, command: &str, seconds: f64, stdin: Option<&str>) -> Output {
        let mut argv = self.ssh(&[]);
        argv.push(command.into());
        exec::run(&argv, Duration::from_secs_f64(seconds), None, stdin, None).await
    }

    fn unreachable(detail: &str) -> String {
        let low = detail.to_lowercase();
        if low.contains("permission denied") {
            "الجهاز الآخر رفض مفتاح SSH.".into()
        } else if low.contains("host key") {
            "هوية الجهاز الآخر غير معروفة أو تغيّرت. اتصل به مرة من الطرفية وتحقق منها.".into()
        } else {
            "لا يمكن الوصول إلى الجهاز الآخر. تأكد أنه مشغّل ومتصل بالشبكة.".into()
        }
    }

    async fn home(&self) -> Result<String, String> {
        let known = self.remote_home.lock().unwrap().clone();
        if !known.is_empty() {
            return Ok(known);
        }
        let out = self.on_remote("printf %s \"$HOME\"", 30.0, None).await;
        if out.code != 0 || !out.stdout.starts_with('/') {
            return Err(Self::unreachable(if out.stderr.is_empty() { &out.stdout } else { &out.stderr }));
        }
        *self.remote_home.lock().unwrap() = out.stdout.trim().to_string();
        Ok(out.stdout.trim().to_string())
    }

    /// Forward the local port to the container's port on the other machine's loopback.
    async fn open_tunnel(&self) -> Result<(), String> {
        let target = self.options().remote;
        let mut tunnel = self.tunnel.lock().await;
        if let Some((child, to)) = tunnel.as_mut() {
            if *to == target && child.try_wait().ok().flatten().is_none() {
                return Ok(());
            }
        }
        *tunnel = None; // kill_on_drop closes the old one
        let forward = format!("127.0.0.1:{0}:127.0.0.1:{0}", self.cfg.port);
        // "cat" waits on our pipe: if Jarvis dies, the pipe closes and so does the tunnel.
        let mut argv = self.ssh(&["-o", "ExitOnForwardFailure=yes", "-L", &forward]);
        argv.push("cat".into());
        let mut child = tokio::process::Command::new(&argv[0])
            .args(&argv[1..])
            .env_clear()
            .envs(exec::safe_env(&[]))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "تعذّر فتح نفق SSH إلى الجهاز الآخر.".to_string())?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        if child.try_wait().ok().flatten().is_some() {
            return Err("تعذّر فتح نفق SSH إلى الجهاز الآخر.".into());
        }
        *tunnel = Some((child, target));
        Ok(())
    }

    async fn close_tunnel(&self) {
        if let Some((mut child, _)) = self.tunnel.lock().await.take() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
        }
    }

    // -- files -----------------------------------------------------------------------

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.cfg.port)
    }

    /// The key only this Jarvis gives its container (kept outside the mounted folders).
    pub fn api_key(&self) -> String {
        let path = self.root.join("api.key");
        if let Ok(key) = std::fs::read_to_string(&path) {
            if key.trim().len() >= 32 {
                return key.trim().to_string();
            }
        }
        let bytes: [u8; 32] = rand::random();
        let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        if let Err(e) = private_write(&path, &key) {
            tracing::warn!("saving the Hermes key failed: {e}");
        }
        key
    }

    fn skills_mount(&self, options: &HermesProfile) -> Option<PathBuf> {
        // Only on this machine: the copies are not sent to a remote one.
        (options.place == "local").then(|| SkillShelf::new(&self.root).mount()).flatten()
    }

    fn config_text(&self, options: &HermesProfile) -> String {
        // JSON is valid YAML.
        let config = hermes_config(options, &options.usable_models(), self.skills_mount(options).is_some());
        format!("{}\n", serde_json::to_string_pretty(&config).unwrap_or_default())
    }

    fn env_text(&self, options: &HermesProfile) -> String {
        // Local: files stay owned by the user. Rootless Podman: the image's own user, which
        // is a subordinate id there (mapping it to the login user copies the whole image).
        // SAFETY: getuid and getgid only read the process's ids.
        let (uid, gid) = if options.place == "local" { unsafe { (libc::getuid(), libc::getgid()) } } else { REMOTE_IDS };
        let mut env: Vec<(String, String)> = vec![
            ("API_SERVER_ENABLED".into(), "true".into()),
            // Inside the container; published on loopback.
            ("API_SERVER_HOST".into(), "0.0.0.0".into()),
            ("API_SERVER_PORT".into(), "8642".into()),
            ("API_SERVER_KEY".into(), self.api_key()),
            ("HERMES_WRITE_SAFE_ROOT".into(), "/work".into()),
            // Anything it reaches of Jarvis knows it came through an agent.
            (DEPTH_ENV.into(), "1".into()),
            ("HERMES_UID".into(), uid.to_string()),
            ("HERMES_GID".into(), gid.to_string()),
        ];
        // Hermes's own bot, never Jarvis's (two programs polling one bot steal its messages).
        let token = env_value(TELEGRAM_TOKEN_ENV);
        if !options.telegram_users.is_empty() && !token.is_empty() && self.telegram_problem().is_empty() {
            env.push(("TELEGRAM_BOT_TOKEN".into(), token));
            env.push(("TELEGRAM_ALLOWED_USERS".into(), options.telegram_users.join(",")));
        }
        // Only the keys of the listed models enter the container, never the whole environment.
        let mut keys: Vec<&str> = options.usable_models().iter().map(|m| key_env(&m.provider)).collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            let value = std::env::var(key).unwrap_or_default().trim().to_string();
            env.push((key.into(), if value.is_empty() { "none".into() } else { value }));
        }
        env.iter().filter(|(_, v)| !v.contains('\n')).map(|(k, v)| format!("{k}={v}\n")).collect()
    }

    fn write_files(&self, options: &HermesProfile) -> std::io::Result<PathBuf> {
        for folder in [&self.root, &self.root.join("data"), &self.work] {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
        }
        private_write(&self.root.join("config.yaml"), &self.config_text(options))?;
        private_write(&self.root.join("container.env"), &self.env_text(options))?;
        Ok(self.root.join("container.env"))
    }

    /// Create the folders and files over SSH (contents on stdin, never as arguments).
    async fn write_remote_files(&self, options: &HermesProfile) -> Result<String, String> {
        let root = format!("{}/{REMOTE_DIR}", self.home().await?);
        let quoted = shell_quote(&root);
        let (uid, gid) = REMOTE_IDS;
        let steps: Vec<(String, Option<String>)> = vec![
            (format!("umask 077; mkdir -p {quoted}/data {quoted}/work"), None),
            (format!("podman unshare chown {uid}:{gid} {quoted}/data {quoted}/work"), None),
            (format!("umask 077; cat > {quoted}/config.yaml"), Some(self.config_text(options))),
            (format!("umask 077; cat > {quoted}/container.env"), Some(self.env_text(options))),
            // Readable by the container's user, writable by nobody in it: without this Hermes
            // would fall back to its own defaults, which approve commands by themselves. It
            // holds no secret and its folder is closed to everyone else on that machine.
            (format!("chmod 644 {quoted}/config.yaml"), None),
        ];
        for (command, stdin) in steps {
            let out = self.on_remote(&command, 30.0, stdin.as_deref()).await;
            if out.code == SSH_FAILED {
                return Err(Self::unreachable(&out.stderr));
            }
            if out.code != 0 {
                let detail: String = (if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).chars().take(200).collect();
                return Err(format!("تعذّر تجهيز الملفات على الجهاز الآخر: {detail}"));
            }
        }
        Ok(root)
    }

    pub fn run_command(&self, options: &HermesProfile, env_file: &str, root: &str) -> Vec<String> {
        let local = options.place == "local";
        let base = if root.is_empty() { self.root.to_string_lossy().into_owned() } else { root.to_string() };
        let mut command: Vec<String> = [
            if local { "docker" } else { "podman" }, "run", "--detach",
            "--name", &self.cfg.container, "--label", LABEL, "--restart", "no",
            "--publish", &format!("127.0.0.1:{}:8642", self.cfg.port),
            "--env-file", env_file,
            "--volume", &format!("{base}/data:/opt/data"),
            "--volume", &format!("{base}/config.yaml:/opt/data/config.yaml:ro"),
            "--volume", &format!("{base}/work:/work"),
        ]
        .map(String::from)
        .to_vec();
        if let Some(shelf) = self.skills_mount(options) {
            command.extend(["--volume".into(), format!("{}:{SKILLS_DIR}:ro", shelf.display())]);
        }
        let memory = format!("{}g", options.memory_gb);
        command.extend([
            "--memory", &memory, "--memory-swap", &memory, "--cpus", &options.cpus.to_string(),
            "--pids-limit", "512", "--security-opt", "no-new-privileges",
        ].map(String::from));
        if options.access == "browse" {
            command.extend(["--shm-size".into(), "512m".into()]);
        }
        let alias = options.usable_models().iter().any(|m| url_host(&m.base_url) == HOST_ALIAS);
        if alias && local {
            command.extend(["--add-host".into(), format!("{HOST_ALIAS}:host-gateway")]);
        }
        let pinned = self.pinned();
        command.push(if local { pinned } else { format!("docker.io/{pinned}") });
        command.extend(["gateway".into(), "run".into()]);
        command
    }

    // -- docker ----------------------------------------------------------------------

    /// Docker here, or Podman (the same commands) on the other machine.
    async fn docker(&self, args: &[&str], seconds: f64) -> Result<Output, String> {
        if !self.remote() {
            let mut argv = vec!["docker".to_string()];
            argv.extend(args.iter().map(|a| a.to_string()));
            return Ok(exec::run(&argv, Duration::from_secs_f64(seconds), None, None, None).await);
        }
        let mut words = vec!["podman".to_string()];
        words.extend(args.iter().map(|a| a.to_string()));
        let out = self.on_remote(&shell_join(&words), seconds, None).await;
        if out.code == SSH_FAILED {
            return Err(Self::unreachable(&out.stderr));
        }
        Ok(out)
    }

    fn pins(&self) -> Value {
        std::fs::read_to_string(self.root.join("image.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}))
    }

    fn pin(&self, image: &str, previous: &str) -> Result<(), String> {
        private_write(&self.root.join("image.json"), &format!("{}\n", json!({"image": image, "previous": previous})))
            .map_err(|e| e.to_string())
    }

    /// The image in use: jarvis.toml's, or the one an update moved to.
    pub fn pinned(&self) -> String {
        let saved = self.pins()["image"].as_str().unwrap_or("").to_string();
        if IMAGE_REF.is_match(&saved) { saved } else { self.cfg.image.clone() }
    }

    fn image(&self) -> String {
        // Podman has no default registry.
        if self.remote() { format!("docker.io/{}", self.pinned()) } else { self.pinned() }
    }

    /// Move to another pinned image: back up, download, restart, check; back to the old one
    /// on failure.
    pub async fn update(self: &Arc<Self>, reference: &str) -> Result<Value, String> {
        let mut reference = reference.trim().to_string();
        if reference.starts_with("sha256:") {
            let current = self.pinned();
            reference = format!("{}@{reference}", current.split('@').next().unwrap_or(""));
        }
        if !IMAGE_REF.is_match(&reference) {
            return Err("اكتب الصورة مثبّتة بالبصمة: nousresearch/hermes-agent@sha256:…".into());
        }
        let previous = self.pinned();
        if reference == previous {
            return Ok(json!({"image": reference, "changed": false}));
        }
        // Memory, profile and notes as they were, in case the new image goes wrong.
        let data = self.root.parent().map(Path::to_path_buf).unwrap_or_default();
        let saved = tokio::task::spawn_blocking(move || crate::backup::create(&data, "", "before-hermes-update"))
            .await
            .map_err(|e| e.to_string())??;
        let was_running = self.options().enabled && self.running().await?;
        self.pin(&reference, &previous)?;
        let moved = async {
            self.install().await?;
            if was_running {
                self.stop().await;
                self.ensure().await?;
            }
            Ok::<(), String>(())
        }
        .await;
        if let Err(e) = moved {
            self.pin(&previous, "")?;
            if was_running {
                self.stop().await;
                let _ = self.ensure().await;
            }
            return Err(format!("فشل التحديث فرجعت إلى الصورة السابقة: {e}"));
        }
        let backup = saved.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(json!({"image": reference, "previous": previous, "changed": true, "backup": backup}))
    }

    /// Back to the image used before the last update.
    pub async fn rollback(self: &Arc<Self>) -> Result<Value, String> {
        let previous = self.pins()["previous"].as_str().unwrap_or("").to_string();
        if !IMAGE_REF.is_match(&previous) {
            return Err("لا توجد صورة سابقة للرجوع إليها.".into());
        }
        let current = self.pinned();
        let was_running = self.options().enabled && self.running().await?;
        self.pin(&previous, &current)?;
        if !self.installed().await? {
            self.install().await?;
        }
        if was_running {
            self.stop().await;
            self.ensure().await?;
        }
        Ok(json!({"image": previous, "previous": current}))
    }

    async fn installed(&self) -> Result<bool, String> {
        let image = self.image();
        Ok(self.docker(&["image", "inspect", "--format", "{{.Id}}", &image], 30.0).await?.code == 0)
    }

    async fn running(&self) -> Result<bool, String> {
        let out = self.docker(&["container", "inspect", "--format", "{{.State.Running}}", &self.cfg.container], 30.0).await?;
        Ok(out.code == 0 && out.stdout.trim() == "true")
    }

    async fn healthy(&self) -> bool {
        let url = format!("{}/health", self.base_url());
        matches!(self.http.get(url).timeout(Duration::from_secs(3)).send().await, Ok(r) if r.status().is_success())
    }

    /// Healthy *and* ours: it accepts the key only this Jarvis gave its container.
    async fn answers(&self) -> bool {
        if !self.healthy().await {
            return false;
        }
        let url = format!("{}/v1/capabilities", self.base_url());
        let sent = self.http.get(url).bearer_auth(self.api_key()).timeout(Duration::from_secs(10)).send().await;
        matches!(sent, Ok(r) if r.status().as_u16() == 200)
    }

    async fn free_gb(&self) -> Result<f64, String> {
        if self.remote() {
            let out = self.on_remote("df -Pk \"$HOME\" | tail -1", 30.0, None).await;
            if out.code != 0 {
                return Err(Self::unreachable(&out.stderr));
            }
            let kib: f64 = out.stdout.split_whitespace().nth(3).and_then(|v| v.parse().ok()).unwrap_or(0.0);
            return Ok(kib / 1024f64.powi(2));
        }
        // Images live with the Docker daemon, which may be another disk than the data folder.
        let space = crate::tools::system::disk_space(Path::new("/var/lib/docker"))
            .or_else(|| crate::tools::system::disk_space(Path::new("/")))
            .unwrap_or_default();
        Ok(space.available as f64 / 1024f64.powi(3))
    }

    pub async fn status(&self) -> Value {
        let options = self.options();
        let usable = self.place_problem(&options).is_empty();
        let (mut installed, mut up, mut ready, mut free, mut unreachable) = (false, false, false, 0.0, String::new());
        // Off on the other machine: do not wake the network for a settings page.
        if usable && (options.enabled || options.place != "remote") {
            let probe = async {
                installed = self.installed().await?;
                free = self.free_gb().await?;
                up = installed && self.running().await?;
                ready = up && self.healthy().await;
                Ok::<(), String>(())
            };
            if let Err(e) = probe.await {
                unreachable = e;
            }
        }
        let phase = self.phase.lock().unwrap().clone();
        let problem = self.problem();
        let state = if !phase.is_empty() {
            phase.as_str()
        } else if !options.enabled {
            "off"
        } else if !unreachable.is_empty() {
            "unreachable"
        } else if !installed {
            "not_installed"
        } else if !problem.is_empty() {
            "needs_setup"
        } else if ready {
            "ready"
        } else if up {
            "starting"
        } else {
            "sleeping"
        };
        let mut shown = options.to_value();
        shown.as_object_mut().expect("an object").remove("enabled");
        let providers: Map<String, Value> = PROVIDERS
            .iter()
            .map(|(name, key)| ((*name).into(), json!({"key": key, "ready": std::env::var(key).is_ok_and(|v| !v.trim().is_empty())})))
            .collect();
        let work_folder = if options.place == "remote" { format!("{}:{REMOTE_DIR}/work", options.remote) } else { self.work.to_string_lossy().into_owned() };
        json!({
            "state": state, "enabled": options.enabled, "installed": installed, "running": up,
            "problem": if unreachable.is_empty() { problem } else { unreachable },
            "error": *self.error.lock().unwrap(), "free_gb": (free * 10.0).round() / 10.0,
            "work_folder": work_folder, "options": shown,
            "model_problems": options.models.iter().map(model_problem).collect::<Vec<_>>(),
            "providers": providers,
        })
    }

    pub async fn publish(&self) {
        if let Some(bus) = &self.bus {
            bus.publish("hermes_state", json!({"status": self.status().await}));
        }
    }

    /// Shown until the guard is dropped, even when the work is cancelled half-way.
    fn phase(&self, phase: &str) -> PhaseGuard<'_> {
        *self.phase.lock().unwrap() = phase.into();
        PhaseGuard(self)
    }

    fn set_error(&self, error: &str) {
        *self.error.lock().unwrap() = error.into();
    }

    // -- install ---------------------------------------------------------------------

    /// Download the pinned image (about 1.2 GB compressed).
    pub async fn install(&self) -> Result<(), String> {
        let problem = self.place_problem(&self.options());
        if !problem.is_empty() {
            return Err(problem);
        }
        if self.installed().await? {
            return Ok(());
        }
        let free = self.free_gb().await?;
        if free < self.cfg.min_free_gb {
            return Err(format!("المساحة المتاحة {free:.1} GB، والمطلوب {:.0} GB.", self.cfg.min_free_gb));
        }
        let phase = self.phase("installing");
        self.set_error("");
        self.publish().await;
        let image = self.image();
        let pulled = self.docker(&["pull", "--quiet", &image], 3600.0).await;
        let result = match pulled {
            Ok(out) if out.code == 0 => Ok(()),
            Ok(out) => {
                let detail: String = [out.stderr.as_str(), out.stdout.as_str(), "docker pull failed"]
                    .into_iter().find(|s| !s.is_empty()).unwrap_or("").chars().take(300).collect();
                self.set_error(&detail);
                Err(format!("فشل تنزيل Hermes: {detail}"))
            }
            Err(e) => Err(e),
        };
        drop(phase);
        self.publish().await;
        result
    }

    pub fn install_in_background(self: &Arc<Self>) {
        let mut task = self.install_task.lock().unwrap();
        if task.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        let me = self.clone();
        *task = Some(tokio::spawn(async move {
            if let Err(e) = me.install().await {
                me.set_error(&e);
                me.publish().await;
            }
        }));
    }

    // -- start / stop ----------------------------------------------------------------

    /// Make sure the container answers; start it when it is asleep.
    pub async fn ensure(&self) -> Result<(), String> {
        let _one = self.lock.lock().await;
        self.cancel_idle();
        let options = self.options();
        if !options.enabled {
            return Err("Hermes مطفأ. شغّله من الإعدادات ← Hermes.".into());
        }
        let problem = self.problem();
        if !problem.is_empty() {
            return Err(problem);
        }
        if !self.installed().await? {
            return Err("Hermes غير مثبت. اضغط «تثبيت» في الإعدادات ← Hermes.".into());
        }
        if self.running().await? {
            if self.remote() {
                self.open_tunnel().await?;
            }
            if self.answers().await {
                return Ok(());
            }
        }
        let phase = self.phase("starting");
        self.set_error("");
        self.publish().await;
        let started = self.start(&options).await;
        if let Err(e) = &started {
            self.set_error(e);
            self.close_tunnel().await;
        }
        drop(phase);
        self.publish().await;
        started
    }

    async fn start(&self, options: &HermesProfile) -> Result<(), String> {
        let container = self.cfg.container.clone();
        self.docker(&["rm", "--force", &container], 30.0).await?;
        let out = if self.remote() {
            let root = self.write_remote_files(options).await?;
            let command = self.run_command(options, &format!("{root}/container.env"), &root);
            self.on_remote(&shell_join(&command), 120.0, None).await
        } else {
            let env_file = self.write_files(options).map_err(|e| e.to_string())?;
            let command = self.run_command(options, &env_file.to_string_lossy(), "");
            exec::run(&command, Duration::from_secs(60), None, None, None).await
        };
        if out.code != 0 {
            self.docker(&["rm", "--force", &container], 30.0).await?;
            let detail: String = (if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).chars().take(300).collect();
            return Err(format!("تعذّر تشغيل Hermes: {detail}"));
        }
        if self.remote() {
            self.open_tunnel().await?;
        }
        let patience = if self.remote() { self.cfg.remote_start_timeout } else { self.cfg.start_timeout };
        let deadline = Instant::now() + Duration::from_secs_f64(patience);
        while Instant::now() < deadline {
            if self.answers().await {
                return Ok(());
            }
            if !self.running().await? {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let tail = self.logs(15).await;
        self.docker(&["rm", "--force", &container], 30.0).await?;
        let skip = tail.chars().count().saturating_sub(600);
        Err(format!("Hermes لم يصبح جاهزًا. آخر السجل:\n{}", tail.chars().skip(skip).collect::<String>()))
    }

    pub async fn stop(&self) {
        let _one = self.lock.lock().await;
        self.cancel_idle();
        if !self.place_problem(&self.options()).is_empty() {
            return;
        }
        let phase = self.phase("stopping");
        self.set_error("");
        let container = self.cfg.container.clone();
        let stopped = async {
            self.docker(&["stop", "--time", "10", &container], 60.0).await?;
            self.docker(&["rm", "--force", &container], 60.0).await?;
            // The env file holds the model keys.
            if self.remote() {
                self.on_remote(&format!("rm -f \"$HOME\"/{REMOTE_DIR}/container.env"), 30.0, None).await;
            }
            let _ = std::fs::remove_file(self.root.join("container.env"));
            Ok::<(), String>(())
        }
        .await;
        if let Err(e) = stopped {
            // The other machine cannot be reached: nothing here keeps running, but say
            // that the container there may.
            self.set_error(&format!("{e} قد تكون حاوية Hermes ما زالت تعمل هناك."));
        }
        self.close_tunnel().await;
        drop(phase);
        self.publish().await;
    }

    pub async fn logs(&self, lines: usize) -> String {
        let count = lines.to_string();
        match self.docker(&["logs", "--tail", &count, &self.cfg.container], 40.0).await {
            Ok(out) if out.code == 0 => [out.stdout, out.stderr].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n"),
            Ok(out) => out.stderr,
            Err(e) => e,
        }
    }

    // -- idle ------------------------------------------------------------------------

    fn cancel_idle(&self) {
        if let Some(task) = self.idle.lock().unwrap().take() {
            task.abort();
        }
    }

    /// Stop the container after the chosen quiet time (frees RAM and CPU).
    pub fn sleep_when_idle(self: &Arc<Self>) {
        self.cancel_idle();
        if self.telegram_ready() {
            return; // it is the phone's way in: it stays up while Jarvis runs
        }
        let delay = Duration::from_secs(u64::from(self.options().idle_minutes) * 60);
        let me = self.clone();
        *self.idle.lock().unwrap() = Some(tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            // Its own handle is let go first, so stopping does not abort this very task.
            me.idle.lock().unwrap().take();
            me.stop().await;
        }));
    }

    /// Jarvis is shutting down: its worker goes too.
    pub async fn close(&self) {
        if let Some(task) = self.install_task.lock().unwrap().take() {
            task.abort();
        }
        self.cancel_idle();
        let options = self.options();
        if options.enabled && self.place_problem(&options).is_empty() {
            match self.running().await {
                Ok(true) => self.stop().await,
                Ok(false) => {}
                Err(e) => tracing::warn!("hermes was not stopped: {e}"),
            }
        }
        self.close_tunnel().await;
    }
}

struct PhaseGuard<'a>(&'a HermesService);

impl Drop for PhaseGuard<'_> {
    fn drop(&mut self) {
        self.0.phase.lock().unwrap().clear();
    }
}

fn url_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    host.split(':').next().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_config_matches_jarvis() {
        let fixture: Value = serde_json::from_str(include_str!("../../../tests/data/hermes_config_cases.json")).unwrap();
        // The fixture was made with keys for openrouter and deepseek only.
        let has_key = |m: &HermesModel| m.provider == "custom" && !m.base_url.is_empty() || ["openrouter", "deepseek"].contains(&m.provider.as_str());
        for case in fixture["cases"].as_array().unwrap() {
            let options = HermesProfile::from_value(&case["profile"]);
            let usable: Vec<&HermesModel> = options.models.iter().filter(|m| m.enabled && has_key(m)).collect();
            let config = hermes_config(&options, &usable, case["skills"] == true);
            assert_eq!(config, case["config"], "{}", case["profile"]);
        }
    }

    #[test]
    fn the_container_is_locked_down() {
        let data = tempfile::tempdir().unwrap();
        let service = HermesService::new(HermesConfig::default(), data.path(), None);
        let options = HermesProfile::from_value(&json!({"access": "browse", "memory_gb": 3}));
        let command = service.run_command(&options, "/x/container.env", "");
        let text = command.join(" ");
        assert!(command.starts_with(&["docker".into(), "run".into(), "--detach".into()]));
        assert!(text.contains("--publish 127.0.0.1:8642:8642") && text.contains("--memory 3g --memory-swap 3g"));
        assert!(text.contains("--security-opt no-new-privileges") && text.contains("--shm-size 512m"));
        assert!(command.ends_with(&[HermesConfig::default().image, "gateway".into(), "run".into()]));
        assert_eq!(url_host("http://user@host.docker.internal:8080/v1"), "host.docker.internal");
    }

    #[test]
    fn remote_commands_are_quoted() {
        assert_eq!(shell_quote("plain/path-1.2"), "plain/path-1.2");
        assert_eq!(shell_quote("it's here"), "'it'\"'\"'s here'");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_join(&["podman".into(), "logs".into(), "a b".into()]), "podman logs 'a b'");
    }

    #[test]
    fn images_must_be_pinned_by_digest() {
        assert!(IMAGE_REF.is_match(&HermesConfig::default().image));
        assert!(!IMAGE_REF.is_match("nousresearch/hermes-agent:latest"));
    }
}
