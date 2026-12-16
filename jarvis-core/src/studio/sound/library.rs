//! The studio's sounds: FLAC files in `<data>/studio/sounds/` and what is known of each.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::super::library::new_id;
use super::super::models::Work;
use crate::life::store::JsonFile;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    pub id: String,
    /// Music, effect or voice; None for a sound you brought.
    pub work: Option<Work>,
    /// As you said it: the description, or the text that is read aloud.
    pub prompt: String,
    /// As the model read it.
    pub sent: String,
    pub lyrics: String,
    /// The model, or the voice that reads.
    pub model: String,
    /// How long it plays.
    pub length: f64,
    pub seed: u64,
    /// How long it took to make.
    pub seconds: f64,
    pub created: f64,
}

pub struct Sounds {
    folder: PathBuf,
    list: JsonFile,
}

impl Sounds {
    pub fn new(studio: &Path) -> Self {
        Self { folder: studio.join("sounds"), list: JsonFile::new(studio.join("sounds.json")) }
    }

    /// The newest first.
    pub fn all(&self) -> Vec<Sound> {
        let mut all: Vec<Sound> = self.list.read();
        all.reverse();
        all
    }

    pub fn get(&self, id: &str) -> Option<Sound> {
        self.list.read::<Vec<Sound>>().into_iter().find(|s| s.id == id)
    }

    /// The file of a sound in the list (an id that is not there has none).
    pub fn file(&self, id: &str) -> Option<PathBuf> {
        self.get(id).map(|s| self.folder.join(format!("{}.flac", s.id)))
    }

    /// Keep a sound: its file is moved here, its id and time are filled in.
    pub fn add(&self, file: &Path, mut about: Sound) -> Result<Sound, String> {
        use std::os::unix::fs::PermissionsExt;
        (about.id, about.created) = (new_id(), crate::events::now());
        std::fs::create_dir_all(&self.folder).map_err(|e| e.to_string())?;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        std::fs::rename(file, self.folder.join(format!("{}.flac", about.id))).map_err(|e| e.to_string())?;
        self.list.update(|all: &mut Vec<Sound>| all.push(about.clone())).map_err(|e| e.to_string())?;
        Ok(about)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let file = self.file(id).ok_or("no such sound")?;
        self.list.update(|all: &mut Vec<Sound>| all.retain(|s| s.id != id)).map_err(|e| e.to_string())?;
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}
