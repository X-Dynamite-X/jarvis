//! A small JSON file read whole and written whole: atomically, readable by you only.
//!
//! Every list Jarvis keeps (reminders, tasks, modes) is one of these, in the same layout
//! as the Python version's, so its files can be copied over as they are.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::de::DeserializeOwned;
use serde::Serialize;

pub struct JsonFile {
    path: PathBuf,
    lock: Mutex<()>,
}

impl JsonFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), lock: Mutex::new(()) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The contents, or the default when the file is missing or damaged.
    pub fn read<T: DeserializeOwned + Default>(&self) -> T {
        let _guard = self.lock.lock().unwrap();
        self.load()
    }

    /// Change the contents under the lock and save them; returns what `change` returned.
    pub fn update<T, R>(&self, change: impl FnOnce(&mut T) -> R) -> std::io::Result<R>
    where
        T: DeserializeOwned + Serialize + Default,
    {
        let _guard = self.lock.lock().unwrap();
        let mut data: T = self.load();
        let result = change(&mut data);
        self.save(&data)?;
        Ok(result)
    }

    /// Replace the contents.
    pub fn write<T: Serialize>(&self, data: &T) -> std::io::Result<()> {
        let _guard = self.lock.lock().unwrap();
        self.save(data)
    }

    fn load<T: DeserializeOwned + Default>(&self) -> T {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save<T: Serialize>(&self, data: &T) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("tmp");
        let text = serde_json::to_string_pretty(data).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, text)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&tmp, &self.path)
    }
}

/// The next free id in a list of items that carry one.
pub fn next_id<T>(items: &[T], id: impl Fn(&T) -> i64) -> i64 {
    items.iter().map(id).max().unwrap_or(0) + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_then_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = JsonFile::new(dir.path().join("sub/list.json"));
        assert!(file.read::<Vec<i64>>().is_empty());
        let len = file.update(|items: &mut Vec<i64>| {
            items.push(next_id(items, |i| *i));
            items.len()
        });
        assert_eq!(len.unwrap(), 1);
        assert_eq!(file.read::<Vec<i64>>(), vec![1]);
        let mode = std::fs::metadata(file.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
