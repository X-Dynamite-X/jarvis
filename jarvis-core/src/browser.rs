//! Jarvis's own browser: a real Chromium-family browser (Brave by default) for the
//! browser tools.
//!
//! It runs on a private screen nobody sees (Xvfb, locked with its own cookie), or headless
//! when there is no Xvfb: sites treat a headless browser as a robot. Jarvis talks to it over
//! the DevTools protocol on a private pipe, never on a TCP port, so no other program on this
//! machine can drive it. It keeps its own profile in the data folder, never yours, so none
//! of your logins or saved passwords are there.

use std::collections::{HashMap, HashSet};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::pipe;
use tokio::sync::{mpsc, oneshot};

use crate::tools::exec::{run, safe_env, which};

const BROWSERS: &[&str] = &["brave-browser", "google-chrome", "chromium", "chromium-browser"];
const SEARCH: &str = "https://search.brave.com/search?q=";
const SCHEMES: &[&str] = &["http://", "https://", "about:", "file://", "data:"];
const SIZE: (u32, u32) = (1280, 800);
const SCREEN: (u32, u32) = (1920, 1200);
const TIMEOUT: Duration = Duration::from_secs(20);

static DOMAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[\w.-]+\.[a-z]{2,}(:\d+)?(/\S*)?$").unwrap());
static LOCAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^localhost(:\d+)?(/\S*)?$").unwrap());

/// A typed address: a link as it is, a bare domain with https, anything else a search.
pub fn browser_url(text: &str) -> String {
    let text = text.trim();
    if SCHEMES.iter().any(|s| text.starts_with(s)) {
        return text.into();
    }
    if DOMAIN.is_match(text) && !text.contains(' ') {
        return format!("https://{text}");
    }
    if LOCAL.is_match(text) {
        return format!("http://{text}");
    }
    format!("{SEARCH}{}", crate::tools::web::percent_encode(text).replace("%20", "+"))
}

fn pipe_pair() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: pipe2 fills two new descriptors, owned here from now on.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: both descriptors were just created and belong to nobody else.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// In a child before exec: `fd` as `target`, kept open across exec.
fn keep_as(fd: RawFd, target: RawFd) -> std::io::Result<()> {
    // SAFETY: plain descriptor calls between fork and exec.
    unsafe {
        if fd == target {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
        } else if libc::dup2(fd, target) < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

fn group_alive(group: u32) -> bool {
    // SAFETY: signal 0 only asks whether the group still has a member.
    unsafe { libc::kill(-(group as i32), 0) == 0 }
}

/// Stop a program and everything it started (its process group): politely, then for sure.
/// Waiting for the program alone is not enough: a launcher script may end at once while
/// the browser it started is still closing.
async fn end_group(group: u32, process: &mut tokio::process::Child) {
    crate::tools::exec::kill_group(group, libc::SIGTERM);
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(5) {
        let _ = process.try_wait(); // a finished launcher is reaped, so it no longer counts
        if !group_alive(group) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    crate::tools::exec::kill_group(group, libc::SIGKILL);
    let _ = tokio::time::timeout(Duration::from_secs(2), process.wait()).await;
}

// -- the private screen ----------------------------------------------------------------
/// An Xvfb screen that only accepts programs holding its random cookie: without one, any
/// program of any user could read every key typed into it and take pictures of it.
pub struct PrivateScreen {
    folder: PathBuf,
    /// The Xvfb process and its process group.
    process: Option<(tokio::process::Child, u32)>,
    display: String,
}

impl PrivateScreen {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder, process: None, display: String::new() }
    }

    pub fn running(&mut self) -> bool {
        self.process.as_mut().is_some_and(|(p, _)| p.try_wait().ok().flatten().is_none())
    }

    /// The environment a program needs to draw on this screen, and only on it.
    pub fn env(&self) -> HashMap<String, String> {
        let mut env = safe_env(&[]); // the programs in it never get Jarvis's keys
        env.remove("WAYLAND_DISPLAY"); // else some toolkits pick the real desktop
        env.insert("DISPLAY".into(), self.display.clone());
        env.insert("XAUTHORITY".into(), self.folder.join("client.auth").to_string_lossy().into_owned());
        env
    }

    async fn xauth(file: &Path, display: &str, cookie: &str) {
        let argv: Vec<String> =
            ["xauth", "-q", "-f", &file.to_string_lossy(), "add", display, ".", cookie].map(String::from).to_vec();
        run(&argv, Duration::from_secs(10), None, None, None).await;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600));
    }

    /// Start the screen; its DISPLAY, or None when Xvfb or xauth is missing.
    pub async fn start(&mut self, width: u32, height: u32) -> Option<String> {
        if self.running() {
            return Some(self.display.clone());
        }
        let xvfb = which("Xvfb")?;
        which("xauth")?;
        std::fs::create_dir_all(&self.folder).ok()?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&self.folder, std::fs::Permissions::from_mode(0o700)).ok()?;
        let cookie = crate::server::new_token()[..32].to_string();
        let server_auth = self.folder.join("server.auth");
        for stale in [&server_auth, &self.folder.join("client.auth")] {
            let _ = std::fs::remove_file(stale);
        }
        // The server accepts every cookie in its file, whatever display the entry names.
        Self::xauth(&server_auth, ":0", &cookie).await;
        let (read, write) = pipe_pair().ok()?;
        let write_fd = write.as_raw_fd();
        let mut command = tokio::process::Command::new(xvfb);
        command
            .args(["-displayfd", &write_fd.to_string(), "-auth", &server_auth.to_string_lossy()])
            .args(["-screen", "0", &format!("{width}x{height}x24"), "-nolisten", "tcp", "-noreset"])
            .env_clear()
            .envs(safe_env(&[]))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        // SAFETY: only async-signal-safe descriptor calls run in the child.
        unsafe {
            command.pre_exec(move || keep_as(write_fd, write_fd));
        }
        let child = command.spawn().ok()?;
        let group = child.id()?;
        self.process = Some((child, group));
        drop(write);
        let mut receiver = pipe::Receiver::from_owned_fd(read).ok()?;
        let mut number = vec![0u8; 16];
        let got = tokio::time::timeout(Duration::from_secs(10), receiver.read(&mut number)).await;
        let number = match got {
            Ok(Ok(n)) => String::from_utf8_lossy(&number[..n]).trim().to_string(),
            _ => String::new(),
        };
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            self.stop().await;
            return None;
        }
        self.display = format!(":{number}");
        Self::xauth(&self.folder.join("client.auth"), &self.display, &cookie).await;
        Some(self.display.clone())
    }

    pub async fn stop(&mut self) {
        if let Some((mut process, group)) = self.process.take() {
            end_group(group, &mut process).await;
        }
        self.display.clear();
        for name in ["server.auth", "client.auth"] {
            let _ = std::fs::remove_file(self.folder.join(name));
        }
    }
}

