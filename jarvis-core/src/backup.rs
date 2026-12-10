//! Backups of what Jarvis learnt about you, and putting one back.
//!
//! One archive (`<data>/backups/jarvis-<time>.tar.gz`, readable by you only) holds the
//! memory, the audit log, the profile, notes, reminders, modes, task history and Hermes's
//! task results. Never the keys: no `.env`, no `hermes/api.key`. Not the large things that
//! come back by themselves (voices, caches, logs).
//!
//! SQLite files are copied with `VACUUM INTO`, which is safe while Jarvis writes. An
//! archive may be encrypted with a password (`.tar.gz.enc`: scrypt + Fernet), in the same
//! format as the Python version, so either version restores the other's archives.
//!
//! Restoring first makes a backup of what is there now, checks the archive's databases
//! (`PRAGMA integrity_check`) and only then replaces the files.

use std::io::Write;
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};

const DATABASES: [&str; 2] = ["memory.db", "audit.db"];
const FILES: [&str; 10] = [
    "profile.json", "modes.json", "tasks.json", "task_runs.json", "agents_history.json",
    "proactive.json", "apps.json", "tts_speed.json", "hermes/runs.json", "hermes/usage.json",
];
const FOLDERS: [&str; 3] = ["workspace", "audar_refs", "patches"];
const NEVER: [&str; 2] = ["hermes/api.key", ".env"];
const KEEP_AUTO: usize = 7;
const AUTO_EVERY_HOURS: f64 = 24.0;
pub const SUFFIX: &str = ".tar.gz";
pub const ENCRYPTED: &str = ".tar.gz.enc";
const MAGIC: &[u8] = b"JARVISBK1";

pub fn backups_dir(data: &Path) -> PathBuf {
    data.join("backups")
}

fn private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

fn io_error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// -- encryption ---------------------------------------------------------------------

/// Fernet (AES-128-CBC + HMAC-SHA256), the format Python's `cryptography` writes.
mod fernet {
    use aes::Aes128;
    use base64::Engine;
    use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
    use hmac::{Hmac, Mac};
    use sha2::Sha256;

    const URL: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE;

    fn sign(key: &[u8], body: &[u8]) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&key[..16]).expect("any key length");
        mac.update(body);
        mac
    }

    pub fn encrypt(key: &[u8; 32], data: &[u8], iv: [u8; 16], now: u64) -> Vec<u8> {
        let cipher = cbc::Encryptor::<Aes128>::new_from_slices(&key[16..], &iv).expect("16-byte key and iv");
        let mut body = vec![0x80];
        body.extend_from_slice(&now.to_be_bytes());
        body.extend_from_slice(&iv);
        body.extend(cipher.encrypt_padded_vec_mut::<Pkcs7>(data));
        let tag = sign(key, &body).finalize().into_bytes();
        body.extend_from_slice(&tag);
        URL.encode(body).into_bytes()
    }

    pub fn decrypt(key: &[u8; 32], token: &[u8]) -> Option<Vec<u8>> {
        let text: Vec<u8> = token.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
        let raw = URL.decode(text).ok()?;
        if raw.len() < 1 + 8 + 16 + 16 + 32 || raw[0] != 0x80 {
            return None;
        }
        let (body, tag) = raw.split_at(raw.len() - 32);
        sign(key, body).verify_slice(tag).ok()?;
        let cipher = cbc::Decryptor::<Aes128>::new_from_slices(&key[16..], &body[9..25]).ok()?;
        cipher.decrypt_padded_vec_mut::<Pkcs7>(&body[25..]).ok()
    }
}

fn key(password: &str, salt: &[u8]) -> [u8; 32] {
    let params = scrypt::Params::new(15, 8, 1, 32).expect("fixed scrypt parameters");
    let mut key = [0u8; 32];
    scrypt::scrypt(password.as_bytes(), salt, &params, &mut key).expect("32 bytes is a valid length");
    key
}

