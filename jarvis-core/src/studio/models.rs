//! The studio's models. A model is a card: its files and how it likes to be run, nothing in
//! the code. Changing the model of a job, or adding one that came out yesterday, is a
//! change of card or of choice, made in the dashboard.
//!
//! The built-in cards are `models/studio/cards.json`; yours, and which model does which
//! job, are kept in `<data>/studio/models.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::life::store::JsonFile;

const BUILT_IN: &str = include_str!("../../../models/studio/cards.json");
/// The parts a model may be made of: the engine's own option names. Only these, so that a
/// card cannot set any other option of the engine.
pub const PARTS: &[&str] = &[
    "diffusion-model", "model", "vae", "llm", "llm_vision", "t5xxl", "clip_l", "clip_g", "taesd",
];
const ENDINGS: &[&str] = &["gguf", "safetensors", "sft", "ckpt", "pth", "pt"];
pub const SMALLEST: u32 = 256;
pub const LARGEST: u32 = 2048;

/// What the studio does with a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Work {
    Create,
    Edit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub name: String,
    /// Part (one of [`PARTS`]) → file, in the models folder or a full path.
    pub files: BTreeMap<String, String>,
    pub steps: u32,
    pub cfg: f64,
    /// The longer side it draws unless asked otherwise, and the longest it can.
    #[serde(default = "usual_size")]
    pub size: u32,
    #[serde(default = "usual_max")]
    pub max_size: u32,
    /// Can it change a picture it is given?
    #[serde(default)]
    pub edits: bool,
    /// Free memory it needs at 512 × 512.
    #[serde(default = "usual_memory")]
    pub memory_gb: f64,
    /// Empty = the engine's choice.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sampler: String,
}

fn usual_size() -> u32 {
    512
}
fn usual_max() -> u32 {
    1024
}
fn usual_memory() -> f64 {
    4.0
}

impl Card {
    fn check(&self) -> Result<(), String> {
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.');
        if self.id.is_empty() || self.id.len() > 60 || !self.id.chars().all(plain) {
            return Err("the model's id may hold small letters, digits, - _ and . only".into());
        }
        if self.name.trim().is_empty() {
            return Err("give the model a name".into());
        }
        if let Some(part) = self.files.keys().find(|part| !PARTS.contains(&part.as_str())) {
            return Err(format!("unknown part {part:?} (known: {})", PARTS.join(", ")));
        }
        if !self.files.contains_key("diffusion-model") && !self.files.contains_key("model") {
            return Err("choose the model's main file".into());
        }
        if self.files.values().any(|file| file.trim().is_empty() || file.starts_with('-')) {
            return Err("a part has no file".into());
        }
        if !(1..=100).contains(&self.steps) || !(0.0..=30.0).contains(&self.cfg) {
            return Err("steps must be 1 to 100 and cfg 0 to 30".into());
        }
        if !(SMALLEST..=LARGEST).contains(&self.size) || !(self.size..=LARGEST).contains(&self.max_size) {
            return Err(format!("sizes must be {SMALLEST} to {LARGEST}, the usual one not above the longest"));
        }
        if !(0.5..=512.0).contains(&self.memory_gb) {
            return Err("the memory it needs must be 0.5 to 512 GB".into());
        }
        Ok(())
    }

    /// Free memory for a picture of this size. Measured here: about 3 GB more at 1024 than at 512.
    pub fn memory_for(&self, width: u32, height: u32) -> f64 {
        let megapixels = f64::from(width) * f64::from(height) / 1_048_576.0;
        self.memory_gb + 4.0 * (megapixels - 0.25).max(0.0)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    models: Vec<Card>,
    chosen: BTreeMap<Work, String>,
}

pub struct Models {
    built_in: Vec<Card>,
    file: JsonFile,
    folder: PathBuf,
}

impl Models {
    pub fn new(studio: &Path, folder: PathBuf) -> Self {
        let built_in = serde_json::from_str(BUILT_IN).expect("cards.json is checked by a test");
        Self { built_in, file: JsonFile::new(studio.join("models.json")), folder }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Every card; one of yours replaces a built-in one with the same id.
    pub fn all(&self) -> Vec<Card> {
        let mine = self.file.read::<Saved>().models;
        let mut all: Vec<Card> = self.built_in.iter().filter(|c| mine.iter().all(|m| m.id != c.id)).cloned().collect();
        all.extend(mine);
        all
    }

    pub fn is_mine(&self, id: &str) -> bool {
        self.file.read::<Saved>().models.iter().any(|m| m.id == id)
    }

    pub fn path_of(&self, file: &str) -> PathBuf {
        self.folder.join(crate::tools::paths::expand(file))
    }

    /// The card's files that are not on this computer.
    pub fn missing(&self, card: &Card) -> Vec<String> {
        card.files.values().filter(|file| !self.path_of(file).is_file()).cloned().collect()
    }

    /// By id, or by a part of its name ("klein").
    pub fn find(&self, wanted: &str) -> Result<Card, String> {
        let all = self.all();
        let needle = wanted.trim().to_lowercase();
        if let Some(card) = all.iter().find(|c| c.id == needle || c.name.to_lowercase() == needle) {
            return Ok(card.clone());
        }
        let close: Vec<&Card> = all.iter().filter(|c| !needle.is_empty() && (c.name.to_lowercase().contains(&needle) || c.id.contains(&needle))).collect();
        match close.as_slice() {
            [one] => Ok((*one).clone()),
            _ => Err(format!("which model? There are: {}", all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", "))),
        }
    }