// -- the browser ---------------------------------------------------------------------------
type Answer = Result<Value, String>;

/// The open pipe to one running browser.
struct Link {
    writer: tokio::sync::Mutex<pipe::Sender>,
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Answer>>>,
    /// The browser (or its launcher) and its process group.
    process: Mutex<Option<(tokio::process::Child, u32)>>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

#[derive(Clone, Default)]
struct Tab {
    title: String,
    url: String,
    session: String,
}

#[derive(Default)]
struct Tabs {
    by_id: HashMap<String, Tab>,
    order: Vec<String>,
    active: String,
    adopting: HashSet<String>,
}

pub struct EmbeddedBrowser {
    profile: PathBuf,
    downloads: PathBuf,
    binary: String,
    screen: tokio::sync::Mutex<PrivateScreen>,
    starting: tokio::sync::Mutex<()>,
    link: Mutex<Option<Arc<Link>>>,
    tabs: Mutex<Tabs>,
    user_agent: Mutex<String>,
    last_used: Mutex<Instant>,
}

impl EmbeddedBrowser {
    pub fn new(data: &Path, binary: &str) -> Arc<Self> {
        Arc::new(Self {
            profile: data.join("embedded").join("browser"),
            downloads: dirs::home_dir().unwrap_or_default().join("Downloads"),
            binary: binary.into(),
            screen: tokio::sync::Mutex::new(PrivateScreen::new(data.join("embedded").join("screens").join("browser"))),
            starting: tokio::sync::Mutex::new(()),
            link: Mutex::default(),
            tabs: Mutex::default(),
            user_agent: Mutex::default(),
            last_used: Mutex::new(Instant::now()),
        })
    }

    pub fn find_binary(&self) -> Option<PathBuf> {
        let own = (!self.binary.is_empty()).then_some(self.binary.as_str());
        own.into_iter().chain(BROWSERS.iter().copied()).find_map(which)
    }

    pub fn running(&self) -> bool {
        self.link.lock().unwrap().is_some()
    }

    pub fn touch(&self) {
        *self.last_used.lock().unwrap() = Instant::now();
    }

