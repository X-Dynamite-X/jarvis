//! Text as an Arabic voice should read it (ports of `arabic_speech.py` and
//! `latin_words.py`): digits, times, dates, prices and units become dialect words
//! («3:30» → «تلاتة ونص»), and Latin words are written in Arabic letters
//! ("Google Chrome" → «جوجل كروم») so the voice does not guess at them.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use fancy_regex::{Captures, Regex};
use serde::Deserialize;
use serde_json::Value;

static STYLE: LazyLock<BTreeMap<String, BTreeMap<String, Value>>> = LazyLock::new(|| {
    let raw: Value = serde_json::from_str(include_str!("../../data/arabic_speech.json")).expect("arabic_speech.json");
    serde_json::from_value(raw["style"].clone()).expect("style")
});

struct Style {
    s: &'static BTreeMap<String, Value>,
}

impl Style {
    fn of(family: &str) -> Self {
        Self { s: STYLE.get(family).unwrap_or(&STYLE["msa"]) }
    }
    fn list(&self, key: &str, i: usize) -> String {
        self.s[key][i].as_str().unwrap_or("").to_string()
    }
    fn word(&self, key: &str) -> String {
        self.s[key].as_str().unwrap_or("").to_string()
    }
}

fn below_thousand(n: u64, s: &Style) -> String {
    let mut parts = vec![];
    let (hundreds, rest) = (n / 100, n % 100);
    if hundreds > 0 {
        parts.push(s.list("hundreds", hundreds as usize));
    }
    if rest > 0 {
        if rest < 10 {
            parts.push(s.list("units", rest as usize));
        } else if rest < 20 {
            parts.push(s.list("teens", (rest - 10) as usize));
        } else {
            let (tens, unit) = (rest / 10, rest % 10);
            parts.push(if unit > 0 {
                format!("{} {}{}", s.list("units", unit as usize), s.word("and"), s.list("tens", tens as usize))
            } else {
                s.list("tens", tens as usize)
            });
        }
    }
    parts.join(&format!(" {}", s.word("and")))
}

fn scaled(count: u64, key: &str, s: &Style) -> String {
    match count {
        1 => s.list(key, 0),
        2 => s.list(key, 1),
        3..=10 => format!("{} {}", s.list("counted", count as usize), s.list(key, 2)),
        _ => format!("{} {}", below_thousand(count, s), s.list(key, 0)),
    }
}

/// 0 … 999,999,999 as spoken words in the dialect family.
pub fn number_to_words(n: i64, family: &str) -> String {
    let s = Style::of(family);
    if n < 0 {
        return format!("ناقص {}", number_to_words(-n, family));
    }
    let n = n as u64;
    if n == 0 {
        return s.list("units", 0);
    }
    if n >= 1_000_000_000 {
        return n.to_string().chars().map(|d| s.list("units", d.to_digit(10).unwrap_or(0) as usize)).collect::<Vec<_>>().join(" ");
    }
    let (millions, thousands, rest) = (n / 1_000_000, n / 1000 % 1000, n % 1000);
    let mut parts = vec![];
    if millions > 0 {
        parts.push(scaled(millions, "million", &s));
    }
    if thousands > 0 {
        parts.push(scaled(thousands, "thousand", &s));
    }
    if rest > 0 {
        parts.push(below_thousand(rest, &s));
    }
    parts.join(&format!(" {}", s.word("and")))
}

pub fn time_to_words(hour: u32, minute: u32, family: &str) -> String {
    let s = Style::of(family);
    let h = |v: u32| s.list("hours", (if v.is_multiple_of(12) { 12 } else { v % 12 }) as usize);
    match minute {
        0 => h(hour),
        15 => format!("{} {}", h(hour), s.word("quarter")),
        30 => format!("{} {}", h(hour), s.word("half")),
        45 => format!("{} {}", h(hour + 1), s.word("to_quarter")),
        20 => format!("{} {}", h(hour), s.word("third")),
        40 => format!("{} {}", h(hour + 1), s.word("to_third")),
        _ => {
            let unit = if (3..=10).contains(&minute) { s.word("minutes") } else { s.word("minute") };
            format!("{} {}{} {unit}", h(hour), s.word("and"), number_to_words(minute as i64, family))
        }
    }
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("valid regex")
}