pub fn encrypt(data: &[u8], password: &str) -> Vec<u8> {
    let salt: [u8; 16] = rand::random();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&salt);
    out.extend(fernet::encrypt(&key(password, &salt), data, rand::random(), now));
    out
}

pub fn decrypt(blob: &[u8], password: &str) -> Result<Vec<u8>, String> {
    let Some(rest) = blob.strip_prefix(MAGIC).filter(|r| r.len() > 16) else {
        return Err("ليست نسخة احتياطية مشفرة من Jarvis.".into());
    };
    let (salt, token) = rest.split_at(16);
    fernet::decrypt(&key(password, salt), token).ok_or_else(|| "كلمة المرور خاطئة أو الملف تالف.".into())
}

// -- making one -----------------------------------------------------------------------

/// A consistent copy of a database, even while Jarvis writes to it.
fn copy_database(source: &Path, target: &Path) -> Result<(), String> {
    let conn = rusqlite::Connection::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(io_error)?;
    conn.execute("VACUUM INTO ?", [target.to_string_lossy()]).map_err(io_error)?;
    Ok(())
}

/// Regular files and folders only: links stay out of the archive.
fn add_folder(tar: &mut tar::Builder<impl Write>, root: &Path, name: &str) -> Result<(), String> {
    let mut stack = vec![(root.to_path_buf(), PathBuf::from(name))];
    while let Some((path, inside)) = stack.pop() {
        let meta = std::fs::symlink_metadata(&path).map_err(io_error)?;
        if meta.is_dir() {
            tar.append_dir(&inside, &path).map_err(io_error)?;
            let mut children: Vec<_> = std::fs::read_dir(&path).map_err(io_error)?.flatten().collect();
            children.sort_by_key(|e| e.file_name());
            for child in children.into_iter().rev() {
                stack.push((child.path(), inside.join(child.file_name())));
            }
        } else if meta.is_file() {
            tar.append_path_with_name(&path, &inside).map_err(io_error)?;
        }
    }
    Ok(())
}

/// Write one archive; its path.
pub fn create(data: &Path, password: &str, label: &str) -> Result<PathBuf, String> {
    let folder = backups_dir(data);
    std::fs::create_dir_all(&folder).map_err(io_error)?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700));
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let name = format!("jarvis-{stamp}-{label}{}", if password.is_empty() { SUFFIX } else { ENCRYPTED });
    let scratch = tempfile::Builder::new().prefix("jarvis-backup-").tempdir().map_err(io_error)?;
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    for db in DATABASES {
        if data.join(db).is_file() {
            let copy = scratch.path().join(db);
            copy_database(&data.join(db), &copy)?;
            tar.append_path_with_name(&copy, db).map_err(io_error)?;
        }
    }
    for rel in FILES.iter().filter(|r| !NEVER.contains(r)) {
        if data.join(rel).is_file() {
            tar.append_path_with_name(data.join(rel), rel).map_err(io_error)?;
        }
    }
    for rel in FOLDERS {
        if data.join(rel).is_dir() {
            add_folder(&mut tar, &data.join(rel), rel)?;
        }
    }
    let mut blob = tar.into_inner().map_err(io_error)?.finish().map_err(io_error)?;
    if !password.is_empty() {
        blob = encrypt(&blob, password);
    }
    let target = folder.join(name);
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&target).map_err(io_error)?;
    file.write_all(&blob).map_err(io_error)?;
    Ok(target)
}

fn modified(path: &Path) -> f64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64())
}

fn archives(data: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(backups_dir(data)) else { return vec![] };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(SUFFIX) || n.ends_with(ENCRYPTED)))
        .collect()
}