    pub fn idle_for(&self) -> Duration {
        self.last_used.lock().unwrap().elapsed()
    }

    /// The DevTools session of the active tab ("" when there is none).
    pub fn active_session(&self) -> String {
        let tabs = self.tabs.lock().unwrap();
        tabs.by_id.get(&tabs.active).map(|t| t.session.clone()).unwrap_or_default()
    }

    pub async fn start(self: &Arc<Self>) -> Result<(), String> {
        let _starting = self.starting.lock().await;
        if self.running() {
            return Ok(());
        }
        let binary = self.find_binary().ok_or("no Chromium-family browser is installed (Brave, Chrome, Chromium)")?;
        std::fs::create_dir_all(&self.profile).map_err(|e| e.to_string())?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.profile, std::fs::Permissions::from_mode(0o700));
        let (to_browser_r, to_browser_w) = pipe_pair().map_err(|e| e.to_string())?;
        let (from_browser_r, from_browser_w) = pipe_pair().map_err(|e| e.to_string())?;
        // A normal browser on a screen nobody sees: sites treat a headless one as a robot
        // (searches ask for a captcha). Without Xvfb, headless is what is left.
        let (env, mode) = {
            let mut screen = self.screen.lock().await;
            match screen.start(SCREEN.0, SCREEN.1).await {
                Some(_) => (screen.env(), "--start-maximized"),
                None => (safe_env(&[]), "--headless=new"),
            }
        };
        let mut command = tokio::process::Command::new(binary);
        command
            .args([mode, "--remote-debugging-pipe", &format!("--user-data-dir={}", self.profile.display())])
            .args([&format!("--window-size={},{}", SIZE.0, SIZE.1), "--no-first-run", "--no-default-browser-check"])
            .args(["--hide-scrollbars=false", "--autoplay-policy=no-user-gesture-required", "about:blank"])
            .env_clear()
            .envs(env)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        let (reads, writes) = (to_browser_r.as_raw_fd(), from_browser_w.as_raw_fd());
        // SAFETY: only async-signal-safe descriptor calls run in the child. The pipe goes
        // where the DevTools pipe is expected: commands on 3, answers on 4.
        unsafe {
            command.pre_exec(move || {
                keep_as(reads, 3)?;
                keep_as(writes, 4)
            });
        }
        let process = command.spawn().map_err(|e| format!("cannot start the browser: {e}"))?;
        let group = process.id().ok_or("the browser stopped at once")?;
        drop((to_browser_r, from_browser_w));
        let writer = pipe::Sender::from_owned_fd(to_browser_w).map_err(|e| e.to_string())?;
        let reader = pipe::Receiver::from_owned_fd(from_browser_r).map_err(|e| e.to_string())?;
        let link = Arc::new(Link {
            writer: tokio::sync::Mutex::new(writer),
            next: AtomicU64::new(0),
            waiting: Mutex::default(),
            process: Mutex::new(Some((process, group))),
            tasks: Mutex::default(),
        });
        *self.link.lock().unwrap() = Some(link.clone());
        let (events, inbox) = mpsc::unbounded_channel();
        let reading = tokio::spawn(self.clone().read(link.clone(), reader, events));
        let handling = tokio::spawn(self.clone().handle_events(inbox));
        link.tasks.lock().unwrap().extend([reading, handling]);
        if let Err(e) = self.introduce().await {
            self.stop().await;
            return Err(e);
        }
        Ok(())
    }

    /// The first words with a new browser: its name, its tabs, where downloads go.
    async fn introduce(self: &Arc<Self>) -> Result<(), String> {
        let version = self.send("Browser.getVersion", json!({}), "", TIMEOUT).await?;
        // Sites refuse a browser that calls itself "Headless"; this one is the real one.
        *self.user_agent.lock().unwrap() = version["userAgent"].as_str().unwrap_or("").replace("HeadlessChrome", "Chrome");
        self.send("Target.setDiscoverTargets", json!({"discover": true}), "", TIMEOUT).await?;
        let downloads = json!({"behavior": "allow", "downloadPath": self.downloads, "eventsEnabled": true});
        let _ = self.send("Browser.setDownloadBehavior", downloads, "", Duration::from_secs(3)).await;
        let targets = self.send("Target.getTargets", json!({}), "", TIMEOUT).await?;
        for info in targets["targetInfos"].as_array().into_iter().flatten() {
            if info["type"] == "page" {
                self.adopt(info).await?;
            }
        }
        if self.tabs.lock().unwrap().order.is_empty() {
            self.new_tab("about:blank").await?;
        }
        Ok(())
    }

