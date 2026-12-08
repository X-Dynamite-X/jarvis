//! Arabic-aware text matching for memory recall: normalisation, light stemming, bilingual
//! synonyms and character trigrams (the same rules as Jarvis's Python memory).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

pub const STOPWORDS: &[&str] = &["about", "and", "are", "can", "could", "did", "does", "for", "from", "has", "have", "how", "into", "please", "should", "that", "the", "these", "this", "those", "was", "were", "what", "when", "where", "which", "who", "why", "with", "would", "you", "your", "أنا", "أنت", "أين", "إلى", "التي", "الذي", "الى", "انا", "انت", "اين", "ذلك", "على", "عن", "في", "كيف", "لك", "لماذا", "لي", "ما", "ماذا", "متى", "مع", "من", "هذا", "هذه", "هل", "هو", "هي", "و", "يا"];
pub const SUFFIXES: &[&str] = &["ها", "هم", "هن", "كم", "كن", "نا", "ات", "ين", "ون", "ية", "يه", "es", "s", "ي", "ك", "ه"];
pub const PREFIXES: &[&str] = &["وال", "بال", "كال", "فال", "ال", "و", "ب", "ل", "the", "my", "your"];
pub const SYNONYM_GROUPS: &[&[&str]] = &[&["عمل", "وظيفة", "وظيفه", "شغل", "مهنة", "مهنه", "أعمل", "اعمل", "يعمل", "مهندس", "مطور", "مبرمج", "job", "work", "profession", "role", "engineer", "developer"], &["سكن", "أسكن", "اسكن", "أعيش", "اعيش", "يسكن", "مقيم", "مدينة", "مدينه", "بلد", "موقع", "عنوان", "live", "living", "city", "country", "location", "based", "home"], &["اسم", "لقب", "ينادونني", "أسمى", "اسمى", "name", "called", "nickname"], &["مشروع", "تطبيق", "نظام", "برنامج", "منصة", "منصه", "project", "app", "application", "system"], &["محرر", "بيئة", "أداة", "اداه", "editor", "ide", "neovim", "vim", "vscode"], &["لغة", "لغه", "لغات", "برمجة", "برمجه", "كود", "تطوير", "language", "programming", "coding", "python", "rust", "typescript"], &["مفضل", "أفضل", "افضل", "أحب", "احب", "يحب", "تفضيل", "favorite", "prefer", "preference", "like", "love"], &["دراسة", "دراسه", "جامعة", "جامعه", "كلية", "كليه", "تخصص", "طالب", "study", "university", "college", "major", "degree"]];

/// Fold case, drop diacritics/tatweel, unify alef, ta marbuta and alef maqsura.
pub fn normalize_ar(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| !matches!(*c as u32, 0x064B..=0x065F | 0x0670 | 0x0640))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            other => other,
        })
        .collect()
}

