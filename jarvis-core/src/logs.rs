//! Jarvis's own log: a rotating file in the data folder, with every secret masked.
//!
//! The file keeps 5 × 5 MB in `<data>/logs/jarvis.log`, readable by you only, so after a
//! failure there is something to look back at (`jarvis logs`). The terminal keeps what
//! `JARVIS_RS_LOG` asks for, as before.
//!
//! What never goes in: API keys and tokens (masked by value and by shape), and anything at
//! all while incognito mode is on. Modules log events, not what was said.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

pub const LOG_NAME: &str = "jarvis.log";
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const BACKUPS: usize = 5;
/// The terminal's filter, as before.
const TERMINAL_ENV: &str = "JARVIS_RS_LOG";
/// The file's filter when `JARVIS_RS_LOG_FILE` is not set: Jarvis's own events, and only
/// the warnings of the libraries (some put secrets in addresses).
const FILE_DEFAULT: &str = "warn,jarvis=info,jarvis_desktop=info";

static QUIET: AtomicBool = AtomicBool::new(false);

/// Incognito mode: write nothing to the file until it is turned off.
pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
}

pub fn log_file(data: &Path) -> PathBuf {
    data.join("logs").join(LOG_NAME)
}

/// A log file that starts a new one past `limit` bytes and keeps `backups` old ones
/// (`jarvis.log.1` is the newest).
pub struct RotatingFile {
    path: PathBuf,
    limit: u64,
    backups: usize,
    open: Mutex<Option<(File, u64)>>,
}

impl RotatingFile {
    pub fn new(path: &Path, limit: u64, backups: usize) -> io::Result<Self> {
        if let Some(folder) = path.parent() {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
        }
        let file = Self::open(path)?;
        let size = file.metadata()?.len();
        Ok(Self { path: path.to_path_buf(), limit, backups, open: Mutex::new(Some((file, size))) })
    }

    fn open(path: &Path) -> io::Result<File> {
        let file = OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
        // A file made by an older Jarvis may be wider open.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }

    fn rotate(&self) -> io::Result<File> {
        let numbered = |n: usize| PathBuf::from(format!("{}.{n}", self.path.display()));
        let _ = std::fs::remove_file(numbered(self.backups));
        for n in (1..self.backups).rev() {
            let _ = std::fs::rename(numbered(n), numbered(n + 1));
        }
        std::fs::rename(&self.path, numbered(1))?;
        Self::open(&self.path)
    }

    /// Append one formatted event, masked; nothing while incognito.
    pub fn append(&self, text: &[u8]) -> io::Result<()> {
        if QUIET.load(Ordering::Relaxed) {
            return Ok(());
        }
        self.write_masked(text)
    }

    fn write_masked(&self, text: &[u8]) -> io::Result<()> {
        let line = crate::redact::redact(&String::from_utf8_lossy(text));
        let mut open = self.open.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, size)) = open.as_ref() {
            if *size > 0 && size + line.len() as u64 > self.limit {
                *open = None;
                *open = Some((self.rotate()?, 0));
            }
        }
        if open.is_none() {
            let file = Self::open(&self.path)?;
            let size = file.metadata()?.len();
            *open = Some((file, size));
        }
        let (file, size) = open.as_mut().expect("opened above");
        file.write_all(line.as_bytes())?;
        *size += line.len() as u64;
        Ok(())
    }
}

pub struct Handle<'a>(&'a RotatingFile);

impl Write for Handle<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.append(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for RotatingFile {
    type Writer = Handle<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        Handle(self)
    }
}

/// Logging for a Jarvis program: the terminal as `JARVIS_RS_LOG` says, and the file in
/// `data` (when it can be opened). Returns the file's path.
pub fn init(data: Option<&Path>) -> Option<PathBuf> {
    let terminal = tracing_subscriber::fmt::layer()
        .with_writer(io::stderr)
        .with_filter(EnvFilter::from_env(TERMINAL_ENV));
    let path = data.map(log_file);
    let file = path.as_deref().and_then(|p| match RotatingFile::new(p, MAX_BYTES, BACKUPS) {
        Ok(file) => Some(file),
        Err(e) => {
            eprintln!("log file {}: {e}", p.display());
            None
        }
    });
    let opened = file.is_some();
    let file = file.map(|file| {
        let wanted = std::env::var("JARVIS_RS_LOG_FILE").unwrap_or_else(|_| FILE_DEFAULT.into());
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(file)
            .with_filter(EnvFilter::new(wanted))
    });
    tracing_subscriber::registry().with(terminal).with(file).init();
    path.filter(|_| opened)
}

/// The last `lines` lines of the log.
pub fn tail(path: &Path, lines: usize) -> io::Result<Vec<String>> {
    let text = std::fs::read(path)?;
    let text = String::from_utf8_lossy(&text);
    let all: Vec<&str> = text.lines().collect();
    Ok(all[all.len().saturating_sub(lines.max(1))..].iter().map(|l| l.to_string()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_secrets_and_rotates() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("logs").join(LOG_NAME);
        let file = RotatingFile::new(&path, 60, 2).unwrap();
        file.write_masked(b"key sk-ant-abcdefghijklmnopqrstuv\n").unwrap();
        let first = std::fs::read_to_string(&path).unwrap();
        assert!(first.contains(crate::redact::MASK) && !first.contains("abcdefghijklmnop"));
        for n in 0..6 {
            file.write_masked(format!("line {n} ..............................\n").as_bytes()).unwrap();
        }
        let numbered = |n: usize| PathBuf::from(format!("{}.{n}", path.display()));
        assert!(numbered(1).is_file() && numbered(2).is_file() && !numbered(3).exists());
        assert_eq!(tail(&path, 1).unwrap(), vec!["line 5 ..............................".to_string()]);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