/// The archives, newest first.
pub fn listing(data: &Path) -> Vec<Value> {
    let mut items = archives(data);
    items.sort_by(|a, b| modified(b).total_cmp(&modified(a)));
    items
        .iter()
        .map(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
            let at = chrono::DateTime::from_timestamp(modified(p) as i64, 0)
                .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%dT%H:%M:%S").to_string())
                .unwrap_or_default();
            json!({"name": name, "size": std::fs::metadata(p).map_or(0, |m| m.len()),
                   "encrypted": name.ends_with(ENCRYPTED), "auto": name.contains("-auto"), "at": at})
        })
        .collect()
}

/// A daily copy, keeping the last seven; None when a recent one exists.
pub fn auto_backup(data: &Path) -> Result<Option<PathBuf>, String> {
    let mut autos: Vec<PathBuf> = archives(data)
        .into_iter()
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("jarvis-") && n.contains("-auto")))
        .collect();
    autos.sort_by(|a, b| modified(a).total_cmp(&modified(b)));
    let newest = autos.last().map_or(0.0, |p| modified(p));
    if crate::events::now() - newest < AUTO_EVERY_HOURS * 3600.0 {
        return Ok(None);
    }
    if !DATABASES.iter().chain(["profile.json"].iter()).any(|name| data.join(name).exists()) {
        return Ok(None);
    }
    let made = create(data, "", "auto")?;
    autos.push(made.clone());
    for old in &autos[..autos.len().saturating_sub(KEEP_AUTO)] {
        let _ = std::fs::remove_file(old);
    }
    Ok(Some(made))
}

// -- putting one back -------------------------------------------------------------------

/// Whether an archive member may come back, or the archive is refused.
fn wanted(name: &str, is_file_or_dir: bool) -> Result<bool, String> {
    let path = Path::new(name);
    let unsafe_path = path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir));
    if unsafe_path || !is_file_or_dir {
        return Err(format!("مسار غير مقبول في النسخة: {name}"));
    }
    let name = name.trim_start_matches("./").trim_end_matches('/');
    if NEVER.contains(&name) {
        return Ok(false);
    }
    let first = path.components().find_map(|c| match c {
        Component::Normal(part) => part.to_str(),
        _ => None,
    });
    Ok(DATABASES.contains(&name) || FILES.contains(&name) || first.is_some_and(|f| FOLDERS.contains(&f)))
}

fn read_archive(data: &Path, archive: &Path, password: &str) -> Result<Vec<u8>, String> {
    let mut path = archive.to_path_buf();
    if !path.is_file() {
        let name = archive.file_name().unwrap_or_default();
        path = backups_dir(data).join(name);
        if !path.is_file() {
            return Err(format!("لا توجد نسخة باسم {}.", name.to_string_lossy()));
        }
    }
    let blob = std::fs::read(&path).map_err(io_error)?;
    if path.to_string_lossy().ends_with(ENCRYPTED) {
        if password.is_empty() {
            return Err("هذه النسخة مشفرة: أدخل كلمة مرورها.".into());
        }
        return decrypt(&blob, password);
    }
    Ok(blob)
}

/// Replace the current data with the archive's, after backing up what is there.
pub fn restore(data: &Path, archive: &Path, password: &str) -> Result<Value, String> {
    let blob = read_archive(data, archive, password)?;
    let staging = tempfile::Builder::new().prefix("jarvis-restore-").tempdir().map_err(io_error)?;
    let broken = |e: std::io::Error| format!("الملف تالف: {e}");
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(blob.as_slice()));
    for entry in tar.entries().map_err(broken)? {
        let mut entry = entry.map_err(broken)?;
        let name = entry.path().map_err(broken)?.to_string_lossy().to_string();
        let kind = entry.header().entry_type();
        if wanted(&name, kind.is_file() || kind.is_dir())? {
            entry.unpack_in(staging.path()).map_err(broken)?;
        }
    }
    for db in DATABASES {
        let copy = staging.path().join(db);
        if copy.is_file() {
            let verdict: String = rusqlite::Connection::open(&copy)
                .and_then(|c| c.query_row("PRAGMA integrity_check", [], |r| r.get(0)))
                .unwrap_or_else(|e| e.to_string());
            if verdict != "ok" {
                return Err(format!("{db} في النسخة تالف: {verdict}"));
            }
        }
    }
    let before = create(data, "", "before-restore")?;
    let mut restored = Vec::new();
    let mut stack = vec![staging.path().to_path_buf()];
    let mut found = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).map_err(io_error)?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                found.push(path);
            }
        }
    }
    found.sort();
    for item in found {
        let rel = item.strip_prefix(staging.path()).map_err(io_error)?.to_path_buf();
        let target = data.join(&rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(io_error)?;
        }
        if rel.to_str().is_some_and(|r| DATABASES.contains(&r)) {
            for extra in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{extra}", target.display()));
            }
        }
        std::fs::copy(&item, &target).map_err(io_error)?;
        private(&target);
        restored.push(rel.to_string_lossy().to_string());
    }
    let previous = before.file_name().unwrap_or_default().to_string_lossy().to_string();
    Ok(json!({"restored": restored, "previous": previous}))
}

