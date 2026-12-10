//! Which embedding model finds the right passage in *your* documents.
//!
//! ```text
//! jarvis index eval questions.jsonl --models bge-m3,nomic-embed-text
//! ```
//!
//! `questions.jsonl`: one question per line, in the language you ask in, with the file that
//! answers it (any part of its path) and optionally the page or sheet:
//!
//! ```text
//! {"q": "متى ينتهي عقد الإيجار؟", "file": "lease.pdf", "place": "page 3"}
//! ```
//!
//! Every model gets its own throw-away copy of the index built from the same folders, plus
//! "words" (keywords only, no model) as the baseline. A question counts as found when one
//! of the first 5 results comes from that file (and that place, if given). The goal is
//! 85 %. Nothing here changes your real index or settings.

use std::path::Path;
use std::time::Instant;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::knowledge::{EmbedFn, Hit, KnowledgeIndex};

pub const TOP: usize = 5;
pub const GOAL: f64 = 0.85;
pub const WORDS: &str = "words";

#[derive(Debug, Clone, Deserialize)]
pub struct Question {
    pub q: String,
    pub file: String,
    #[serde(default)]
    pub place: String,
}

#[derive(Debug, Clone, Default)]
pub struct Score {
    pub model: String,
    pub found: usize,
    pub total: usize,
    /// Per question.
    pub seconds: f64,
    pub error: String,
    pub missed: Vec<String>,
}

impl Score {
    pub fn rate(&self) -> f64 {
        if self.total == 0 { 0.0 } else { self.found as f64 / self.total as f64 }
    }

    pub fn as_json(&self) -> Value {
        let round = |value: f64, places: i32| (value * 10f64.powi(places)).round() / 10f64.powi(places);
        json!({
            "model": self.model, "found": self.found, "total": self.total,
            "rate": round(self.rate(), 3), "seconds_per_question": round(self.seconds, 2),
            "error": self.error, "missed": self.missed, "meets_goal": self.rate() >= GOAL,
        })
    }
}

pub fn load_questions(path: &Path) -> Result<Vec<Question>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut found = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let question = serde_json::from_str(line)
            .map_err(|e| format!("line {}: needs {{\"q\": ..., \"file\": ...}} ({e})", number + 1))?;
        found.push(question);
    }
    if found.is_empty() {
        return Err("no questions in the file".into());
    }
    Ok(found)
}

pub fn is_hit(question: &Question, hits: &[Hit]) -> bool {
    let (file, place) = (question.file.to_lowercase(), question.place.to_lowercase());
    hits.iter()
        .take(TOP)
        .any(|hit| hit.path.to_lowercase().contains(&file) && (place.is_empty() || hit.place.to_lowercase().contains(&place)))
}

async fn score_model(name: &str, folders: &[String], questions: &[Question], embed: Option<EmbedFn>, workdir: &Path) -> Score {
    let mut score = Score { model: name.into(), total: questions.len(), ..Default::default() };
    if let Some(embed) = &embed {
        if embed(vec!["test".into()]).await.is_none_or(|vectors| vectors.is_empty()) {
            score.error = format!("the model {name} did not answer (ollama pull {name}?)");
            return score;
        }
    }
    let place = workdir.join(name.replace(['/', ':'], "_"));
    let index = match KnowledgeIndex::new(&place, folders, embed) {
        Ok(index) => index,
        Err(e) => {
            score.error = e;
            return score;
        }
    };
    if let Err(e) = index.update(true).await {
        score.error = e;
        return score;
    }
    let started = Instant::now();
    for question in questions {
        if is_hit(question, &index.search(&question.q, TOP).await) {
            score.found += 1;
        } else {
            score.missed.push(question.q.clone());
        }
    }
    score.seconds = started.elapsed().as_secs_f64() / questions.len().max(1) as f64;
    score
}

/// Scores for "words" and each model, best first. `embedder` gives a model's vectors.
pub async fn compare(
    folders: &[String],
    questions: &[Question],
    models: &[String],
    embedder: impl Fn(&str) -> EmbedFn,
) -> Result<Vec<Score>, String> {
    if folders.is_empty() {
        return Err("no folders are indexed: jarvis index add <folder>".into());
    }
    let workdir = tempfile::Builder::new().prefix("jarvis-index-eval-").tempdir().map_err(|e| e.to_string())?;
    let mut scores = Vec::new();
    for name in std::iter::once(WORDS).chain(models.iter().map(String::as_str)) {
        let embed = (name != WORDS).then(|| embedder(name));
        scores.push(score_model(name, folders, questions, embed, workdir.path()).await);
    }
    // Working ones first, then the best rate.
    scores.sort_by(|a, b| (b.error.is_empty(), b.rate()).partial_cmp(&(a.error.is_empty(), a.rate())).unwrap());
    Ok(scores)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn questions_and_hits() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("q.jsonl");
        std::fs::write(&file, "# notes\n{\"q\": \"متى؟\", \"file\": \"Lease.pdf\", \"place\": \"page 3\"}\n").unwrap();
        let questions = load_questions(&file).unwrap();
        let hit = |path: &str, place: &str| Hit { path: path.into(), place: place.into(), text: String::new(), score: 1.0 };
        assert!(is_hit(&questions[0], &[hit("/docs/lease.PDF", "Page 3")]));
        assert!(!is_hit(&questions[0], &[hit("/docs/lease.pdf", "page 4")]));
        std::fs::write(&file, "{\"q\": \"x\"}\n").unwrap();
        assert!(load_questions(&file).unwrap_err().starts_with("line 1"));
        std::fs::write(&file, "# only notes\n").unwrap();
        assert_eq!(load_questions(&file).unwrap_err(), "no questions in the file");
    }

    #[tokio::test]
    async fn words_find_the_file_and_a_silent_model_is_reported() {
        let docs = tempfile::tempdir().unwrap();
        std::fs::write(docs.path().join("lease.txt"), "The lease ends on the first of March.").unwrap();
        std::fs::write(docs.path().join("recipe.txt"), "Bake the bread for forty minutes.").unwrap();
        let questions = vec![Question { q: "when does the lease end".into(), file: "lease".into(), place: String::new() }];
        let folders = vec![docs.path().to_string_lossy().into_owned()];
        let silent = |_: &str| -> EmbedFn { Arc::new(|_| Box::pin(async { None })) };
        let scores = compare(&folders, &questions, &["mute".into()], silent).await.unwrap();
        assert_eq!((scores[0].model.as_str(), scores[0].found), (WORDS, 1));
        assert!(scores[1].error.contains("did not answer"));
        assert_eq!(scores[0].as_json()["meets_goal"], true);
        assert!(compare(&[], &questions, &[], silent).await.is_err());
    }
}
