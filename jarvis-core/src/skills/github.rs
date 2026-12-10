//! A text skill from GitHub, read at one exact commit: shown first, then saved exactly as
//! shown (the digest must match), marked as from GitHub, its files never executable.

use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::def::{parse_skill, SKILL_FILE};
use super::store::SkillStore;

const API: &str = "https://api.github.com";
const MAX_FILES: usize = 40;
const MAX_BYTES: u64 = 1_000_000;

static GH_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:https://github\.com/)?(?P<owner>[\w.-]+)/(?P<repo>[\w.-]+)(?:/(?:tree|blob)/(?P<ref>[\w./-]+?))?(?:/(?P<path>[^?#]*?))?/?(?:[?#].*)?$",
    )
    .expect("valid")
});
static SHA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9a-f]{40}$").expect("valid"));

/// owner, repo, ref, path from a GitHub link (or `owner/repo/path`).
pub fn parse_github(url: &str) -> Result<(String, String, String, String), String> {
    let url = url.trim();
    let url = url.strip_suffix("/SKILL.md").unwrap_or(url);
    let url = url.strip_suffix(".git").unwrap_or(url);
    let found = GH_URL.captures(url).ok_or("give a GitHub link like https://github.com/owner/repo/tree/main/skills/x")?;
    let part = |name: &str| found.name(name).map_or("", |m| m.as_str()).to_string();
    let (mut reference, mut path) = (part("ref"), part("path").trim_matches('/').to_string());
    if reference.contains('/') && path.is_empty() {
        // tree/main/skills/x: the branch has no slash here
        let (branch, rest) = reference.split_once('/').map(|(b, r)| (b.to_string(), r.to_string())).unwrap_or_default();
        (reference, path) = (branch, rest);
    }
    if path.split('/').any(|p| p == "..") {
        return Err("bad path".into());
    }
    Ok((part("owner"), part("repo"), if reference.is_empty() { "HEAD".into() } else { reference }, path))
}

/// What was read: shown to you, then saved as it is.
pub struct Fetched {
    pub name: String,
    pub description: String,
    pub text: String,
    pub files: BTreeMap<String, Vec<u8>>,
    pub source: String,
    pub commit: String,
    pub digest: String,
}

impl Fetched {
    pub fn preview(&self) -> Value {
        let sizes: BTreeMap<&String, usize> = self.files.iter().map(|(k, v)| (k, v.len())).collect();
        json!({"preview": true, "name": self.name, "description": self.description, "text": self.text,
               "files": sizes, "source": self.source, "commit": self.commit, "digest": self.digest})
    }
}

struct Github {
    http: reqwest::Client,
}

impl Github {
    async fn fetch(&self, url: &str, query: &[(&str, &str)]) -> Result<reqwest::Response, String> {
        let mut last = String::new();
        for attempt in 0..3u32 {
            // GitHub sometimes drops a connection: try again.
            match self.http.get(url).query(query).send().await {
                Ok(response) => return Ok(response),
                Err(e) => last = if e.is_timeout() { "TimeoutException".into() } else { "TransportError".into() },
            }
            tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt + 1))).await;
        }
        Err(format!("GitHub: {last}"))
    }

    async fn get(&self, endpoint: &str, query: &[(&str, &str)]) -> Result<Value, String> {
        let response = self.fetch(&format!("{API}{endpoint}"), query).await?;
        match response.status().as_u16() {
            404 => Err("not found on GitHub (private repository or wrong path?)".into()),
            status if status >= 400 => Err(format!("GitHub answered HTTP {status}")),
            _ => response.json().await.map_err(|_| "GitHub answered something that is not JSON".into()),
        }
    }
}

