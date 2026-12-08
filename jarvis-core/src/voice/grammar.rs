//! Gender agreement for spoken Arabic (a port of Jarvis's `grammar.py`).
//!
//! Arabic marks gender on the person spoken *to* (إنتَ/إنتِ، بدَّك/بدِّك) and on words about
//! the speaker (أنا جاهز/جاهزة). Three layers keep it right: rules in the prompt
//! (`grammar_block`), a word-list checker (`check`), and `auto_fix`, which rewrites only
//! the mistakes it is certain about before the reply is spoken. Present-tense ت-verbs are
//! the same for "you (m.)" and "she", so they are fixed only when the addressee is clear.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use serde::Deserialize;

use super::identity::{get_dialect, Dialect};

#[derive(Deserialize)]
struct Tables {
    participles: Vec<(String, String)>,
    user_verbs: BTreeMap<String, Vec<(String, String)>>,
    imperatives: BTreeMap<String, Vec<(String, String)>>,
    k_words: Vec<String>,
    k_feminine_ya: BTreeMap<String, BTreeMap<String, String>>,
    endearments: Vec<(String, String)>,
    vocative_only: Vec<String>,
    male_only_nicknames: BTreeMap<String, String>,
    prohibitive_stems: Vec<String>,
    pronouns: BTreeMap<String, (String, String)>,
    second_person_cues: Vec<String>,
    question_words: Vec<String>,
    self_cues: Vec<String>,
    skippable: Vec<String>,
    clause_openers: Vec<String>,
}

static T: LazyLock<Tables> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../data/grammar.json")).expect("grammar.json"));

const FATHA: char = '\u{064E}';
const KASRA: char = '\u{0650}';
const SHADDA: char = '\u{0651}';

fn is_diacritic(c: char) -> bool {
    matches!(c as u32, 0x064B..=0x0652 | 0x0670 | 0x0640)
}

fn is_arabic_letter(c: char) -> bool {
    // ء-ي, the short vowels, superscript alef and tatweel, ٱ-ۓ (incl. ڤ and گ)
    matches!(c as u32, 0x0621..=0x064A | 0x064B..=0x0652 | 0x0670 | 0x0671..=0x06D3)
}

/// Without short vowels/tatweel, alef forms unified.
pub fn bare(word: &str) -> String {
    word.chars()
        .filter(|c| !is_diacritic(*c))
        .map(|c| if matches!(c, 'أ' | 'إ' | 'آ' | 'ٱ') { 'ا' } else { c })
        .collect()
}

#[derive(Debug, Clone)]
pub struct GrammarForms {
    pub dialect: &'static Dialect,
    pub ai_gender: String,
    pub user_gender: String,
}

