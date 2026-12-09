//! The skills folders: your own (read and written here), and outside ones such as
//! `~/.agents/skills` that other assistants use (read only, text skills only).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::def::{parse_skill, render_skill, SkillDef, ENV_REF, SKILL_FILE};
use crate::tools::exec;

/// The skills found, and why the broken ones could not be read (by folder).
pub struct Found {
    pub skills: Vec<(SkillDef, PathBuf)>,
    pub errors: BTreeMap<String, String>,
}

/// Your own skills: one folder each, `<root>/<name>/SKILL.md`.
pub struct SkillStore {
    pub root: PathBuf,
}

impl SkillStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn load(&self) -> Found {
        let mut found = Found { skills: vec![], errors: BTreeMap::new() };
        let Ok(entries) = std::fs::read_dir(&self.root) else { return found };
        let mut folders: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        folders.sort();
        for folder in folders {
            let path = folder.join(SKILL_FILE);
            if !path.is_file() {
                continue;
            }
            let key = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse_skill(&t)) {
                Err(e) => {
                    found.errors.insert(key, e);
                }
                Ok(skill) if found.skills.iter().any(|(s, _)| s.name == skill.name) => {
                    found.errors.insert(key, format!("another skill is already named {}", skill.name));
                }
                Ok(skill) => found.skills.push((skill, folder)),
            }
        }
        found
    }

    pub fn get(&self, name: &str) -> Option<(SkillDef, PathBuf)> {
        self.load().skills.into_iter().find(|(s, _)| s.name == name)
    }

    pub fn save(&self, skill: &SkillDef, replace: bool) -> Result<PathBuf, String> {
        let existing = self.get(&skill.name);
        if existing.is_some() && !replace {
            return Err(format!("a skill named {} already exists", skill.name));
        }
        let folder = existing.map_or_else(|| self.root.join(&skill.name), |(_, folder)| folder);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let path = folder.join(SKILL_FILE);
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, render_skill(skill)).and_then(|()| std::fs::rename(&tmp, &path)).map_err(|e| e.to_string())?;
        Ok(folder)
    }

    pub fn set_enabled(&self, name: &str, enabled: bool) -> Result<SkillDef, String> {
        let (mut skill, _) = self.get(name).ok_or(format!("no skill named {name}"))?;
        skill.enabled = enabled;
        self.save(&skill, true)?;
        Ok(skill)
    }

    pub fn delete(&self, name: &str) -> Result<bool, String> {
        let Some((_, folder)) = self.get(name) else { return Ok(false) };
        let inside = folder.canonicalize().ok().and_then(|f| f.parent().map(Path::to_path_buf)) == self.root.canonicalize().ok();
        if !inside {
            return Err("refusing to delete outside the skills folder".into());
        }
        std::fs::remove_dir_all(&folder).map_err(|e| e.to_string())?;
        Ok(true)
    }
}

/// Where a skill comes from: your own folder, or an outside one (its path).
#[derive(Clone, PartialEq)]
pub enum Source {
    Own,
    Outside(String),
}

/// A skill, the folder it lives in, and where that folder comes from.
pub type Placed = (SkillDef, PathBuf, Source);

/// Your skills and the outside folders together; a name is taken once, yours first.
pub struct SkillManager {
    pub store: SkillStore,
    pub external: Vec<PathBuf>,
}

impl SkillManager {
    pub fn new(root: PathBuf, external: &[String]) -> Self {
        Self { store: SkillStore::new(root), external: external.iter().map(|p| crate::tools::paths::expand(p)).collect() }
    }

    /// Outside skills you switched off (they cannot be edited, so this is kept here).
    fn off_file(&self) -> PathBuf {
        self.store.root.join(".disabled.json")
    }