/// Read a skill folder from GitHub at one exact commit, without saving anything.
pub async fn fetch_github_skill(url: &str, commit: &str) -> Result<Fetched, String> {
    let (owner, repo, reference, path) = parse_github(url)?;
    let http = reqwest::Client::builder()
        .user_agent("jarvis-skills")
        .default_headers([(reqwest::header::ACCEPT, "application/vnd.github+json".parse().expect("valid"))].into_iter().collect())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let github = Github { http };
    let sha = if commit.is_empty() {
        github.get(&format!("/repos/{owner}/{repo}/commits/{reference}"), &[]).await?["sha"].as_str().unwrap_or("").to_string()
    } else {
        commit.to_string()
    };
    if !SHA.is_match(&sha) {
        return Err("bad commit id".into());
    }
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total = 0u64;
    let mut folders = vec![(path.clone(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let listing = github.get(&format!("/repos/{owner}/{repo}/contents/{folder}"), &[("ref", &sha)]).await?;
        let entries = if listing.is_object() { vec![listing] } else { listing.as_array().cloned().unwrap_or_default() };
        for entry in entries {
            let full = entry["path"].as_str().unwrap_or("");
            let relative = if path.is_empty() { full.to_string() } else { full.get(path.len()..).unwrap_or("").trim_start_matches('/').to_string() };
            let kind = entry["type"].as_str().unwrap_or("");
            if kind == "dir" && depth < 3 {
                folders.push((full.to_string(), depth + 1));
                continue;
            }
            if kind != "file" {
                // Symlinks and submodules are refused.
                return Err(format!("{relative}: only plain files are accepted ({kind})"));
            }
            total += entry["size"].as_u64().unwrap_or(0);
            if files.len() >= MAX_FILES || total > MAX_BYTES {
                return Err("the skill is too big (40 files / 1 MB at most)".into());
            }
            let raw = github.fetch(entry["download_url"].as_str().unwrap_or(""), &[]).await?;
            if raw.status().as_u16() != 200 {
                return Err(format!("{relative}: download failed"));
            }
            files.insert(relative, raw.bytes().await.map_err(|_| "download failed")?.to_vec());
        }
    }
    let text = String::from_utf8_lossy(files.get(SKILL_FILE).ok_or("no SKILL.md in that folder")?).into_owned();
    let skill = parse_skill(&text)?;
    if skill.kind != "instructions" {
        return Err("skills from GitHub may be text only; write program skills yourself".into());
    }
    let mut digest = Sha256::new();
    for (name, data) in &files {
        digest.update(name.as_bytes());
        digest.update(data);
    }
    let source = format!("https://github.com/{owner}/{repo}/tree/{sha}/{path}").trim_end_matches('/').to_string();
    Ok(Fetched {
        name: skill.name,
        description: skill.description,
        text,
        files,
        source,
        commit: sha,
        digest: digest.finalize().iter().map(|b| format!("{b:02x}")).collect(),
    })
}

/// Save what was shown: SKILL.md (marked as from GitHub) and its files, read as data.
pub fn install_github_skill(store: &SkillStore, fetched: &Fetched) -> Result<std::path::PathBuf, String> {
    let mut skill = parse_skill(&fetched.text)?;
    skill.origin = "github".into();
    if store.get(&skill.name).is_some() {
        return Err(format!("a skill named {} already exists", skill.name));
    }
    let outside = |relative: &String| relative.starts_with('/') || relative.split('/').any(|p| p == ".." || p.is_empty());
    if let Some(relative) = fetched.files.keys().find(|r| outside(r)) {
        return Err(format!("{relative}: outside the skill folder"));
    }
    let folder = store.root.join(&skill.name);
    std::fs::create_dir_all(&store.root).map_err(|e| e.to_string())?;
    std::fs::create_dir(&folder).map_err(|e| e.to_string())?;
    for (relative, data) in &fetched.files {
        let target = folder.join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&target, data).map_err(|e| e.to_string())?;
        // Never executable: scripts are read, not run, by the skill.
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).map_err(|e| e.to_string())?;
    }
    store.save(&skill, true)?;
    let record = json!({"source": fetched.source, "commit": fetched.commit, "digest": fetched.digest});
    std::fs::write(folder.join(".source.json"), serde_json::to_string_pretty(&record).unwrap_or_default()).map_err(|e| e.to_string())?;
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_links() {
        let parts = |u: &str| parse_github(u).unwrap();
        assert_eq!(parts("https://github.com/acme/skills/tree/main/pdf"), ("acme".into(), "skills".into(), "main".into(), "pdf".into()));
        assert_eq!(parts("acme/skills"), ("acme".into(), "skills".into(), "HEAD".into(), String::new()));
        assert_eq!(parts("https://github.com/acme/skills/blob/v2/a/b/SKILL.md").3, "a/b");
        assert!(parse_github("https://github.com/acme/skills/tree/main/../x").is_err());
        assert!(parse_github("not a link").is_err());
    }

    #[test]
    fn installed_files_stay_inside_and_are_not_programs() {
        let dir = tempfile::tempdir().unwrap();
        let store = SkillStore::new(dir.path().join("skills"));
        let text = "---\nname: pdf\ndescription: PDFs\n---\nRead {dir}/notes.md\n".to_string();
        let mut files = BTreeMap::from([(SKILL_FILE.to_string(), text.clone().into_bytes()), ("bin/run.sh".to_string(), b"echo".to_vec())]);
        let fetched = |files: BTreeMap<String, Vec<u8>>| Fetched {
            name: "pdf".into(), description: "PDFs".into(), text: text.clone(), files,
            source: "s".into(), commit: "c".into(), digest: "d".into(),
        };
        let folder = install_github_skill(&store, &fetched(files.clone())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(folder.join("bin/run.sh")).unwrap().permissions().mode() & 0o777, 0o644);
        assert_eq!(store.get("pdf").unwrap().0.origin, "github");
        std::fs::remove_dir_all(&folder).unwrap();
        files.insert("../escape".into(), vec![]);
        assert!(install_github_skill(&store, &fetched(files)).is_err());
        assert!(!folder.exists(), "nothing is written when a path leaves the folder");
    }
}