impl GrammarForms {
    pub fn new(dialect: &'static Dialect, ai_gender: &str, user_gender: &str) -> Self {
        Self {
            dialect,
            ai_gender: ai_gender.into(),
            user_gender: if user_gender.is_empty() { "unset".into() } else { user_gender.into() },
        }
    }
    pub fn for_dialect(id: &str, ai_gender: &str, user_gender: &str) -> Self {
        Self::new(get_dialect(id, "ar"), ai_gender, user_gender)
    }
    fn family(&self) -> &str {
        &self.dialect.family
    }
    fn female_user(&self) -> bool {
        self.user_gender == "female"
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Mismatch {
    #[serde(skip)]
    pub start: usize,
    #[serde(skip)]
    pub end: usize,
    pub found: String,
    pub expected: String,
    pub kind: &'static str,
    pub certain: bool,
}

struct Token {
    text: String,
    bare: String,
    start: usize, // char offsets
    end: usize,
    sentence: usize,
    clause_first: bool,
    question: bool,
}

fn tokenize(chars: &[char]) -> Vec<Token> {
    let sentence_end = |c: char| ".!?؟…\n".contains(c);
    let clause_break = |c: char| ".!?؟…\n،,:;؛".contains(c);
    let ends: Vec<usize> = chars.iter().enumerate().filter(|(_, c)| sentence_end(**c)).map(|(i, _)| i).collect();
    let mut tokens = vec![];
    let (mut i, mut sentence, mut clause_start) = (0usize, 0usize, 0usize);
    while i < chars.len() {
        if !is_arabic_letter(chars[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && is_arabic_letter(chars[i]) {
            i += 1;
        }
        while sentence < ends.len() && ends[sentence] < start {
            sentence += 1;
        }
        for (k, c) in chars.iter().enumerate().take(start).skip(clause_start) {
            if clause_break(*c) {
                clause_start = k + 1;
            }
        }
        let clause_first = !chars[clause_start..start].iter().any(|c| is_arabic_letter(*c));
        let send = ends.get(sentence).copied().unwrap_or(chars.len());
        let question = chars.get(send).is_some_and(|c| *c == '؟' || *c == '?');
        let text: String = chars[start..i].iter().collect();
        tokens.push(Token { bare: bare(&text), text, start, end: i, sentence, clause_first, question });
    }
    tokens
}

fn set(words: &[String]) -> HashSet<String> {
    words.iter().map(|w| bare(w)).collect()
}

static SECOND: LazyLock<HashSet<String>> = LazyLock::new(|| set(&T.second_person_cues));
static QUESTIONS: LazyLock<HashSet<String>> = LazyLock::new(|| set(&T.question_words));
static SELF_CUES: LazyLock<HashSet<String>> = LazyLock::new(|| set(&T.self_cues));
static SKIP: LazyLock<HashSet<String>> = LazyLock::new(|| set(&T.skippable));
static OPENERS: LazyLock<HashSet<String>> = LazyLock::new(|| set(&T.clause_openers));
static K_WORDS: LazyLock<HashSet<String>> = LazyLock::new(|| set(&T.k_words));
static VOCATIVE: LazyLock<HashSet<String>> = LazyLock::new(|| set(&T.vocative_only));

fn strip_conj(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    if chars.len() > 3 && (chars[0] == 'و' || chars[0] == 'ف') {
        chars[1..].iter().collect()
    } else {
        word.to_string()
    }
}

fn look_back(tokens: &[Token], index: usize, cues: &HashSet<String>, window: usize) -> bool {
    let mut seen = 0;
    let mut i = index;
    while i > 0 && seen < window {
        i -= 1;
        let token = &tokens[i];
        if token.sentence != tokens[index].sentence {
            return false;
        }
        let word = strip_conj(&token.bare);
        if cues.contains(&word) {
            return true;
        }
        if !SKIP.contains(&word) {
            seen += 1;
        }
    }
    false
}

fn clause_start(tokens: &[Token], index: usize) -> bool {
    let token = &tokens[index];
    if token.clause_first {
        return true;
    }
    index > 0 && tokens[index - 1].sentence == token.sentence && OPENERS.contains(&tokens[index - 1].bare)
}

fn second_person(tokens: &[Token], index: usize) -> bool {
    look_back(tokens, index, &SECOND, 3)
        || look_back(tokens, index, &QUESTIONS, 2)
        || (tokens[index].question && clause_start(tokens, index))
}

fn with_conj(original: &str, replacement: &str) -> String {
    let stripped: Vec<char> = bare(original).chars().collect();
    if stripped.len() > 3 && (stripped[0] == 'و' || stripped[0] == 'ف') && !bare(replacement).starts_with(stripped[0]) {
        format!("{}{replacement}", stripped[0])
    } else {
        replacement.to_string()
    }
}

fn k_vowel_index(word: &[char], family: &str) -> Option<usize> {
    let letters: Vec<usize> = word.iter().enumerate().filter(|(_, c)| !is_diacritic(**c)).map(|(i, _)| i).collect();
    let last = *letters.last()?;
    if word[last] != 'ك' {
        return None;
    }
    if family == "msa" {
        return Some(last);
    }
    if letters.len() < 2 || "اويى".contains(word[letters[letters.len() - 2]]) {
        return None;
    }
    Some(letters[letters.len() - 2])
}

fn k_is_feminine(word: &str, family: &str) -> Option<bool> {
    let chars: Vec<char> = word.chars().collect();
    let index = k_vowel_index(&chars, family)?;
    let marks: String = chars[index + 1..].iter().take_while(|c| is_diacritic(**c)).collect();
    if marks.contains(KASRA) {
        Some(true)
    } else if marks.contains(FATHA) {
        Some(false)
    } else {
        None
    }
}

fn set_k_vowel(word: &str, vowel: char, family: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let Some(index) = k_vowel_index(&chars, family) else { return word.to_string() };
    let mut end = index + 1;
    let mut keep_shadda = false;
    while end < chars.len() && is_diacritic(chars[end]) {
        keep_shadda |= chars[end] == SHADDA;
        end += 1;
    }
    let mut out: String = chars[..=index].iter().collect();
    if keep_shadda {
        out.push(SHADDA);
    }
    out.push(vowel);
    out.extend(&chars[end..]);
    out
}

fn prohibitive_fem(stem: &str, family: &str) -> String {
    let base = stem.strip_suffix('ى').unwrap_or(stem);
    format!("{base}{}", if family == "gulf" { "ين" } else { "ي" })
}

type Pairs = HashMap<String, (String, String)>;

fn maps(pairs: &[(String, String)]) -> (Pairs, Pairs) {
    let masc = pairs.iter().map(|(m, f)| (bare(m), (m.clone(), f.clone()))).collect();
    let fem = pairs.iter().map(|(m, f)| (bare(f), (m.clone(), f.clone()))).collect();
    (masc, fem)
}

/// Gender-agreement mistakes in `text` for this speaker and listener.
pub fn check(text: &str, g: &GrammarForms) -> Vec<Mismatch> {
    let family = g.family().to_string();
    if family == "english" || text.is_empty() {
        return vec![];
    }
    let chars: Vec<char> = text.chars().collect();
    let tokens = tokenize(&chars);
    let female_user = g.female_user();
    let female_ai = g.ai_gender == "female";
    let empty = vec![];
    let (verbs, verbs_f) = maps(T.user_verbs.get(&family).unwrap_or(&empty));
    let (imps, imps_f) = maps(T.imperatives.get(&family).unwrap_or(&empty));
    let (parts, parts_f) = maps(&T.participles);
    let (ends, ends_f) = maps(&T.endearments);
    let (masc_pron, fem_pron) = T.pronouns.get(&family).cloned().unwrap_or_default();
    let k_ya = T.k_feminine_ya.get(&family).cloned().unwrap_or_default();
    let k_ya_rev: HashMap<String, String> = k_ya.iter().map(|(k, v)| (v.clone(), k.clone())).collect();
    let stems: HashMap<String, String> = T.prohibitive_stems.iter().map(|s| (bare(s), s.clone())).collect();
    let stems_f: HashMap<String, String> =
        T.prohibitive_stems.iter().map(|s| (bare(&prohibitive_fem(s, &family)), s.clone())).collect();
    let sorry: HashSet<String> = ["آسف", "آسفة", "متأسف", "متأسفة"].iter().map(|w| bare(w)).collect();
    let mut issues = vec![];
    let mut add = |t: &Token, expected: String, kind: &'static str, certain: bool| {
        if !expected.is_empty() && expected != t.text {
            issues.push(Mismatch { start: t.start, end: t.end, found: t.text.clone(), expected, kind, certain });
        }
    };

    for (i, token) in tokens.iter().enumerate() {
        let core = strip_conj(&token.bare);
        let prev = if i > 0 && tokens[i - 1].sentence == token.sentence { tokens[i - 1].bare.as_str() } else { "" };

        // 1. The pronoun itself.
        if core == "انت" || core == "انتي" {
            let trimmed = token.text.trim_end_matches(SHADDA);
            let is_fem = core == "انتي" || trimmed.ends_with(&format!("ت{KASRA}"));
            if female_user && !is_fem {
                add(token, with_conj(&token.text, &fem_pron), "user_pronoun", true);
            } else if !female_user && is_fem {
                add(token, with_conj(&token.text, &masc_pron), "user_pronoun", true);
            }
            continue;
        }
        // 2. Endearments and nicknames.
        if ends.contains_key(&core) || ends_f.contains_key(&core) {
            let vocative = VOCATIVE.contains(&core) || ends_f.get(&core).is_some_and(|(m, _)| VOCATIVE.contains(&bare(m)));
            if vocative && prev != "يا" {
                continue;
            }
            if female_user && ends.contains_key(&core) {
                add(token, with_conj(&token.text, &ends[&core].1), "endearment", true);
            } else if !female_user && ends_f.contains_key(&core) {
                add(token, with_conj(&token.text, &ends_f[&core].0), "endearment", true);
            }
            continue;
        }
        if female_user && prev == "يا" {
            if let Some(nick) = T.male_only_nicknames.get(&core) {
                add(token, nick.clone(), "endearment", true);
                continue;
            }
        }
        // 3. Attached "you" (ـك).
        if k_ya.contains_key(&core) || k_ya_rev.contains_key(&core) {
            if female_user && k_ya.contains_key(&core) {
                add(token, with_conj(&token.text, &k_ya[&core]), "user_suffix", true);
            } else if !female_user && k_ya_rev.contains_key(&core) {
                add(token, with_conj(&token.text, &k_ya_rev[&core]), "user_suffix", true);
            }
            continue;
        }
        if K_WORDS.contains(&core) {
            let feminine = k_is_feminine(&token.text, &family);
            if female_user && feminine != Some(true) {
                add(token, set_k_vowel(&token.text, KASRA, &family), "user_suffix", true);
            } else if !female_user && feminine == Some(true) {
                add(token, set_k_vowel(&token.text, FATHA, &family), "user_suffix", true);
            }
            continue;
        }
        // 4a. Negative commands: «لا تقلق» → «لا تقلقي».
        if prev == "لا" {
            if female_user {
                if let Some(stem) = stems.get(&core) {
                    add(token, with_conj(&token.text, &prohibitive_fem(stem, &family)), "user_imperative", true);
                    continue;
                }
            } else if let Some(stem) = stems_f.get(&core) {
                add(token, with_conj(&token.text, stem), "user_imperative", true);
                continue;
            }
        }
        // 4. Imperatives at the start of a clause.
        if clause_start(&tokens, i) {
            if female_user {
                if let Some((_, f)) = imps.get(&core) {
                    add(token, with_conj(&token.text, f), "user_imperative", true);
                    continue;
                }
            } else if let Some((m, _)) = imps_f.get(&core) {
                add(token, with_conj(&token.text, m), "user_imperative", true);
                continue;
            }
        }
        // 5. Words about the assistant itself ("أنا جاهزة").
        let self_context = look_back(&tokens, i, &SELF_CUES, 3) || (token.clause_first && sorry.contains(&core));
        if self_context && (parts.contains_key(&core) || parts_f.contains_key(&core)) {
            if female_ai && parts.contains_key(&core) {
                add(token, with_conj(&token.text, &parts[&core].1), "self", true);
            } else if !female_ai && parts_f.contains_key(&core) {
                add(token, with_conj(&token.text, &parts_f[&core].0), "self", true);
            }
            continue;
        }
        // 6. Verbs and participles addressed to the user.
        let user_context = second_person(&tokens, i);
        for (is_verbs, table, table_f) in [(true, &verbs, &verbs_f), (false, &parts, &parts_f)] {
            if female_user && table.contains_key(&core) {
                add(token, with_conj(&token.text, &table[&core].1), "user_word", user_context);
                break;
            }
            if !female_user && table_f.contains_key(&core) && is_verbs {
                add(token, with_conj(&token.text, &table_f[&core].0), "user_word", user_context);
                break;
            }
            if !female_user && table_f.contains_key(&core) && user_context {
                add(token, with_conj(&token.text, &table_f[&core].0), "user_word", true);
                break;
            }
        }
    }
    issues
}

/// Apply the certain fixes; return the new text and every mismatch found.
pub fn auto_fix(text: &str, g: &GrammarForms) -> (String, Vec<Mismatch>) {
    let issues = check(text, g);
    let mut chars: Vec<char> = text.chars().collect();
    let mut certain: Vec<&Mismatch> = issues.iter().filter(|m| m.certain).collect();
    certain.sort_by_key(|m| std::cmp::Reverse(m.start));
    for m in certain {
        chars.splice(m.start..m.end, m.expected.chars());
    }
    (chars.into_iter().collect(), issues)
}

/// Explicit agreement rules for the system prompt.
pub fn grammar_block(g: &GrammarForms, user_name: &str, name_ar: &str, name_en: &str, assistant: &str) -> String {
    let family = g.family();
    let mut lines = vec!["GENDER AND NAMES (follow exactly):".to_string()];
    if !assistant.is_empty() {
        lines.push(format!("- Your name is {assistant}."));
    }
    let first = |a: &str, b: &str, c: &str| [a, b, c].into_iter().find(|s| !s.is_empty()).unwrap_or("").to_string();
    let (eff_ar, eff_en) = (first(name_ar, name_en, user_name), first(name_en, name_ar, user_name));
    if !eff_ar.is_empty() && !eff_en.is_empty() && eff_ar != eff_en {
        lines.push(format!("- In Arabic replies, call the user '{eff_ar}'; in English replies, call the user '{eff_en}'. Use the name naturally now and then, not in every reply."));
    } else if !eff_ar.is_empty() || !eff_en.is_empty() {
        let chosen = if eff_ar.is_empty() { &eff_en } else { &eff_ar };
        lines.push(format!("- The user wants to be called '{chosen}' in both Arabic and English replies (write it in the script of the reply language so speech synthesis pronounces it naturally). Use the name naturally now and then, not in every reply."));
    }
    if family == "english" {
        lines.push("- English has no gendered 'you'; just use the user's name when natural.".into());
        return lines.join("\n");
    }
    let (masc, fem) = T.pronouns.get(family).cloned().unwrap_or_default();
    let empty = vec![];
    let verbs: Vec<&(String, String)> = T.user_verbs.get(family).unwrap_or(&empty).iter().take(3).collect();
    let imps: Vec<&(String, String)> = T.imperatives.get(family).unwrap_or(&empty).iter().take(2).collect();
    let both: Vec<&(String, String)> = verbs.into_iter().chain(imps).collect();
    if g.ai_gender == "female" {
        lines.push("- You are a woman. Every word about yourself is feminine: «أنا جاهزة»، «أنا متأكدة»، «آسفة» — never «أنا جاهز» or «متأكد».".into());
    } else {
        lines.push("- You are a man. Every word about yourself is masculine: «أنا جاهز»، «أنا متأكد»، «آسف» — never «أنا جاهزة» or «متأكدة».".into());
    }
    if g.female_user() {
        let right = both.iter().map(|(_, f)| format!("«{f}»")).collect::<Vec<_>>().join("، ");
        let wrong = both.iter().map(|(m, _)| format!("«{m}»")).collect::<Vec<_>>().join("، ");
        lines.push(format!("- The user is a woman. Address her in the feminine every time: «{fem}»، «جاهزة؟»، {right}. Never the masculine ({wrong}، «{masc}»)."));
        lines.push("- Put a kasra on the attached 'you' so it is pronounced feminine: «عندِك»، «إلِك»، «بدِّك».".into());
        lines.push("- Endearments for her are feminine: «حبيبتي» (not «حبيبي»).".into());
    } else {
        let right = both.iter().map(|(m, _)| format!("«{m}»")).collect::<Vec<_>>().join("، ");
        let who = if g.user_gender == "male" { "a man" } else { "of unknown gender (use masculine)" };
        lines.push(format!("- The user is {who}. Address him in the masculine: «{masc}»، «جاهز؟»، {right}."));
        lines.push("- Put a fatha on the attached 'you' when it helps: «عندَك»، «إلَك».".into());
    }
    lines.push("- Never guess the user's gender from their name; follow this section.".into());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Outputs of Jarvis's Python `auto_fix` for the same inputs.
    #[test]
    fn same_as_python() {
        let to_her = GrammarForms::for_dialect("lebanese", "male", "female");
        let female_ai = GrammarForms::for_dialect("syrian", "female", "male");
        let msa = GrammarForms::for_dialect("msa", "male", "female");
        for (text, g, want) in [
            ("إنت جاهز؟", &to_her, "إنتِ جاهزة؟"),
            ("لا تقلق، حبيبي", &to_her, "لا تقلقي، حبيبتي"),
            ("يا حبيبي", &to_her, "يا حبيبتي"),
            ("أنا جاهز", &female_ai, "أنا جاهزة"),
            ("عندك موعد", &msa, "عندكِ موعد"),
            ("بتحب القهوة؟", &to_her, "بتحبي القهوة؟"),
            ("شو بدك تعمل؟", &to_her, "شو بدِك تعملي؟"),
        ] {
            assert_eq!(auto_fix(text, g).0, want, "{text}");
        }
        assert!(check("hello", &GrammarForms::for_dialect("en-US", "male", "female")).is_empty());
    }
}
