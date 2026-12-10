//! Stop a model that keeps making the same tool call.
//!
//! Some models repeat one call (same tool, same arguments) until the step limit runs out,
//! or swing between two calls (A, B, A, B). Each repeat costs time and money and can
//! repeat a side effect. Per conversation turn or per task run:
//! - the 2nd identical call runs, with a note to the model that it is repeating itself;
//! - the 3rd identical call is not run;
//! - A-B-A-B: the next A is refused in unattended task runs and warned about in chat;
//! - tools that wait for progress (status, poll, wait…) get a wider limit, since asking
//!   "is it done yet?" several times is normal for them.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

const WARN_AT: usize = 2;
const BLOCK_AT: usize = 3;
const WAITING_WARN_AT: usize = 5;
const WAITING_BLOCK_AT: usize = 8;

/// Tool names that legitimately repeat: progress checks.
static WAITING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(status|poll|wait|progress|sleep|check_run|list_runs|_events)").unwrap());

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    /// Run it, and add the note to its result.
    Warn(String),
    /// Do not run it; the note is the result.
    Block(String),
}

#[derive(Debug, Default)]
pub struct LoopGuard {
    /// For runs nobody watches: alternation is refused instead of warned.
    strict: bool,
    seen: HashMap<String, usize>,
    order: Vec<String>,
}

/// serde_json keeps object keys sorted, so equal arguments give equal text.
fn fingerprint(name: &str, arguments: &Value) -> String {
    format!("{name}\0{arguments}")
}

impl LoopGuard {
    pub fn new(strict: bool) -> Self {
        Self { strict, ..Self::default() }
    }

    /// Record the call and say whether it may run. The notes are for the model.
    pub fn check(&mut self, name: &str, arguments: &Value) -> Verdict {
        let key = fingerprint(name, arguments);
        let count = self.seen.entry(key.clone()).or_default();
        *count += 1;
        let count = *count;
        let n = self.order.len();
        let alternating =
            n >= 3 && self.order[n - 2] == key && self.order[n - 1] == self.order[n - 3] && self.order[n - 1] != key;
        self.order.push(key);

        let waiting = WAITING.is_match(name);
        let (warn_at, block_at) = if waiting { (WAITING_WARN_AT, WAITING_BLOCK_AT) } else { (WARN_AT, BLOCK_AT) };
        if count >= block_at {
            return Verdict::Block(format!(
                "Not run: {name} was already called {} times with the same arguments and the result \
                 will not change. Use the earlier result, try a different approach, or tell the user \
                 what is blocking you.",
                count - 1
            ));
        }
        if alternating && !waiting {
            let text = format!(
                "You are switching back and forth between {name} and another call with the same \
                 arguments. Stop and decide with what you already have."
            );
            return if self.strict { Verdict::Block(text) } else { Verdict::Warn(text) };
        }
        if count >= warn_at {
            return Verdict::Warn(format!(
                "Note: this is call number {count} of {name} with the same arguments. Do not repeat it \
                 again; use the result."
            ));
        }
        Verdict::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repeats_are_warned_then_blocked() {
        let mut guard = LoopGuard::new(false);
        let args = json!({"path": "/tmp"});
        assert_eq!(guard.check("list_dir", &args), Verdict::Ok);
        assert!(matches!(guard.check("list_dir", &args), Verdict::Warn(_)));
        assert!(matches!(guard.check("list_dir", &args), Verdict::Block(_)));
        assert_eq!(guard.check("list_dir", &json!({"path": "/"})), Verdict::Ok);
    }

    #[test]
    fn waiting_tools_get_more_room() {
        let mut guard = LoopGuard::new(true);
        let verdicts: Vec<Verdict> = (0..8).map(|_| guard.check("task_status", &json!({}))).collect();
        assert_eq!(verdicts[..4], [Verdict::Ok, Verdict::Ok, Verdict::Ok, Verdict::Ok]);
        assert!(matches!(verdicts[4], Verdict::Warn(_)));
        assert!(matches!(verdicts[7], Verdict::Block(_)));
    }

    #[test]
    fn alternation_is_refused_only_when_strict() {
        for (strict, blocked) in [(true, true), (false, false)] {
            let mut guard = LoopGuard::new(strict);
            let (a, b) = (json!({"x": 1}), json!({"y": 2}));
            guard.check("read_file", &a);
            guard.check("list_dir", &b);
            guard.check("read_file", &json!({"x": 3}));
            guard.check("list_dir", &b);
            // order: A B A' B → next A' alternates.
            let verdict = guard.check("read_file", &json!({"x": 3}));
            assert_eq!(matches!(verdict, Verdict::Block(_)), blocked, "{verdict:?}");
        }
    }
}
