//! Per-device keys for the dashboard (your phone, a tablet): each can be removed alone.
//!
//! `jarvis device add phone` prints a key once; only its SHA-256 is kept (`devices.json`,
//! 0600, the same file Jarvis's Python server used). The server accepts it like the main
//! token; `jarvis device remove phone` cuts that device off at once (the file is read
//! again when it changes).

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const FILE: &str = "devices.json";
const PREFIX: &str = "jd_";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    sha256: String,
    #[serde(default)]
    added: i64,
}

type Keys = BTreeMap<String, Entry>;

fn digest(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.chars().count())
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub struct DeviceKeys {
    path: PathBuf,
    cache: Mutex<(Option<SystemTime>, Keys)>,
}

impl DeviceKeys {
    pub fn new(data: &Path) -> Self {
        Self { path: data.join(FILE), cache: Mutex::new((None, Keys::new())) }
    }

    fn load(&self) -> Keys {
        let stamp = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        if stamp.is_none() {
            *cache = (None, Keys::new());
        } else if cache.0 != stamp {
            let keys = std::fs::read_to_string(&self.path)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
            *cache = (stamp, keys);
        }
        cache.1.clone()
    }

    fn save(&self, keys: &Keys) -> std::io::Result<()> {
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let part = self.path.with_extension("json.part");
        let _ = std::fs::remove_file(&part);
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
        file.write_all(serde_json::to_string_pretty(keys)?.as_bytes())?;
        std::fs::rename(&part, &self.path)?;
        // Two saves in the same clock tick would keep the same stamp: read it again.
        self.cache.lock().unwrap_or_else(|p| p.into_inner()).0 = None;
        Ok(())
    }

    /// Make a key for `name` (a new one replaces the old); it is returned once, never kept.
    pub fn add(&self, name: &str) -> Result<String, String> {
        if !valid_name(name) {
            return Err("device name: letters, digits, . - _ (up to 40)".into());
        }
        let bytes: [u8; 32] = rand::random();
        let token = format!("{PREFIX}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes));
        let mut keys = self.load();
        keys.insert(name.to_string(), Entry { sha256: digest(&token), added: chrono::Utc::now().timestamp() });
        self.save(&keys).map_err(|e| format!("{}: {e}", self.path.display()))?;
        Ok(token)
    }

    pub fn remove(&self, name: &str) -> Result<bool, String> {
        let mut keys = self.load();
        if keys.remove(name).is_none() {
            return Ok(false);
        }
        self.save(&keys).map_err(|e| format!("{}: {e}", self.path.display()))?;
        Ok(true)
    }

    /// (name, when added as a Unix time), by name.
    pub fn names(&self) -> Vec<(String, i64)> {
        self.load().into_iter().map(|(name, entry)| (name, entry.added)).collect()
    }

    /// The device a key belongs to.
    pub fn check(&self, token: &str) -> Option<String> {
        if !token.starts_with(PREFIX) {
            return None;
        }
        let wanted = digest(token);
        self.load()
            .into_iter()
            .find(|(_, entry)| crate::server::same(&entry.sha256, &wanted))
            .map(|(name, _)| name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_check_remove() {
        let folder = tempfile::tempdir().unwrap();
        let keys = DeviceKeys::new(folder.path());
        assert!(keys.add("my phone").is_err());
        let token = keys.add("phone").unwrap();
        assert!(token.starts_with(PREFIX));
        assert_eq!(keys.check(&token).as_deref(), Some("phone"));
        assert_eq!(keys.check("jd_wrong"), None);
        assert!(!std::fs::read_to_string(folder.path().join(FILE)).unwrap().contains(&token));
        // Another program (the CLI) removing the device is seen at once.
        assert!(DeviceKeys::new(folder.path()).remove("phone").unwrap());
        assert_eq!(keys.check(&token), None);
        assert!(!keys.remove("phone").unwrap());
        assert!(keys.names().is_empty());
    }
}