    fn off(&self) -> Vec<String> {
        std::fs::read_to_string(self.off_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn set_enabled(&self, name: &str, enabled: bool) -> Result<(), String> {
        if self.store.get(name).is_some() {
            return self.store.set_enabled(name, enabled).map(|_| ());
        }
        if !self.all().0.iter().any(|(s, _, _)| s.name == name) {
            return Err(format!("no skill named {name}"));
        }
        let mut off = self.off();
        off.retain(|n| n != name);
        if !enabled {
            off.push(name.into());
        }
        off.sort();
        std::fs::create_dir_all(&self.store.root).map_err(|e| e.to_string())?;
        std::fs::write(self.off_file(), json!(off).to_string()).map_err(|e| e.to_string())
    }

    fn load_outside(folder: &Path, errors: &mut BTreeMap<String, String>) -> Vec<(SkillDef, PathBuf)> {
        let Ok(entries) = std::fs::read_dir(folder) else {
            errors.insert(folder.to_string_lossy().into_owned(), "folder not found".into());
            return vec![];
        };
        let mut subs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        subs.sort();
        let mut found = vec![];
        for sub in subs {
            let path = sub.join(SKILL_FILE);
            if std::fs::symlink_metadata(&path).is_err() {
                continue;
            }
            let base = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let key = format!("{base}/{}", sub.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            let linked = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
            if linked(&sub) || linked(&path) {
                errors.insert(key, "symlinks are not followed".into());
                continue;
            }
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse_skill(&t)) {
                Err(e) => {
                    errors.insert(key, e);
                }
                Ok(skill) if skill.kind != "instructions" => {
                    errors.insert(key, "outside folders may hold text skills only".into());
                }
                Ok(skill) => found.push((skill, sub)),
            }
        }
        found
    }

    /// Every skill — your own first — and the errors met on the way.
    pub fn all(&self) -> (Vec<Placed>, BTreeMap<String, String>) {
        let own = self.store.load();
        let mut errors = own.errors;
        let mut out: Vec<Placed> = own.skills.into_iter().map(|(s, p)| (s, p, Source::Own)).collect();
        let off = self.off();
        for folder in &self.external {
            for (mut skill, path) in Self::load_outside(folder, &mut errors) {
                if out.iter().any(|(s, _, _)| s.name == skill.name) {
                    continue;
                }
                if off.contains(&skill.name) {
                    skill.enabled = false;
                }
                out.push((skill, path, Source::Outside(folder.to_string_lossy().into_owned())));
            }
        }
        (out, errors)
    }

    pub fn status(&self) -> Value {
        let (all, errors) = self.all();
        let skills: Vec<Value> = all
            .iter()
            .map(|(skill, folder, source)| {
                let mut info = describe(skill, folder);
                info["source"] = json!(match source {
                    Source::Own => "own",
                    Source::Outside(path) => path,
                });
                info["editable"] = json!(*source == Source::Own);
                info
            })
            .collect();
        json!({
            "dir": self.store.root, "external": self.external, "skills": skills, "errors": errors,
        })
    }
}

/// A skill as the dashboard shows it: its fields, its tool, and whether it can run now.
pub fn describe(skill: &SkillDef, folder: &Path) -> Value {
    let mut info = skill.to_value();
    info["tool"] = json!(super::tools::tool_name(skill));
    info["folder"] = json!(folder);
    info["ready"] = json!(true);
    info["problem"] = json!("");
    if skill.kind == "command" {
        let program = crate::tools::paths::expand(&skill.command[0]);
        let program = program.to_string_lossy();
        if !program.contains('{') && exec::which(&program).is_none() {
            info["ready"] = json!(false);
            info["problem"] = json!(format!("program not found: {}", skill.command[0]));
        }
    }
    let written = format!("{}{}", serde_json::to_string(&info["request"]).unwrap_or_default(), json!(skill.env));
    let mut missing: Vec<String> =
        ENV_REF.captures_iter(&written).map(|c| c[1].to_string()).filter(|n| std::env::var_os(n).is_none()).collect();
    missing.sort();
    missing.dedup();
    if !missing.is_empty() {
        info["ready"] = json!(false);
        info["problem"] = json!(format!("missing in .env: {}", missing.join(", ")));
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "---\nname: notes\ndescription: Keep notes\n---\nShort.\n";

    #[test]
    fn own_skills_are_saved_switched_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let store = SkillStore::new(dir.path().join("skills"));
        let skill = parse_skill(TEXT).unwrap();
        store.save(&skill, false).unwrap();
        assert!(store.save(&skill, false).is_err());
        assert!(!store.set_enabled("notes", false).unwrap().enabled);
        assert!(!store.get("notes").unwrap().0.enabled);
        std::fs::create_dir_all(dir.path().join("skills/broken")).unwrap();
        std::fs::write(dir.path().join("skills/broken/SKILL.md"), "no front matter").unwrap();
        assert!(store.load().errors.contains_key("broken"));
        assert!(store.delete("notes").unwrap());
        assert!(store.get("notes").is_none());
    }

    #[test]
    fn outside_folders_give_text_skills_only() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("agents");
        for (name, text) in [
            ("notes", TEXT.to_string()),
            ("tool", "---\nname: tool\ndescription: d\nkind: command\ncommand: [ls]\n---\n".to_string()),
        ] {
            std::fs::create_dir_all(outside.join(name)).unwrap();
            std::fs::write(outside.join(name).join(SKILL_FILE), text).unwrap();
        }
        let manager = SkillManager::new(dir.path().join("own"), &[outside.to_string_lossy().into_owned()]);
        let (all, errors) = manager.all();
        assert_eq!(all.len(), 1);
        assert!(errors.values().any(|e| e.contains("text skills only")));
        manager.set_enabled("notes", false).unwrap();
        assert!(!manager.all().0[0].0.enabled);
        assert!(manager.status()["skills"][0]["editable"] == false);
    }
}