const MONTHS: [&str; 12] = ["يناير", "فبراير", "مارس", "أبريل", "مايو", "يونيو", "يوليو", "أغسطس", "سبتمبر", "أكتوبر", "نوفمبر", "ديسمبر"];
const MONTHS_LEVANT: [&str; 12] = ["كانون التاني", "شباط", "آذار", "نيسان", "أيار", "حزيران", "تموز", "آب", "أيلول", "تشرين الأول", "تشرين التاني", "كانون الأول"];
const MSA_FEMININE: [&str; 11] = ["", "", "", "ثلاث", "أربع", "خمس", "ست", "سبع", "ثماني", "تسع", "عشر"];
const UNITS: &[(&str, &str)] = &[
    ("TB", "تيرابايت"), ("GB", "غيغابايت"), ("MB", "ميغابايت"), ("KB", "كيلوبايت"), ("GHz", "غيغاهرتز"),
    ("MHz", "ميغاهرتز"), ("Mbps", "ميغابت في الثانية"), ("km/h", "كيلومتر في الساعة"), ("km", "كيلومتر"),
    ("cm", "سنتيمتر"), ("mm", "مليمتر"), ("kg", "كيلوغرام"), ("ms", "ميلي ثانية"), ("m", "متر"), ("g", "غرام"), ("W", "واط"),
];
const FEMININE: &str = "دقائق|ساعات|ثوان|ثواني|ثوانٍ|سنوات|مرات|رسائل|صفحات|نوافذ|مهام|درجات|كلمات|صور|محاولات|خطوات|ليال|ليالي|دقايق|لغات|مجموعات|عمليات|ملاحظات|تذكيرات|غرف|أغان|شاشات";

static TIME: LazyLock<Regex> = LazyLock::new(|| re(r"(?<![\d:])([01]?\d|2[0-3]):([0-5]\d)(?![\d:])"));
static PERCENT: LazyLock<Regex> = LazyLock::new(|| re(r"(\d+(?:\.\d+)?)\s?%"));
static CUR_BEFORE: LazyLock<Regex> = LazyLock::new(|| re(r"([$€£])\s?(\d+(?:\.\d+)?)"));
static CUR_AFTER: LazyLock<Regex> = LazyLock::new(|| re(r"(\d+(?:\.\d+)?)\s?([$€£])"));
static DEGREES: LazyLock<Regex> = LazyLock::new(|| re(r"(\d+(?:\.\d+)?)\s?°\s?[CcFf]?"));
static LONG_DIGITS: LazyLock<Regex> = LazyLock::new(|| re(r"\d{10,}"));
static NUMBER: LazyLock<Regex> = LazyLock::new(|| re(r"\d+(?:\.\d+)?"));
static THOUSANDS: LazyLock<Regex> = LazyLock::new(|| re(r"(?<=\d),(?=\d{3}\b)"));
static DATE_ISO: LazyLock<Regex> = LazyLock::new(|| re(r"(?<!\d)(\d{4})[-/](\d{1,2})[-/](\d{1,2})(?!\d)"));
static DATE_DMY: LazyLock<Regex> = LazyLock::new(|| re(r"(?<!\d)(\d{1,2})[-/](\d{1,2})[-/](\d{4})(?!\d)"));
static RANGE: LazyLock<Regex> = LazyLock::new(|| re(r"(?<![\d.:/-])(من\s+)?(\d+)\s?[-–]\s?(\d+)(?![\d.:/-])"));
static VERSION: LazyLock<Regex> = LazyLock::new(|| re(r"(?<![\d.])\d+(?:\.\d+){2,}(?![\d.])"));
static UNIT: LazyLock<Regex> = LazyLock::new(|| {
    let alt: Vec<String> = UNITS.iter().map(|(u, _)| fancy_regex::escape(u).to_string()).collect();
    re(&format!(r"(\d+(?:\.\d+)?)\s?({})(?![A-Za-z])", alt.join("|")))
});
static COUNTED: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(?<![\d.:])([3-9]|10)\s+({FEMININE})(?![\x{{0600}}-\x{{06ff}}])")));