/// How many facts and conversation turns the memory holds (to compare after a restore).
pub fn counts(data: &Path) -> Value {
    let path = data.join("memory.db");
    let Ok(conn) = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return json!({});
    };
    let mut out = serde_json::Map::new();
    for table in ["facts", "conversations", "turns"] {
        if let Ok(n) = conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get::<_, i64>(0)) {
            out.insert(table.into(), json!(n));
        }
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(data: &Path) {
        let conn = rusqlite::Connection::open(data.join("memory.db")).unwrap();
        conn.execute_batch("CREATE TABLE facts (id INTEGER, text TEXT); INSERT INTO facts VALUES (1, 'يحب القهوة');").unwrap();
        std::fs::write(data.join("profile.json"), r#"{"name": "x"}"#).unwrap();
        std::fs::create_dir_all(data.join("hermes")).unwrap();
        std::fs::write(data.join("hermes/api.key"), "secret").unwrap();
        std::fs::write(data.join(".env"), "KEY=1").unwrap();
        std::fs::create_dir_all(data.join("workspace/a")).unwrap();
        std::fs::write(data.join("workspace/a/note.md"), "hi").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", data.join("workspace/link")).unwrap();
    }

    #[test]
    fn backs_up_and_restores_without_keys() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        fixture(data);
        let made = create(data, "", "manual").unwrap();
        std::fs::write(data.join("profile.json"), "changed").unwrap();
        std::fs::remove_file(data.join("workspace/a/note.md")).unwrap();
        let out = restore(data, Path::new(made.file_name().unwrap()), "").unwrap();
        let restored: Vec<&str> = out["restored"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(restored, ["memory.db", "profile.json", "workspace/a/note.md"]);
        assert_eq!(std::fs::read_to_string(data.join("profile.json")).unwrap(), r#"{"name": "x"}"#);
        assert_eq!(counts(data), json!({"facts": 1}));
        assert_eq!(listing(data).len(), 2);
    }

    #[test]
    fn encrypted_archives_need_the_password() {
        let dir = tempfile::tempdir().unwrap();
        fixture(dir.path());
        let made = create(dir.path(), "سر", "manual").unwrap();
        assert!(made.to_string_lossy().ends_with(ENCRYPTED));
        assert!(restore(dir.path(), &made, "").unwrap_err().contains("مشفرة"));
        assert!(restore(dir.path(), &made, "wrong").unwrap_err().contains("خاطئة"));
        assert!(restore(dir.path(), &made, "سر").is_ok());
    }

    #[test]
    fn refuses_paths_outside() {
        assert!(wanted("../etc/passwd", true).is_err());
        assert!(wanted("/etc/passwd", true).is_err());
        assert_eq!(wanted("hermes/api.key", true), Ok(false));
        assert_eq!(wanted("random.txt", true), Ok(false));
        assert_eq!(wanted("workspace/x", true), Ok(true));
    }
}
