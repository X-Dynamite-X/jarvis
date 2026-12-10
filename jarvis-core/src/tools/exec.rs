//! Running programs: a clean environment, a real timeout, the whole process tree stopped,
//! and an optional bubblewrap sandbox.
//!
//! Children never inherit the API keys loaded from `.env`: they get only the variables a
//! desktop session needs (`safe_env`). Each program runs in its own process group, so a
//! timeout or a cancel stops everything it started.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const BASE_NAMES: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "LANGUAGE", "TERM", "COLORTERM", "TZ",
    "TMPDIR", "PWD", "HOSTNAME", "EDITOR", "VISUAL", "PAGER", "NO_COLOR", "DISPLAY",
    "WAYLAND_DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "PULSE_SERVER",
    "PULSE_COOKIE", "PIPEWIRE_RUNTIME_DIR", "SESSION_MANAGER", "DESKTOP_SESSION", "XMODIFIERS",
    "SSH_AUTH_SOCK", "GPG_AGENT_INFO", "GNUPGHOME", "AT_SPI_BUS_ADDRESS", "QT_ACCESSIBILITY",
    "http_proxy", "https_proxy", "no_proxy", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY",
];
const BASE_PREFIXES: &[&str] = &["LC_", "XDG_", "GTK_", "GDK_", "QT_", "KDE_"];
static SECRET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)KEY|TOKEN|SECRET|PASSW|PASSPHRASE|CREDENTIAL|COOKIE|PRIVATE").unwrap());
static PASSTHROUGH: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());
pub const DEPTH_ENV: &str = "JARVIS_CALL_DEPTH";

pub fn configure_passthrough(names: &[String]) {
    *PASSTHROUGH.write().unwrap() = names.iter().map(|n| n.trim().to_string()).collect();
}

fn allowed(name: &str) -> bool {
    BASE_NAMES.contains(&name)
        || PASSTHROUGH.read().unwrap().iter().any(|n| n == name)
        || (BASE_PREFIXES.iter().any(|p| name.starts_with(p)) && !SECRET.is_match(name))
}

/// Drops dead `PATH` directories returning `EIO` (e.g., an unmounted or shutdown drive)
/// so `execvp` in child shells never aborts before reaching `/usr/bin`.
fn sanitize_path_env(raw: &str) -> String {
    let kept: Vec<PathBuf> = std::env::split_paths(raw)
        .filter(|dir| match std::fs::read_dir(dir) {
            Err(e) if e.raw_os_error() == Some(libc::EIO) => false,
            _ => true,
        })
        .collect();
    std::env::join_paths(kept)
        .map(|os| os.to_string_lossy().into_owned())
        .unwrap_or_else(|_| raw.to_string())
}

/// The allowed variables of this process, plus `extra`.
pub fn safe_env(extra: &[(&str, String)]) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars()
        .filter(|(k, _)| allowed(k))
        .map(|(k, v)| if k == "PATH" { (k.clone(), sanitize_path_env(&v)) } else { (k, v) })
        .collect();
    for (k, v) in extra {
        env.insert((*k).to_string(), v.clone());
    }
    env
}

#[derive(Debug, Clone)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub(crate) fn kill_group(pid: u32, signal: i32) {
    // SAFETY: killpg only sends a signal; a gone group returns ESRCH, which is fine.
    unsafe {
        libc::killpg(pid as i32, signal);
    }
}

/// Run `argv` and return its output. Never panics on a failing program.
pub async fn run(
    argv: &[String],
    timeout: Duration,
    cwd: Option<&Path>,
    stdin: Option<&str>,
    env: Option<HashMap<String, String>>,
) -> Output {
    let Some((program, args)) = argv.split_first() else {
        return Output { code: 127, stdout: String::new(), stderr: "empty command".into() };
    };
    let resolved = resolve_binary(program);
    let mut command = Command::new(&resolved);
    command
        .args(args)
        .env_clear()
        .envs(env.unwrap_or_else(|| safe_env(&[])))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .process_group(0)
        .kill_on_drop(true);
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Output { code: 127, stdout: String::new(), stderr: format!("command not found: {program}") };
        }
        Err(e) => return Output { code: 126, stdout: String::new(), stderr: format!("cannot run {program}: {e}") },
    };
    let pid = child.id().unwrap_or(0);
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let data = text.as_bytes().to_vec();
        tokio::spawn(async move {
            let _ = pipe.write_all(&data).await;
        });
    }
    let waited = tokio::time::timeout(timeout, child.wait_with_output()).await;
    match waited {
        Ok(Ok(out)) => {
            // The command ended; children it left in its group (`sleep 9 &`) go too.
            if pid != 0 {
                kill_group(pid, libc::SIGKILL);
            }
            Output {
                code: out.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&out.stdout).trim().to_string(),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            }
        }
        Ok(Err(e)) => Output { code: 1, stdout: String::new(), stderr: e.to_string() },
        Err(_) => {
            if pid != 0 {
                kill_group(pid, libc::SIGTERM);
                tokio::time::sleep(Duration::from_millis(300)).await;
                kill_group(pid, libc::SIGKILL);
            }
            Output {
                code: 124,
                stdout: String::new(),
                stderr: format!("timed out after {:.0}s", timeout.as_secs_f64()),
            }
        }
    }
}