/// Words (`\w+`), lower-cased.
pub fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn tokens(text: &str) -> Vec<String> {
    words(text)
        .into_iter()
        .filter(|w| {
            w.chars().count() > 1 && !STOPWORDS.contains(&w.as_str())
                && !STOPWORDS.contains(&normalize_ar(w).as_str())
        })
        .collect()
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn cut_suffixes(item: &str, stems: &mut HashSet<String>) {
    for suffix in SUFFIXES {
        if item.ends_with(suffix) && char_len(item) - char_len(suffix) >= 3 {
            let cut = &item[..item.len() - suffix.len()];
            stems.insert(cut.to_string());
            if cut.ends_with('ت') && char_len(cut) >= 3 {
                let base = &cut[..cut.len() - 'ت'.len_utf8()];
                stems.insert(format!("{base}ه"));
                stems.insert(format!("{base}ة"));
            }
        }
    }
}

pub fn stem_variants(token: &str) -> HashSet<String> {
    let base: HashSet<String> = [token.to_string(), normalize_ar(token)].into_iter().collect();
    let mut stems = base.clone();
    for item in &base {
        cut_suffixes(item, &mut stems);
        for prefix in PREFIXES {
            if item.starts_with(prefix) && char_len(item) - char_len(prefix) >= 3 {
                let stripped = &item[prefix.len()..];
                stems.insert(stripped.to_string());
                cut_suffixes(stripped, &mut stems);
            }
        }
    }
    stems.retain(|s| char_len(s) >= 2);
    stems
}

static SYNONYMS: LazyLock<HashMap<String, HashSet<String>>> = LazyLock::new(|| {
    let mut lookup: HashMap<String, HashSet<String>> = HashMap::new();
    for group in SYNONYM_GROUPS {
        let all: HashSet<String> =
            group.iter().flat_map(|t| [t.to_lowercase(), normalize_ar(t)]).collect();
        for term in &all {
            lookup.entry(term.clone()).or_default().extend(all.iter().cloned());
        }
    }
    lookup
});

/// Stems plus synonyms in both languages.
pub fn variants(token: &str) -> HashSet<String> {
    let stems = stem_variants(token);
    let mut out = stems.clone();
    for stem in &stems {
        if let Some(group) = SYNONYMS.get(stem) {
            out.extend(group.iter().cloned());
        }
    }
    out
}

fn char_ngrams(tokens: &[String], n: usize) -> HashMap<String, f64> {
    let mut counts: HashMap<String, f64> = HashMap::new();
    for tok in tokens {
        let norm: Vec<char> = format!(" {} ", normalize_ar(tok)).chars().collect();
        if norm.len() < n {
            *counts.entry(norm.iter().collect()).or_default() += 1.0;
            continue;
        }
        for window in norm.windows(n) {
            *counts.entry(window.iter().collect()).or_default() += 1.0;
        }
    }
    counts
}

/// 0…1: stems, synonyms and trigrams, no model needed.
pub fn semantic_similarity(query: &str, candidate: &str) -> f64 {
    let (q, c) = (tokens(query), tokens(candidate));
    if q.is_empty() || c.is_empty() {
        return 0.0;
    }
    let c_norm = normalize_ar(candidate);
    let c_raw = candidate.to_lowercase();
    let c_stems: HashSet<String> = c.iter().flat_map(|t| stem_variants(t)).collect();
    let unique: HashSet<&String> = q.iter().collect();
    let mut matched = 0.0;
    for tok in &unique {
        let hit = |s: &String| c_raw.contains(s.as_str()) || c_norm.contains(s.as_str()) || c_stems.contains(s);
        if stem_variants(tok).iter().any(hit) {
            matched += 1.0;
        } else if variants(tok).iter().any(hit) {
            matched += 0.75;
        }
    }
    let lexical = matched / unique.len() as f64;
    let (qa, ca) = (char_ngrams(&q, 3), char_ngrams(&c, 3));
    let dot: f64 = qa.iter().filter_map(|(g, v)| ca.get(g).map(|w| v * w)).sum();
    let norm = |m: &HashMap<String, f64>| m.values().map(|v| v * v).sum::<f64>().sqrt();
    let (nq, nc) = (norm(&qa), norm(&ca));
    let ngram = if nq > 0.0 && nc > 0.0 { dot / (nq * nc) } else { 0.0 };
    if lexical == 0.0 && ngram < 0.35 {
        return 0.0;
    }
    (0.7 * lexical + 0.3 * ngram).min(1.0)
}

/// What the full-text index stores: the normalized text plus prefix-stripped words.
pub fn fts_index_text(text: &str) -> String {
    let body = normalize_ar(text);
    let found: HashSet<String> = words(&body).into_iter().collect();
    let mut extra: Vec<String> = found
        .iter()
        .filter(|w| char_len(w) > 3)
        .flat_map(|w| stem_variants(w))
        .map(|s| normalize_ar(&s))
        .filter(|s| !found.contains(s))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    extra.sort();
    if extra.is_empty() {
        body
    } else {
        format!("{body} {}", extra.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_matching() {
        assert_eq!(normalize_ar("أَحْمَد مدرسة"), "احمد مدرسه");
        assert!(stem_variants("والسيارة").contains("سيار"));
        assert!(variants("عمل").contains("job"));
        assert!(semantic_similarity("ما هي وظيفتي", "أعمل مهندس برمجيات") > 0.0);
        assert_eq!(semantic_similarity("الطقس", "سيارتي زرقاء"), 0.0);
        assert!(fts_index_text("وحليب").contains("حليب"));
    }
}
