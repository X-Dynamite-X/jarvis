//! The models that make sounds, as cards like those of the pictures: the built-in ones are
//! `models/studio/sounds.json`, yours are kept in `<data>/studio/sound_models.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::super::models::{check_names, ModelCard, Models, Work};

const BUILT_IN: &str = include_str!("../../../../models/studio/sounds.json");
/// The longest sound any model may be asked for.
pub const LONGEST: f64 = 600.0;

/// The program that runs a model. Each takes its own kind of files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Program {
    /// acestep.cpp: songs and music.
    Acestep,
    /// sa3.cpp: Stable Audio 3, effects or music.
    Sa3,
}

impl Program {
    pub const ALL: &[Program] = &[Program::Acestep, Program::Sa3];

    /// The files a model of it is made of; all are needed.
    pub fn parts(self) -> &'static [&'static str] {
        match self {
            Self::Acestep => &["dit", "lm", "embedding", "vae"],
            Self::Sa3 => &["dit", "same", "cond", "t5", "tok"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundCard {
    pub id: String,
    pub name: String,
    pub engine: Program,
    /// `music`, `effect` or both.
    pub makes: Vec<Work>,
    pub files: BTreeMap<String, String>,
    pub steps: u32,
    /// The usual length, the shortest and the longest.
    pub seconds: f64,
    pub min_seconds: f64,
    pub max_seconds: f64,
    pub memory_gb: f64,
}

impl ModelCard for SoundCard {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }

    fn can(&self, work: Work) -> bool {
        self.makes.contains(&work)
    }

    fn check(&self) -> Result<(), String> {
        check_names(self, self.engine.parts())?;
        if let Some(part) = self.engine.parts().iter().find(|part| !self.files.contains_key(**part)) {
            return Err(format!("choose the file of the part {part}"));
        }
        if self.makes.is_empty() || self.makes.iter().any(|work| !matches!(work, Work::Music | Work::Effect)) {
            return Err("say whether the model makes music or sound effects".into());
        }
        if !(1..=200).contains(&self.steps) {
            return Err("steps must be 1 to 200".into());
        }
        let ordered = 0.5 <= self.min_seconds && self.min_seconds <= self.seconds && self.seconds <= self.max_seconds && self.max_seconds <= LONGEST;
        if !ordered {
            return Err(format!("the lengths must be 0.5 to {LONGEST} seconds, the usual one between the shortest and the longest"));
        }
        if !(0.5..=512.0).contains(&self.memory_gb) {
            return Err("the memory it needs must be 0.5 to 512 GB".into());
        }
        Ok(())
    }
}

pub fn models(studio: &Path, folder: PathBuf) -> Models<SoundCard> {
    Models::of(BUILT_IN, studio.join("sound_models.json"), folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_cards_are_sound_and_yours_take_their_place() {
        let dir = tempfile::tempdir().unwrap();
        let models = models(dir.path(), dir.path().into());
        for card in models.all() {
            card.check().unwrap();
        }
        assert_eq!(models.for_work(Work::Music).unwrap().engine, Program::Acestep);
        let effects = models.for_work(Work::Effect).unwrap();
        let mine = SoundCard { id: "mine".into(), name: "Mine".into(), makes: vec![Work::Music, Work::Effect], ..effects.clone() };
        models.save(mine).unwrap();
        assert_eq!(models.choose(Work::Music, "mine").unwrap().id, "mine");
        assert_eq!(models.for_work(Work::Music).unwrap().id, "mine");
        assert_eq!(models.for_work(Work::Effect).unwrap().id, effects.id);
        assert!(models.choose(Work::Effect, "ace-step").unwrap_err().contains("cannot make sound effects"));

        let wrong = |change: fn(&mut SoundCard)| {
            let mut card = effects.clone();
            change(&mut card);
            models.save(card).is_err()
        };
        assert!(wrong(|c| { c.files.remove("tok"); }));
        assert!(wrong(|c| { c.files.insert("out".into(), "x".into()); }));
        assert!(wrong(|c| c.makes = vec![Work::Video]));
        assert!(wrong(|c| c.max_seconds = 2.0));
    }
}