/// Coding agents sign in on their own (files under ~), but some read a key from the
/// environment: each gets only its own vendor's names, never the rest of `.env`.
fn agent_vars(program: &str) -> &'static [&'static str] {
    match program {
        "claude" => &["ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL", "ANTHROPIC_MODEL", "CLAUDE_CONFIG_DIR"],
        "codex" => &["OPENAI_API_KEY", "OPENAI_BASE_URL", "CODEX_HOME"],
        "gemini" | "antigravity" => &["GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_CLOUD_PROJECT"],
        "opencode" => &["OPENCODE_CONFIG", "ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY",
            "OPENROUTER_API_KEY", "GROQ_API_KEY"],
        _ => &[],
    }
}

/// How many agents deep this process is: Jarvis is 0, an agent it started is 1, so
/// Jarvis → agent → Jarvis → agent… can be refused before it loops.
pub fn call_depth() -> u32 {
    match std::env::var(DEPTH_ENV).unwrap_or_default().trim() {
        "" => 0,
        raw => raw.parse().unwrap_or(1), // unreadable: count it as nested
    }
}

/// `safe_env` plus the variables the coding agent `program` signs in with, one level deeper.
pub fn agent_env(program: &str) -> HashMap<String, String> {
    let name = program.rsplit('/').next().unwrap_or(program);
    let mut env = safe_env(&[(DEPTH_ENV, (call_depth() + 1).to_string())]);
    for key in agent_vars(name) {
        if let Ok(value) = std::env::var(key) {
            env.insert((*key).to_string(), value);
        }
    }
    env
}

/// A program whose output is read line by line as it comes (coding agents stream JSON
/// events). Dropping it stops the program and everything it started.
pub struct Lines {
    child: tokio::process::Child,
    stdout: tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    stderr: tokio::task::JoinHandle<String>,
    pid: u32,
}

impl Lines {
    pub fn spawn(argv: &[String], cwd: &Path, stdin: Option<String>, env: HashMap<String, String>) -> Result<Self, String> {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt};
        let (program, args) = argv.split_first().ok_or("empty command")?;
        let mut child = Command::new(program)
            .args(args)
            .env_clear()
            .envs(env)
            .current_dir(cwd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("failed to start {program}: {e}"))?;
        if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
            tokio::spawn(async move {
                let _ = pipe.write_all(text.as_bytes()).await;
            });
        }
        let stdout = tokio::io::BufReader::new(child.stdout.take().ok_or("no stdout")?).lines();
        let mut err_pipe = child.stderr.take().ok_or("no stderr")?;
        let stderr = tokio::spawn(async move {
            let mut text = String::new();
            let _ = err_pipe.read_to_string(&mut text).await;
            text
        });
        let pid = child.id().unwrap_or(0);
        Ok(Self { child, stdout, stderr, pid })
    }

    /// The next line of output, or None at its end.
    pub async fn next_line(&mut self) -> Option<String> {
        self.stdout.next_line().await.ok().flatten()
    }

    /// Wait for the program to end: its exit code and what it wrote to stderr.
    pub async fn finish(mut self) -> (i32, String) {
        let code = self.child.wait().await.map(|s| s.code().unwrap_or(-1)).unwrap_or(-1);
        let stderr = (&mut self.stderr).await.unwrap_or_default();
        (code, stderr.trim().to_string())
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        // The program ended or is being given up on: whatever it left running goes too.
        if self.pid != 0 {
            kill_group(self.pid, libc::SIGKILL);
        }
        self.stderr.abort();
    }
}

/// Start a program and leave it running (opening an app or a URL).
pub fn detach(argv: &[String]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let (program, args) = argv.split_first().ok_or_else(|| std::io::Error::other("empty"))?;
    std::process::Command::new(program)
        .args(args)
        .env_clear()
        .envs(safe_env(&[]))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|_| ())
}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Resolves a binary safely by absolute path without failing on `EIO` directories in `PATH`.
pub fn resolve_binary(program: &str) -> PathBuf {
    if program.contains(std::path::MAIN_SEPARATOR) || program.contains('/') {
        return PathBuf::from(program);
    }
    if let Some(found) = which(program) {
        return found;
    }
    for dir in ["/usr/bin", "/bin", "/usr/local/bin"] {
        let candidate = Path::new(dir).join(program);
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(program)
}

// ------------------------------------------------------------------- the sandbox

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Read,
    Project,
    Host,
}