    /// The model that does this work: the chosen one, else the first that can and is here.
    pub fn for_work(&self, work: Work) -> Result<Card, String> {
        let all = self.all();
        let can = |card: &&Card| work == Work::Create || card.edits;
        if let Some(card) = self.file.read::<Saved>().chosen.get(&work).and_then(|id| all.iter().find(|c| &c.id == id)).filter(can) {
            return Ok(card.clone());
        }
        let able: Vec<&Card> = all.iter().filter(can).collect();
        able.iter().find(|c| self.missing(c).is_empty()).or(able.first()).map(|c| (*c).clone())
            .ok_or_else(|| "no model can do this: add one in the studio".into())
    }

    pub fn choose(&self, work: Work, wanted: &str) -> Result<Card, String> {
        let card = self.find(wanted)?;
        if work == Work::Edit && !card.edits {
            return Err(format!("{} cannot change pictures", card.name));
        }
        self.file.update(|saved: &mut Saved| saved.chosen.insert(work, card.id.clone())).map_err(|e| e.to_string())?;
        Ok(card)
    }

    /// Add a card, or replace the one with its id.
    pub fn save(&self, card: Card) -> Result<(), String> {
        card.check()?;
        self.file.update(|saved: &mut Saved| {
            saved.models.retain(|m| m.id != card.id);
            saved.models.push(card);
        }).map_err(|e| e.to_string())
    }

    /// Forget one of your cards (its files stay). A built-in one it replaced is back.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let gone = self.file.update(|saved: &mut Saved| {
            let before = saved.models.len();
            saved.models.retain(|m| m.id != id);
            before != saved.models.len()
        }).map_err(|e| e.to_string())?;
        if gone { Ok(()) } else { Err("that is not one of your own models".into()) }
    }

    /// The model files in the folder, for the list to choose from.
    pub fn files(&self) -> Vec<String> {
        let mut found = vec![];
        let mut folders = vec![(self.folder.clone(), 0)];
        while let Some((folder, depth)) = folders.pop() {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() && depth < 3 {
                    folders.push((path, depth + 1));
                } else if path.extension().is_some_and(|e| ENDINGS.contains(&e.to_string_lossy().to_lowercase().as_str())) {
                    found.extend(path.strip_prefix(&self.folder).ok().map(|p| p.to_string_lossy().into_owned()));
                }
            }
        }
        found.sort();
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn studio() -> (tempfile::TempDir, Models) {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path(), dir.path().join("files"));
        std::fs::create_dir_all(dir.path().join("files/new")).unwrap();
        (dir, models)
    }

    #[test]
    fn the_built_in_cards_are_sound() {
        let (_dir, models) = studio();
        assert!(models.all().len() >= 2);
        for card in models.all() {
            card.check().unwrap();
        }
        // Z-Image drew bodies right where klein lost limbs (compared 2026-12-15); klein edits.
        assert_eq!(models.for_work(Work::Create).unwrap().id, "z-image-turbo");
        assert_eq!(models.for_work(Work::Edit).unwrap().id, "flux2-klein-4b");
    }

    #[test]
    fn a_new_model_is_a_card_and_a_choice() {
        let (dir, models) = studio();
        std::fs::write(dir.path().join("files/new/future.gguf"), b"x").unwrap();
        std::fs::write(dir.path().join("files/readme.txt"), b"x").unwrap();
        assert_eq!(models.files(), ["new/future.gguf"]);
        let mut card = models.find("klein").unwrap();
        card.id = "future-9".into();
        card.name = "Future 9".into();
        card.files = BTreeMap::from([("diffusion-model".to_string(), "new/future.gguf".to_string())]);
        models.save(card.clone()).unwrap();
        assert!(models.missing(&card).is_empty());
        assert_eq!(models.choose(Work::Create, "future").unwrap().id, "future-9");
        assert_eq!(models.for_work(Work::Create).unwrap().id, "future-9");
        // Forgotten: the work goes back to a model that exists.
        models.remove("future-9").unwrap();
        assert_ne!(models.for_work(Work::Create).unwrap().id, "future-9");
        assert!(models.remove("flux2-klein-4b").is_err());
        assert!(models.choose(Work::Edit, "z-image").is_err());
        assert!(models.find("image-that-never-was").is_err());
    }

    #[test]
    fn a_card_cannot_reach_other_engine_options() {
        let (_dir, models) = studio();
        let good = models.find("klein").unwrap();
        for (part, file) in [("listen-ip", "0.0.0.0"), ("vae", "--listen-ip"), ("vae", " ")] {
            let mut card = good.clone();
            card.files.insert(part.into(), file.into());
            assert!(models.save(card).is_err(), "{part} {file}");
        }
        let card = Card { id: "../x".into(), ..good };
        assert!(models.save(card).is_err());
    }
}