fn decimal_words(raw: &str, family: &str) -> String {
    let s = Style::of(family);
    let (whole, frac) = raw.split_once('.').unwrap_or((raw, ""));
    let mut words = number_to_words(whole.parse().unwrap_or(0), family);
    if !frac.is_empty() {
        if frac == "5" {
            // The clock form «والنصف» is wrong after a quantity in standard Arabic.
            let half = if family == "msa" { "ونصف".to_string() } else { s.word("half") };
            return if whole != "0" { format!("{words} {half}") } else { half.trim_start_matches('و').to_string() };
        }
        let frac_words = if frac.chars().count() <= 2 && !frac.starts_with('0') {
            number_to_words(frac.parse().unwrap_or(0), family)
        } else {
            frac.chars().map(|d| s.list("units", d.to_digit(10).unwrap_or(0) as usize)).collect::<Vec<_>>().join(" ")
        };
        words = format!("{words} {} {frac_words}", s.word("point"));
    }
    words
}

fn date_words(day: u32, month: u32, year: i64, family: &str, raw: &str) -> String {
    if !(1..=31).contains(&day) || !(1..=12).contains(&month) {
        return raw.to_string();
    }
    let months = if family == "levantine" { MONTHS_LEVANT } else { MONTHS };
    format!("{} {} {}", number_to_words(day as i64, family), months[month as usize - 1], number_to_words(year, family))
}

fn sub(regex: &Regex, text: &str, f: impl Fn(&Captures) -> String) -> String {
    regex.replace_all(text, |c: &Captures| f(c)).to_string()
}

fn num<T: std::str::FromStr + Default>(c: &Captures, i: usize) -> T {
    c.get(i).and_then(|m| m.as_str().parse().ok()).unwrap_or_default()
}

