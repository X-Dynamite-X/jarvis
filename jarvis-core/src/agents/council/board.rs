//! The council's shared board: every proposal, critique, revision and judgment, in order.

use std::sync::LazyLock;

use fancy_regex::Regex;
use serde::Serialize;

/// A critique scores the proposals it reviews as "7/10", "8.5 / 10"…
static SCORE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?<!\d)(10|[0-9])(?:\.\d+)?\s*/\s*10\b").expect("valid score pattern"));

/// Every 0–10 score a critic wrote.
pub fn extract_scores(text: &str) -> Vec<f64> {
    SCORE
        .find_iter(text)
        .filter_map(Result::ok)
        .filter_map(|m| m.as_str().split('/').next()?.trim().parse::<f64>().ok())
        .filter(|score| (0.0..=10.0).contains(score))
        .collect()
}

/// proposal | critique | revision | judgment
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub round: u32,
    pub phase: &'static str,
    pub member: String,
    pub role: &'static str,
    pub model: String,
    pub content: String,
    pub diff: String,
    pub scores: Vec<f64>,
    pub created_at: f64,
}

pub struct Blackboard {
    /// Critics agree when every score they gave this round is at least this.
    consensus_score: f64,
    entries: Vec<Entry>,
}

impl Default for Blackboard {
    fn default() -> Self {
        Self { consensus_score: 9.0, entries: vec![] }
    }
}

impl Blackboard {
    pub fn post(&mut self, round: u32, phase: &'static str, seat: &super::Seat, content: &str, diff: &str) {
        let scores = if seat.role == "critic" { extract_scores(content) } else { vec![] };
        self.entries.push(Entry {
            round, phase, member: seat.name.clone(), role: seat.role, model: seat.model.clone(),
            content: content.into(), diff: diff.into(), scores, created_at: crate::events::now(),
        });
    }

    /// Every critic of `round` scored every proposal high enough: no need for more rounds.
    pub fn consensus_reached(&self, round: u32) -> bool {
        let scores: Vec<f64> = self
            .entries
            .iter()
            .filter(|e| e.round == round && e.phase == "critique")
            .flat_map(|e| e.scores.iter().copied())
            .collect();
        !scores.is_empty() && scores.iter().all(|s| *s >= self.consensus_score)
    }

    /// What the other workers proposed in `round`, for a worker's revision.
    pub fn peer_proposals(&self, round: u32, except: &str) -> String {
        self.entries
            .iter()
            .filter(|e| e.round == round && matches!(e.phase, "proposal" | "revision") && e.member != except)
            .map(|e| {
                let mut block = format!("### Peer ({} · {})\n{}", e.member, e.model, e.content);
                if !e.diff.is_empty() {
                    block += &diff_block(&e.member, &e.diff);
                }
                block
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
}

/// A worker's diff inside a prompt, cut to a size a model can read.
pub fn diff_block(member: &str, diff: &str) -> String {
    let cut: String = diff.chars().take(4000).collect();
    format!("\n\n#### Git Diff ({member})\n```diff\n{cut}\n```")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::council::Seat;

    #[test]
    fn scores_are_read_like_jarvis() {
        assert_eq!(extract_scores("A: 7/10, B: 8.5 / 10, C: 10/10"), vec![7.0, 8.5, 10.0]);
        // A number glued to a longer one, or out of range, is not a score.
        assert_eq!(extract_scores("110/10 and 11/10 and 3/100"), Vec::<f64>::new());
        // Same answers as Jarvis on the edges.
        assert_eq!(extract_scores("score 10.5/10 x 0/10"), vec![0.0]);
        assert_eq!(extract_scores("٨/10 and 9/10."), vec![9.0]);
        assert_eq!(extract_scores("(9/10)x 7/10a"), vec![9.0]);
    }

    #[test]
    fn consensus_needs_every_score_high() {
        let critic = Seat::new("critic-1", "m", "critic");
        let mut board = Blackboard::default();
        board.post(1, "critique", &critic, "9/10 and 9.5/10", "");
        assert!(board.consensus_reached(1));
        board.post(1, "critique", &critic, "6/10", "");
        assert!(!board.consensus_reached(1));
        assert!(!board.consensus_reached(2));
    }

    #[test]
    fn peers_leave_out_the_asking_worker() {
        let (one, two) = (Seat::new("worker-1", "a", "worker"), Seat::new("worker-2", "b", "worker"));
        let mut board = Blackboard::default();
        board.post(1, "proposal", &one, "mine", "");
        board.post(1, "proposal", &two, "theirs", "+x");
        let peers = board.peer_proposals(1, "worker-1");
        assert!(peers.starts_with("### Peer (worker-2 · b)\ntheirs"));
        assert!(peers.contains("```diff\n+x\n```") && !peers.contains("mine"));
    }
}