const HIDDEN_HOME: &[&str] = &[
    ".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".netrc", ".git-credentials", ".pypirc",
    ".npmrc", ".password-store", ".config/gcloud", ".config/gh", ".config/hub", ".config/rclone",
    ".local/share/keyrings", ".mozilla", ".config/google-chrome", ".config/chromium",
    ".config/BraveSoftware", ".thunderbird", ".config/Signal", ".hermes",
    ".local/share/jarvis-hermes", ".local/share/jarvis", ".local/share/jarvis-rs",
];

pub fn sandbox_available() -> bool {
    which("bwrap").is_some()
}

fn hide(argv: &mut Vec<String>, path: &Path) {
    if !path.exists() && !path.is_symlink() {
        return;
    }
    let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if real.is_dir() {
        argv.extend(["--tmpfs".into(), real.display().to_string()]);
    } else {
        argv.extend(["--ro-bind".into(), "/dev/null".into(), real.display().to_string()]);
    }
}

/// The argv that runs `command` isolated by `profile`.
pub fn sandbox_wrap(command: &[String], profile: Profile, cwd: Option<&Path>, network: bool) -> Result<Vec<String>, String> {
    if profile == Profile::Host {
        return Ok(command.to_vec());
    }
    if !sandbox_available() {
        return Err("bubblewrap (bwrap) is not installed: install it or allow host".into());
    }
    let work = cwd
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let work = work.canonicalize().unwrap_or(work);
    let home = dirs::home_dir().unwrap_or_default();
    let mut argv: Vec<String> = [
        "bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp",
        "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--die-with-parent", "--new-session",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if !network {
        argv.push("--unshare-net".into());
    }
    for rel in HIDDEN_HOME {
        hide(&mut argv, &home.join(rel));
    }
    if profile == Profile::Project && work != home && work != Path::new("/") && work.is_dir() {
        argv.extend(["--bind".into(), work.display().to_string(), work.display().to_string()]);
    }
    if work.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&work) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if (name == ".env" || name.starts_with(".env.")) && entry.path().is_file() {
                    argv.extend(["--ro-bind".into(), "/dev/null".into(), entry.path().display().to_string()]);
                }
            }
        }
        argv.extend(["--chdir".into(), work.display().to_string()]);
    }
    argv.push("--".into());
    argv.extend(command.iter().cloned());
    if which("systemd-run").is_some() && std::env::var_os("XDG_RUNTIME_DIR").is_some() {
        let mut scoped: Vec<String> = [
            "systemd-run", "--user", "--scope", "--quiet", "--collect", "-p", "MemoryMax=2G",
            "-p", "CPUQuota=200%", "-p", "TasksMax=512", "--",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        scoped.extend(argv);
        argv = scoped;
    }
    Ok(argv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn timeout_kills_the_whole_group_and_env_is_clean() {
        std::env::set_var("JARVIS_RS_TEST_SECRET_KEY", "sk-test");
        let env = safe_env(&[]);
        assert!(!env.contains_key("JARVIS_RS_TEST_SECRET_KEY"));
        assert!(env.contains_key("PATH"));
        let start = std::time::Instant::now();
        let out = run(
            &["/bin/sh".into(), "-c".into(), "sleep 5 & sleep 6".into()],
            Duration::from_millis(300),
            None,
            None,
            None,
        )
        .await;
        assert_eq!(out.code, 124);
        assert!(start.elapsed() < Duration::from_secs(3));
        let out = run(&["/bin/sh".into(), "-c".into(), "echo $JARVIS_RS_TEST_SECRET_KEY; cat".into()],
            Duration::from_secs(5), None, Some("piped"), None).await;
        assert_eq!(out.stdout, "piped"); // the key was not there, stdin was
        assert_eq!(run(&["no-such-program-x".into()], Duration::from_secs(1), None, None, None).await.code, 127);
    }

    #[test]
    fn resolve_binary_finds_system_tools_and_keeps_explicit_paths() {
        let sh = resolve_binary("sh");
        assert!(sh.is_absolute(), "expected absolute path for sh, got {sh:?}");
        assert!(sh.is_file(), "expected resolved sh to exist, got {sh:?}");
        assert_eq!(resolve_binary("/usr/bin/custom-tool"), PathBuf::from("/usr/bin/custom-tool"));
    }
}
