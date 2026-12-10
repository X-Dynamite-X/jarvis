//! Daily and monthly spending caps for cloud models.
//!
//! Spending comes from the usage log. Calls without a known price count as zero here:
//! add them to `prices.json` for the cap to see them.
//!
//! - at `warn_at` (80 %) of a cap: one `budget_warning` event per day and level;
//! - at 100 %: with `over = "local"` only models on this machine answer; with
//!   `over = "ask"` you are asked once (on screen) and, if you agree, Jarvis keeps
//!   going until the end of that day.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::config::BudgetConfig;
use crate::usage;

#[derive(Debug, Clone, PartialEq)]
pub struct BudgetStatus {
    /// "ok" | "warn" | "over" | "off"
    pub level: &'static str,
    pub spent_day: f64,
    pub spent_month: f64,
    pub daily_usd: f64,
    pub monthly_usd: f64,
    pub reason: String,
}

impl BudgetStatus {
    pub fn as_json(&self) -> Value {
        let round4 = |v: f64| (v * 1e4).round() / 1e4;
        json!({"level": self.level, "spent_day": round4(self.spent_day), "spent_month": round4(self.spent_month),
               "daily_usd": self.daily_usd, "monthly_usd": self.monthly_usd, "reason": self.reason})
    }

    pub fn over(&self) -> bool {
        self.level == "over"
    }
}

/// Where spending stands against the caps.
pub fn status(config: &BudgetConfig) -> BudgetStatus {
    let off = BudgetStatus {
        level: "off",
        spent_day: 0.0,
        spent_month: 0.0,
        daily_usd: config.daily_usd,
        monthly_usd: config.monthly_usd,
        reason: String::new(),
    };
    let Some(log) = usage::current() else { return off };
    if config.daily_usd <= 0.0 && config.monthly_usd <= 0.0 {
        return off;
    }
    judge(config, log.spent(usage::day_start()), log.spent(usage::month_start()))
}

pub fn judge(config: &BudgetConfig, day: f64, month: f64) -> BudgetStatus {
    let mut found = BudgetStatus {
        level: "ok",
        spent_day: day,
        spent_month: month,
        daily_usd: config.daily_usd,
        monthly_usd: config.monthly_usd,
        reason: String::new(),
    };
    for (spent, cap, name) in [(day, config.daily_usd, "daily"), (month, config.monthly_usd, "monthly")] {
        if cap <= 0.0 {
            continue;
        }
        if spent >= cap {
            found.level = "over";
            found.reason = format!("{name} cap ${cap:.2} reached (${spent:.2})");
            return found;
        }
        if spent >= cap * config.warn_at && found.level == "ok" {
            found.level = "warn";
            found.reason = format!("{}% of the {name} cap (${spent:.2}/${cap:.2})", (spent / cap * 100.0) as i64);
        }
    }
    found
}

/// Remembers today's warning and today's "yes, keep spending".
#[derive(Default)]
pub struct BudgetGate {
    warned: Mutex<HashMap<&'static str, String>>,
    allowed_day: Mutex<String>,
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

impl BudgetGate {
    pub fn should_warn(&self, state: &BudgetStatus) -> bool {
        if !matches!(state.level, "warn" | "over") {
            return false;
        }
        let mut warned = self.warned.lock().unwrap();
        let today = today();
        if warned.get(state.level) == Some(&today) {
            return false;
        }
        warned.insert(state.level, today);
        true
    }

    pub fn allowed_today(&self) -> bool {
        *self.allowed_day.lock().unwrap() == today()
    }

    pub fn allow_today(&self) {
        *self.allowed_day.lock().unwrap() = today();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_one_warning_a_day() {
        let config = BudgetConfig { daily_usd: 2.0, monthly_usd: 20.0, ..BudgetConfig::default() };
        assert_eq!(judge(&config, 0.5, 5.0).level, "ok");
        let warn = judge(&config, 1.7, 5.0);
        assert_eq!((warn.level, warn.reason.as_str()), ("warn", "85% of the daily cap ($1.70/$2.00)"));
        let over = judge(&config, 0.1, 20.5);
        assert_eq!((over.level, over.reason.as_str()), ("over", "monthly cap $20.00 reached ($20.50)"));
        let gate = BudgetGate::default();
        assert!(gate.should_warn(&warn) && !gate.should_warn(&warn) && gate.should_warn(&over));
        assert!(!gate.allowed_today());
        gate.allow_today();
        assert!(gate.allowed_today());
    }
}