/// Digits and symbols in Arabic text as dialect words; everything else unchanged.
pub fn normalize_for_speech(text: &str, family: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let s = Style::of(family);
    let text: String = text
        .chars()
        .filter(|c| *c != 'ـ')
        .map(|c| match c {
            '٠'..='٩' => char::from_digit(c as u32 - '٠' as u32, 10).unwrap(),
            '۰'..='۹' => char::from_digit(c as u32 - '۰' as u32, 10).unwrap(),
            '٫' => '.',
            '٬' => ',',
            other => other,
        })
        .collect();
    let text = THOUSANDS.replace_all(&text, "").to_string();
    let text = sub(&DATE_ISO, &text, |m| date_words(num(m, 3), num(m, 2), num(m, 1), family, &m[0]));
    let text = sub(&DATE_DMY, &text, |m| date_words(num(m, 1), num(m, 2), num(m, 3), family, &m[0]));
    let text = sub(&VERSION, &text, |m| {
        m[0].split('.').filter(|p| p.len() < 9).map(|p| number_to_words(p.parse().unwrap_or(0), family)).collect::<Vec<_>>().join(" نقطة ")
    });
    let text = sub(&UNIT, &text, |m| {
        let word = UNITS.iter().find(|(u, _)| *u == &m[2]).map(|(_, w)| *w).unwrap_or("");
        let word = if family == "levantine" { word.to_string() } else { word.replace('غ', "ج") };
        format!("{} {word}", decimal_words(&m[1], family))
    });
    let text = sub(&RANGE, &text, |m| {
        let (low, high): (i64, i64) = (num(m, 2), num(m, 3));
        if low >= high || m[3].len() > 6 || m[2].starts_with('0') {
            return m[0].to_string();
        }
        let (lw, hw) = (number_to_words(low, family), number_to_words(high, family));
        if family == "levantine" || family == "egyptian" { format!("من {lw} ل{hw}") } else { format!("من {lw} إلى {hw}") }
    });
    let text = sub(&COUNTED, &text, |m| {
        let n: usize = num(m, 1);
        let word = if family == "msa" { MSA_FEMININE[n].to_string() } else { s.list("counted", n) };
        format!("{word} {}", &m[2])
    });
    let text = sub(&TIME, &text, |m| time_to_words(num(m, 1), num(m, 2), family));
    let text = sub(&PERCENT, &text, |m| format!("{} {}", decimal_words(&m[1], family), s.word("percent")));
    let currency = |c: &str| match c { "$" => "دولار", "€" => "يورو", _ => "جنيه إسترليني" };
    let text = sub(&CUR_BEFORE, &text, |m| format!("{} {}", decimal_words(&m[2], family), currency(&m[1])));
    let text = sub(&CUR_AFTER, &text, |m| format!("{} {}", decimal_words(&m[1], family), currency(&m[2])));
    let text = sub(&DEGREES, &text, |m| format!("{} درجة", decimal_words(&m[1], family)));
    let text = sub(&LONG_DIGITS, &text, |m| {
        m[0].chars().map(|d| s.list("units", d.to_digit(10).unwrap_or(0) as usize)).collect::<Vec<_>>().join(" ")
    });
    sub(&NUMBER, &text, |m| decimal_words(&m[0], family))
}

// ---------------------------------------------------------------- Latin words

#[derive(Deserialize)]
struct Latin {
    names: BTreeMap<String, String>,
    letters: BTreeMap<String, String>,
    ipa: BTreeMap<String, String>,
    first: BTreeMap<String, String>,
}

static LATIN: LazyLock<Latin> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../data/latin_words.json")).expect("latin_words.json"));
static WORD: LazyLock<Regex> = LazyLock::new(|| re(r"[A-Za-z][A-Za-z'’-]*[A-Za-z]|[A-Za-z]"));
static DOTTED: LazyLock<Regex> = LazyLock::new(|| re(r"\b(?:[A-Za-z]\.){2,}(?:[A-Za-z]\b)?"));
static CAMEL: LazyLock<Regex> = LazyLock::new(|| re(r"(?<=[a-z])(?=[A-Z])"));
static LOOSE_AND: LazyLock<Regex> = LazyLock::new(|| re(r"(?<!\S)و\s+(?=[A-Za-z])"));

/// Letter names: "SSH" → «إس إس إتش».
pub fn spell(word: &str) -> String {
    word.to_lowercase().chars().filter_map(|c| LATIN.letters.get(&c.to_string()).cloned()).collect::<Vec<_>>().join(" ")
}

/// English IPA → Arabic letters (needs `espeak-ng --ipa` installed; "" without it).
fn phonemes(word: &str) -> String {
    std::process::Command::new("espeak-ng")
        .args(["-q", "--ipa", "-v", "en-us", word])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().replace(['ˈ', 'ˌ', 'ː'], ""))
        .unwrap_or_default()
}

