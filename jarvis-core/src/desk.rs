//! The settings of the dashboard's "Devices & guard" page: changed there, they count at
//! once, without a restart. What was never changed follows `config/jarvis.toml`.
//!
//! Kept in `<data>/desk.json`. (The break reminder keeps its own, `life::breaks`.)

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::config::Settings;
use crate::connectors::telegram::NOTICES;
use crate::life::store::JsonFile;
use crate::tools::power_profile::FOR_GAMES;

const DEFAULT_HEAT: f64 = 92.0;
/// Below it an ordinary busy minute would warn; above it the processor slows itself down.
const HEAT: std::ops::RangeInclusive<f64> = 60.0..=105.0;

/// Changes to make; None leaves a setting as it is.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Changes {
    /// °C; 0 = never warn.
    pub heat_celsius: Option<f64>,
    pub game_performance: Option<bool>,
    /// Names of `telegram::NOTICES`.
    pub notify: Option<Vec<String>>,
}

pub struct DeskPrefs {
    file: JsonFile,
    config: (f64, bool, Vec<String>),
}

impl DeskPrefs {
    pub fn new(data: &Path, settings: &Settings) -> Arc<Self> {
        let read = |table: &str, key: &str| settings.raw.get(table).and_then(|t| t.get(key)).cloned();
        let heat = read("hardware", "alert_celsius").and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).unwrap_or(DEFAULT_HEAT);
        let games = read("desktop", "game_performance").and_then(|v| v.as_bool()).unwrap_or(true);
        let prefs = Self { file: JsonFile::new(data.join("desk.json")), config: (heat.max(0.0), games, settings.telegram.notify.clone()) };
        FOR_GAMES.store(prefs.game_performance(), Ordering::Relaxed);
        Arc::new(prefs)
    }

    fn saved(&self) -> Changes {
        self.file.read()
    }

    pub fn heat_celsius(&self) -> f64 {
        self.saved().heat_celsius.unwrap_or(self.config.0)
    }

    pub fn game_performance(&self) -> bool {
        self.saved().game_performance.unwrap_or(self.config.1)
    }

    pub fn notify(&self) -> Vec<String> {
        self.saved().notify.unwrap_or_else(|| self.config.2.clone())
    }

    pub fn change(&self, changes: Changes) -> Result<(), String> {
        if changes.heat_celsius.is_some_and(|c| c != 0.0 && !HEAT.contains(&c)) {
            return Err(format!("the heat alert must be between {} and {} °C, or 0 for never", HEAT.start(), HEAT.end()));
        }
        let unknown = changes.notify.iter().flatten().find(|name| !NOTICES.iter().any(|(known, _)| known == name));
        if let Some(name) = unknown {
            return Err(format!("no such notice: {name:?}"));
        }
        self.file.update(|saved: &mut Changes| {
            saved.heat_celsius = changes.heat_celsius.or(saved.heat_celsius);
            saved.game_performance = changes.game_performance.or(saved.game_performance);
            saved.notify = changes.notify.or(saved.notify.take());
        }).map_err(|e| e.to_string())?;
        FOR_GAMES.store(self.game_performance(), Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_wins_over_the_config_and_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.telegram.notify = vec!["reminder".into()];
        let prefs = DeskPrefs::new(dir.path(), &settings);
        assert_eq!((prefs.heat_celsius(), prefs.notify()), (DEFAULT_HEAT, vec!["reminder".to_string()]));
        prefs.change(Changes { heat_celsius: Some(80.0), ..Changes::default() }).unwrap();
        prefs.change(Changes { notify: Some(vec![]), ..Changes::default() }).unwrap();
        let again = DeskPrefs::new(dir.path(), &settings);
        assert_eq!((again.heat_celsius(), again.notify().len()), (80.0, 0));
        assert!(prefs.change(Changes { heat_celsius: Some(20.0), ..Changes::default() }).is_err());
        assert!(prefs.change(Changes { notify: Some(vec!["weather".into()]), ..Changes::default() }).is_err());
        prefs.change(Changes { heat_celsius: Some(0.0), ..Changes::default() }).unwrap();
        assert_eq!(prefs.heat_celsius(), 0.0);
    }
}