    pub async fn stop(&self) {
        // Asked to close, the browser saves its profile and ends at once; a signal is slower.
        let _ = self.send("Browser.close", json!({}), "", Duration::from_secs(2)).await;
        let Some(link) = self.link.lock().unwrap().take() else { return };
        for task in link.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        let process = link.process.lock().unwrap().take();
        if let Some((mut process, group)) = process {
            end_group(group, &mut process).await;
        }
        // Whoever waits for an answer hears that the browser stopped.
        link.waiting.lock().unwrap().clear();
        *self.tabs.lock().unwrap() = Tabs::default();
        self.screen.lock().await.stop().await;
    }

    // -- protocol -----------------------------------------------------------------------
    pub async fn send(&self, method: &str, params: Value, session: &str, timeout: Duration) -> Answer {
        let link = self.link.lock().unwrap().clone().ok_or("the browser is not running")?;
        let id = link.next.fetch_add(1, Ordering::Relaxed) + 1;
        let mut message = json!({"id": id, "method": method, "params": params});
        if !session.is_empty() {
            message["sessionId"] = json!(session);
        }
        let (tx, rx) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, tx);
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        let written = link.writer.lock().await.write_all(&bytes).await;
        if let Err(e) = written {
            link.waiting.lock().unwrap().remove(&id);
            return Err(format!("the browser stopped: {e}"));
        }
        let answer = tokio::time::timeout(timeout, rx).await;
        link.waiting.lock().unwrap().remove(&id);
        match answer {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err("the browser stopped".into()),
            Err(_) => Err(format!("the browser did not answer {method} in time")),
        }
    }

    async fn read(self: Arc<Self>, link: Arc<Link>, mut reader: pipe::Receiver, events: mpsc::UnboundedSender<Value>) {
        let mut buffer: Vec<u8> = vec![];
        let mut chunk = vec![0u8; 256 * 1024];
        loop {
            let n = match reader.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            buffer.extend_from_slice(&chunk[..n]);
            while let Some(end) = buffer.iter().position(|b| *b == 0) {
                let raw: Vec<u8> = buffer.drain(..=end).collect();
                let Ok(message) = serde_json::from_slice::<Value>(&raw[..raw.len() - 1]) else { continue };
                match message["id"].as_u64() {
                    Some(id) => {
                        if let Some(waiter) = link.waiting.lock().unwrap().remove(&id) {
                            let answer = match message.get("error") {
                                Some(error) => Err(error["message"].as_str().unwrap_or("browser error").to_string()),
                                None => Ok(message.get("result").cloned().unwrap_or_else(|| json!({}))),
                            };
                            let _ = waiter.send(answer);
                        }
                    }
                    // Handled by another task: a handler that waits for an answer must not
                    // block the only reader of answers.
                    None => {
                        let _ = events.send(message);
                    }
                }
            }
        }
        // The browser closed (or crashed): forget it, unless it was already replaced.
        let mut current = self.link.lock().unwrap();
        if current.as_ref().is_some_and(|l| Arc::ptr_eq(l, &link)) {
            *current = None;
            *self.tabs.lock().unwrap() = Tabs::default();
        }
        link.waiting.lock().unwrap().clear();
    }

    async fn handle_events(self: Arc<Self>, mut inbox: mpsc::UnboundedReceiver<Value>) {
        while let Some(message) = inbox.recv().await {
            let params = &message["params"];
            let info = &params["targetInfo"];
            let target = info["targetId"].as_str().unwrap_or("").to_string();
            match message["method"].as_str().unwrap_or("") {
                "Target.targetCreated" if info["type"] == "page" => {
                    let known = self.tabs.lock().unwrap().by_id.contains_key(&target);
                    if !known && self.adopt(info).await.is_ok() && info["openerId"].is_string() {
                        // A popup or a link to a new tab: work there.
                        let _ = self.activate(&target).await;
                    }
                }
                "Target.targetInfoChanged" => {
                    if let Some(tab) = self.tabs.lock().unwrap().by_id.get_mut(&target) {
                        tab.title = info["title"].as_str().unwrap_or("").into();
                        tab.url = info["url"].as_str().unwrap_or("").into();
                    }
                }
                "Target.targetDestroyed" => {
                    let target = params["targetId"].as_str().unwrap_or("").to_string();
                    self.forget(&target).await;
                }
                _ => {}
            }
        }
    }

    async fn adopt(&self, info: &Value) -> Result<(), String> {
        let target = info["targetId"].as_str().unwrap_or("").to_string();
        {
            let mut tabs = self.tabs.lock().unwrap();
            // Announced by the event and found by the first listing.
            if tabs.by_id.contains_key(&target) || !tabs.adopting.insert(target.clone()) {
                return Ok(());
            }
        }
        let attached = self.send("Target.attachToTarget", json!({"targetId": target, "flatten": true}), "", TIMEOUT).await;
        self.tabs.lock().unwrap().adopting.remove(&target);
        let session = attached?["sessionId"].as_str().unwrap_or("").to_string();
        let agent = self.user_agent.lock().unwrap().clone();
        if !agent.is_empty() {
            let _ = self.send("Emulation.setUserAgentOverride", json!({"userAgent": agent}), &session, TIMEOUT).await;
        }
        let no_tab = {
            let mut tabs = self.tabs.lock().unwrap();
            let tab = Tab {
                title: info["title"].as_str().unwrap_or("").into(),
                url: info["url"].as_str().unwrap_or("").into(),
                session: session.clone(),
            };
            tabs.by_id.insert(target.clone(), tab);
            if !tabs.order.contains(&target) {
                tabs.order.push(target.clone());
            }
            tabs.active.is_empty()
        };
        for method in ["Page.enable", "Runtime.enable"] {
            let _ = self.send(method, json!({}), &session, TIMEOUT).await;
        }
        if no_tab {
            self.activate(&target).await?;
        }
        Ok(())
    }

    async fn forget(&self, target: &str) {
        let next = {
            let mut tabs = self.tabs.lock().unwrap();
            if tabs.by_id.remove(target).is_none() {
                return;
            }
            tabs.order.retain(|t| t != target);
            if tabs.active != target {
                return;
            }
            tabs.active.clear();
            tabs.order.last().cloned()
        };
        if let Some(next) = next {
            let _ = self.activate(&next).await;
        }
    }

    pub async fn activate(&self, target: &str) -> Result<(), String> {
        let session = {
            let mut tabs = self.tabs.lock().unwrap();
            let session = tabs.by_id.get(target).map(|t| t.session.clone()).ok_or("no such tab")?;
            tabs.active = target.into();
            session
        };
        let size = json!({"width": SIZE.0, "height": SIZE.1, "deviceScaleFactor": 1, "mobile": false});
        self.send("Emulation.setDeviceMetricsOverride", size, &session, TIMEOUT).await?;
        let _ = self.send("Target.activateTarget", json!({"targetId": target}), "", TIMEOUT).await;
        Ok(())
    }

    pub async fn new_tab(&self, url: &str) -> Result<String, String> {
        let created = self.send("Target.createTarget", json!({"url": browser_url(url)}), "", TIMEOUT).await?;
        let target = created["targetId"].as_str().unwrap_or("").to_string();
        for _ in 0..50 {
            if self.tabs.lock().unwrap().by_id.contains_key(&target) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.activate(&target).await?;
        Ok(target)
    }

    pub async fn navigate(&self, text: &str) -> Result<String, String> {
        let url = browser_url(text);
        let session = self.active_session();
        if session.is_empty() {
            self.new_tab(&url).await?;
        } else {
            self.send("Page.navigate", json!({"url": url}), &session, TIMEOUT).await?;
        }
        Ok(url)
    }

    /// Title, address and visible text of the active tab, for Jarvis to read.
    pub async fn page_text(&self, limit: usize) -> Result<(String, String, String), String> {
        let expression = "JSON.stringify({t: document.title, u: location.href, x: document.body ? document.body.innerText : ''})";
        let found = self
            .send("Runtime.evaluate", json!({"expression": expression, "returnByValue": true}), &self.active_session(), TIMEOUT)
            .await?;
        let data: Value = serde_json::from_str(found["result"]["value"].as_str().unwrap_or("{}")).unwrap_or_default();
        let text = |key: &str| data[key].as_str().unwrap_or("").to_string();
        Ok((text("t"), text("u"), text("x").chars().take(limit).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_addresses() {
        assert_eq!(browser_url(" https://a.com/x "), "https://a.com/x");
        assert_eq!(browser_url("example.org/page?q=1"), "https://example.org/page?q=1");
        assert_eq!(browser_url("localhost:8000/x"), "http://localhost:8000/x");
        assert_eq!(browser_url("rust async book"), "https://search.brave.com/search?q=rust+async+book");
        assert_eq!(browser_url("طقس عمان"), "https://search.brave.com/search?q=%D8%B7%D9%82%D8%B3+%D8%B9%D9%85%D8%A7%D9%86");
    }
}