pub fn ipa_to_arabic(ipa: &str) -> String {
    let vowels = "iɪᵻuʊæaɐʌəɚɛeɒɔoɑɜ";
    let chars: Vec<char> = ipa.chars().collect();
    let mut out: Vec<String> = vec![];
    let mut i = 0;
    while i < chars.len() {
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let size = if two.chars().count() == 2 && LATIN.ipa.contains_key(&two) { 2 } else { 1 };
        let sound: String = chars[i..i + size].iter().collect();
        let mut letters = LATIN.ipa.get(&sound).cloned().unwrap_or_else(|| if sound.trim().is_empty() { " ".into() } else { String::new() });
        if vowels.contains(chars[i]) && out.last().is_none_or(|l| l.ends_with(' ')) {
            letters = LATIN.first.get(&letters).cloned().unwrap_or_else(|| {
                if letters.starts_with('ا') { letters.clone() } else { format!("إ{letters}") }
            });
            letters = match sound.as_str() {
                "æ" => "أ".into(),
                "aɪ" => "آي".into(),
                "aʊ" => "آو".into(),
                "ɜː" => "إير".into(),
                _ => letters,
            };
        }
        out.push(letters);
        i += size;
    }
    out.concat().trim().to_string()
}

/// One Latin word as an Arabic voice should read it; unchanged if unknown.
pub fn latin_to_arabic(word: &str) -> String {
    let key = word.to_lowercase().replace('’', "'");
    if let Some(name) = LATIN.names.get(&key) {
        return name.clone();
    }
    if let Some(base) = key.strip_suffix("'s") {
        if let Some(name) = LATIN.names.get(base) {
            return format!("{name}ز");
        }
    }
    let letters = key.replace(['-', '\''], "");
    let upper = word.chars().all(|c| !c.is_ascii_lowercase());
    if letters.chars().count() == 1 || (upper && letters.chars().count() <= 5 && !word.contains('-')) {
        return spell(&letters);
    }
    if !letters.chars().any(|c| "aeiouy".contains(c)) {
        return if letters.chars().count() <= 6 { spell(&letters) } else { word.to_string() };
    }
    let parts: Vec<String> = word
        .split('-')
        .flat_map(|chunk| CAMEL.split(chunk).filter_map(|p| p.ok()).map(str::to_string).collect::<Vec<_>>())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() > 1 {
        return parts.iter().map(|p| latin_to_arabic(p)).collect::<Vec<_>>().join(" ");
    }
    let arabic = ipa_to_arabic(&phonemes(&key));
    if arabic.is_empty() { word.to_string() } else { arabic }
}

/// The Latin words of an Arabic sentence, in Arabic letters.
pub fn arabize_latin(text: &str, family: &str) -> String {
    if !text.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c)) {
        return text.to_string();
    }
    let text = sub(&DOTTED, text, |m| format!("{} ", latin_to_arabic(&m[0].replace('.', ""))));
    let text = LOOSE_AND.replace_all(&text, "و").to_string();
    let text = sub(&WORD, &text, |m| {
        let word = latin_to_arabic(&m[0]);
        // Outside the Levant a foreign g reads better as ج («جوجل»).
        if word == m[0] || family == "levantine" { word } else { word.replace('غ', "ج") }
    });
    let mut out = String::new();
    for c in text.chars() {
        if !(c == ' ' && out.ends_with(' ')) {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Outputs of Jarvis's Python `normalize_for_speech` / `arabize_latin`.
    #[test]
    fn same_as_python() {
        for (text, family, want) in [
            ("الساعة 3:30", "levantine", "الساعة تلاتة ونص"),
            ("عندي 5 رسائل و 2.5 GB", "msa", "عندي خمس رسائل و اثنان ونصف جيجابايت"),
            ("السعر $20 أو 15%", "egyptian", "السعر عشرين دولار أو خمستاشر في المية"),
            ("في 2026-12-05 من 3-7", "levantine", "في خمسة كانون الأول ألفين وستة وعشرين من تلاتة لسبعة"),
            ("100000", "gulf", "مية ألف"),
            ("الحرارة 23°C", "msa", "الحرارة ثلاثة وعشرون درجة"),
        ] {
            assert_eq!(normalize_for_speech(text, family), want, "{text}");
        }
        assert_eq!(arabize_latin("افتح Google Chrome و VS Code", "msa"), "افتح جوجل كروم وفي إس كود");
        assert_eq!(arabize_latin("plain English", "msa"), "plain English");
    }
}
