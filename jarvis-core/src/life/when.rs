//! Find the time in a spoken sentence, in Arabic (dialects too) or English.
//!
//! `parse_when("ذكرني بكرا الساعة خمسة ونص المسا أتصل بأمي", now)` gives the moment and
//! the sentence without its time words. Rules come first because general date libraries
//! do not know dialect words; a written date (`2026-12-24`, `24/12`) is the last resort.

use std::collections::HashMap;
use std::sync::LazyLock;

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime};
use fancy_regex::{Captures, Regex};

const HOURS: &[(&str, u32)] = &[
    ("وحدة", 1), ("واحدة", 1), ("الواحدة", 1), ("تنتين", 2), ("ثنتين", 2), ("اتنين", 2), ("الثانية", 2),
    ("تلاتة", 3), ("ثلاثة", 3), ("ثلاث", 3), ("الثالثة", 3), ("أربعة", 4), ("اربعة", 4), ("الرابعة", 4),
    ("خمسة", 5), ("خمس", 5), ("الخامسة", 5), ("ستة", 6), ("ست", 6), ("السادسة", 6), ("سبعة", 7), ("سبع", 7),
    ("السابعة", 7), ("تمانية", 8), ("ثمانية", 8), ("ثمان", 8), ("الثامنة", 8), ("تسعة", 9), ("تسع", 9),
    ("التاسعة", 9), ("عشرة", 10), ("عشر", 10), ("العاشرة", 10), ("حدعش", 11), ("إحدعش", 11), ("حداشر", 11),
    ("الحادية عشرة", 11), ("طنعش", 12), ("اثنعش", 12), ("اتناشر", 12), ("الثانية عشرة", 12),
];
const HALVES: &[(&str, f64)] = &[("نص", 0.5), ("نصف", 0.5), ("ربع", 0.25)];
/// Minutes added to (or taken from) a whole hour: "ونص", "إلا ربع".
const FRACTIONS: &[(&str, i64)] = &[
    ("ونص", 30), ("والنصف", 30), ("ونصف", 30), ("وربع", 15), ("والربع", 15), ("وتلت", 20), ("وثلث", 20),
    ("والثلث", 20), ("إلا ربع", -15), ("الا ربع", -15), ("إلا ربعا", -15), ("إلا تلت", -20),
    ("إلا ثلث", -20), ("الا تلت", -20),
];
/// Monday is 0, as in `num_days_from_monday`.
const WEEKDAYS: &[(&str, u32)] = &[
    ("الاثنين", 0), ("الإثنين", 0), ("التنين", 0), ("monday", 0), ("الثلاثاء", 1), ("التلاتا", 1),
    ("tuesday", 1), ("الأربعاء", 2), ("الاربعاء", 2), ("الأربعا", 2), ("wednesday", 2), ("الخميس", 3),
    ("thursday", 3), ("الجمعة", 4), ("friday", 4), ("السبت", 5), ("saturday", 5), ("الأحد", 6), ("الاحد", 6),
    ("sunday", 6),
];
const RELATIVE_DAYS: &[(&str, i64)] = &[
    ("بعد بكرا", 2), ("بعد بكرة", 2), ("بعد بكره", 2), ("بعد غد", 2), ("بعد الغد", 2),
    ("day after tomorrow", 2), ("the day after tomorrow", 2), ("بكرا", 1), ("بكرة", 1), ("بكره", 1),
    ("غدا", 1), ("غدًا", 1), ("tomorrow", 1), ("اليوم", 0), ("الليلة", 0), ("today", 0), ("tonight", 0),
];
/// Parts of the day and the hours they cover, to tell 5 a.m. from 5 p.m.
const DAY_PARTS: &[(&str, (u32, u32))] = &[
    ("الصبح", (6, 11)), ("صباحا", (0, 11)), ("صباح", (6, 11)), ("الفجر", (3, 6)), ("in the morning", (0, 11)),
    ("الظهر", (11, 15)), ("ظهرا", (11, 15)), ("العصر", (14, 18)), ("عصرا", (14, 18)),
    ("المسا", (16, 23)), ("المساء", (16, 23)), ("مساء", (12, 23)), ("بالليل", (18, 23)), ("ليلا", (18, 23)),
    ("الليل", (18, 23)), ("العشا", (18, 23)), ("in the afternoon", (12, 18)),
    ("in the evening", (16, 23)), ("at night", (18, 23)), ("tonight", (18, 23)), ("الليلة", (18, 23)),
];
/// The hour meant by a part of the day said without a clock time.
const PART_HOURS: &[(&str, u32)] = &[
    ("الفجر", 5), ("الصبح", 8), ("صباحا", 8), ("صباح", 8), ("in the morning", 8), ("الظهر", 13), ("ظهرا", 13),
    ("العصر", 16), ("عصرا", 16), ("in the afternoon", 15),
];
/// Minutes in one of each unit.
const UNITS: &[(&str, f64)] = &[
    ("دقيقة", 1.0), ("دقايق", 1.0), ("دقائق", 1.0), ("دقيقه", 1.0), ("minute", 1.0), ("minutes", 1.0), ("min", 1.0),
    ("ساعة", 60.0), ("ساعات", 60.0), ("ساعه", 60.0), ("hour", 60.0), ("hours", 60.0), ("يوم", 1440.0),
    ("أيام", 1440.0), ("ايام", 1440.0), ("day", 1440.0), ("days", 1440.0), ("أسبوع", 10080.0),
    ("اسبوع", 10080.0), ("أسابيع", 10080.0), ("week", 10080.0), ("weeks", 10080.0),
];
const DUALS: &[(&str, f64)] = &[("دقيقتين", 2.0), ("ساعتين", 120.0), ("يومين", 2880.0), ("أسبوعين", 20160.0), ("اسبوعين", 20160.0)];

/// No letter (Latin or Arabic) right before or after a word.
const BEFORE: &str = r"(?<![\w\x{0600}-\x{06FF}])";
const AFTER: &str = r"(?![\w\x{0600}-\x{06FF}])";

fn table<V: Copy>(pairs: &[(&'static str, V)]) -> HashMap<&'static str, V> {
    pairs.iter().copied().collect()
}

/// An alternation of the words, longest first, so a longer phrase wins over its start.
fn any_of<V>(pairs: &[(&str, V)]) -> String {
    let mut words: Vec<&str> = pairs.iter().map(|(w, _)| *w).collect();
    words.sort_by_key(|w| std::cmp::Reverse(w.chars().count()));
    words.iter().map(|w| fancy_regex::escape(w).into_owned()).collect::<Vec<_>>().join("|")
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid built-in pattern")
}

struct Words {
    hours: HashMap<&'static str, u32>,
    halves: HashMap<&'static str, f64>,
    fractions: HashMap<&'static str, i64>,
    weekdays: HashMap<&'static str, u32>,
    relative_days: HashMap<&'static str, i64>,
    day_parts: HashMap<&'static str, (u32, u32)>,
    part_hours: HashMap<&'static str, u32>,
    units: HashMap<&'static str, f64>,
    duals: HashMap<&'static str, f64>,
}

static WORDS: LazyLock<Words> = LazyLock::new(|| Words {
    hours: table(HOURS),
    halves: table(HALVES),
    fractions: table(FRACTIONS),
    weekdays: table(WEEKDAYS),
    relative_days: table(RELATIVE_DAYS),
    day_parts: table(DAY_PARTS),
    part_hours: table(PART_HOURS),
    units: table(UNITS),
    duals: table(DUALS),
});

struct Patterns {
    after: Regex,
    clock: Regex,
    bare_clock: Regex,
    weekday: Regex,
    relative_day: Regex,
    day_part: Regex,
    lead: Regex,
    trail: Regex,
    written_date: Regex,
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| {
    let counts = format!("{}|{}", any_of(HOURS), any_of(HALVES));
    let fractions = any_of(FRACTIONS);
    Patterns {
        after: regex(&format!(
            r"(?i){BEFORE}(?:بعد|خلال|كمان|in|after)\s+(?:(\d+(?:\.\d+)?|{counts}|an?|half an)\s+)?({}|{})(\s+(?:{fractions}))?{AFTER}",
            any_of(DUALS), any_of(UNITS),
        )),
        clock: regex(&format!(
            r"(?i){BEFORE}(?:(?:على|ع|في|at)\s*)?(?:(?:الساعة|الساعه|ساعة|at|o'clock)\s+)(\d{{1,2}}(?::\d{{2}})?|{})((?:\s+(?:{fractions}))?)\s*(am|pm|a\.m\.|p\.m\.|ص|م)?{AFTER}",
            any_of(HOURS),
        )),
        bare_clock: regex(&format!(r"(?i){BEFORE}(\d{{1,2}}:\d{{2}}|\d{{1,2}}(?=\s*(?:am|pm)))(\s*)(am|pm|ص|م)?{AFTER}")),
        weekday: regex(&format!(r"(?i){BEFORE}(?:يوم\s+|on\s+|next\s+)?({})(\s+(?:الجاي|القادم|next))?{AFTER}", any_of(WEEKDAYS))),
        relative_day: regex(&format!(r"(?i){BEFORE}({}){AFTER}", any_of(RELATIVE_DAYS))),
        day_part: regex(&format!(r"(?i){BEFORE}({}){AFTER}", any_of(DAY_PARTS))),
        lead: regex(concat!(
            r"(?i)^\s*(?:يا\s+جارفيس|جارفيس|jarvis)?[،,\s]*",
            r"(?:لو سمحت(?:ي)?|please|من فضلك)?\s*",
            r"(?:ذكّ?ر(?:ني|يني|نا)|فكّ?ر(?:ني|يني)|نبّ?ه(?:ني|يني)|remind me|set a reminder)",
            r"[،,\s]*(?:(?:إني|اني|أني|إنو|أنو|انو|أن|ان|ب|to|that|about)\s+)?",
        )),
        trail: regex(r"(?i)^(?:[،,\s]*(?:إني|اني|أني|أن|ان|to|that|about)\s+)"),
        written_date: regex(r"(?i)(?<!\d)(?:(?:on|في|يوم)\s+)?(?:(\d{4})-(\d{1,2})-(\d{1,2})|(\d{1,2})/(\d{1,2})(?:/(\d{4}))?)(?:\s+(\d{1,2}):(\d{2}))?(?!\d)"),
    }
});

/// The moment a sentence names (if any) and the sentence without its time words.
pub fn parse_when(sentence: &str, now: NaiveDateTime) -> (Option<NaiveDateTime>, String) {
    let words = &*WORDS;
    let patterns = &*PATTERNS;
    let text = normalize(sentence);
    let mut rest = match find(&patterns.lead, &text) {
        Some(lead) => text[lead.get(0).unwrap().end()..].to_string(),
        None => text.clone(),
    };

    if let Some(m) = find(&patterns.after, &rest) {
        let minutes = after_minutes(&m, words);
        let cut_rest = cut(&rest, &m);
        return (Some(now + minutes_duration(minutes)), tidy(&cut_rest));
    }

    let mut day: Option<NaiveDate> = None;
    if let Some(m) = find(&patterns.relative_day, &rest) {
        let word = group(&m, 1).to_lowercase();
        let ahead = words.relative_days.get(word.as_str()).copied().unwrap_or(0);
        day = Some(now.date() + Duration::days(ahead));
        if word != "الليلة" && word != "tonight" {
            rest = cut(&rest, &m);
        }
    } else if let Some(m) = find(&patterns.weekday, &rest) {
        let wanted = words.weekdays.get(group(&m, 1).to_lowercase().as_str()).copied().unwrap_or(0);
        let ahead = (wanted + 7 - now.weekday().num_days_from_monday()) % 7;
        let mut date = now.date() + Duration::days(ahead.into());
        if ahead == 0 && !group(&m, 2).is_empty() {
            date += Duration::days(7);
        }
        day = Some(date);
        rest = cut(&rest, &m);
    }

    let mut part: Option<String> = None;
    if let Some(m) = find(&patterns.day_part, &rest) {
        part = Some(group(&m, 1).to_lowercase());
        rest = cut(&rest, &m);
    }

    let clock = find(&patterns.clock, &rest).or_else(|| find(&patterns.bare_clock, &rest));
    if let Some(clock) = clock {
        let Some(moment) = clock_moment(&clock, day, part.as_deref(), now, sentence) else {
            return (None, tidy(&rest));
        };
        rest = cut(&rest, &clock);
        return ((moment > now).then_some(moment), tidy(&rest));
    }

    if day.is_some() || part.is_some() {
        let hour = match &part {
            Some(p) => words.part_hours.get(p.as_str()).copied().unwrap_or(20),
            None => 9,
        };
        let mut moment = at(day.unwrap_or(now.date()), hour, 0);
        if moment <= now {
            let week = day.is_some() && names_weekday(sentence);
            moment += Duration::days(if week { 7 } else { 1 });
        }
        return (Some(moment), tidy(&rest));
    }
    written_date(&rest, now)
}

/// Western digits, and no short vowel marks or tatweel.
fn normalize(sentence: &str) -> String {
    sentence
        .chars()
        .filter(|c| !matches!(c, '\u{064B}'..='\u{0652}' | '\u{0640}'))
        .map(|c| match c {
            '\u{0660}'..='\u{0669}' => char::from(b'0' + (c as u32 - 0x0660) as u8),
            _ => c,
        })
        .collect()
}

fn find<'t>(pattern: &Regex, text: &'t str) -> Option<Captures<'t>> {
    pattern.captures(text).ok().flatten()
}

fn group<'t>(captures: &Captures<'t>, index: usize) -> &'t str {
    captures.get(index).map_or("", |m| m.as_str())
}

fn cut(text: &str, captures: &Captures) -> String {
    let whole = captures.get(0).unwrap();
    format!("{} {}", &text[..whole.start()], &text[whole.end()..])
}

fn minutes_duration(minutes: f64) -> Duration {
    Duration::seconds((minutes * 60.0).round() as i64)
}

fn at(date: NaiveDate, hour: u32, minute: u32) -> NaiveDateTime {
    date.and_time(NaiveTime::from_hms_opt(hour, minute, 0).unwrap_or_default())
}

/// "in 2 hours", "بعد ساعة ونص", "half an hour": the minutes from now.
fn after_minutes(m: &Captures, words: &Words) -> f64 {
    let unit = group(m, 2).to_lowercase();
    let per_unit = words.duals.get(unit.as_str()).or(words.units.get(unit.as_str())).copied().unwrap_or(60.0);
    let mut minutes = if words.duals.contains_key(unit.as_str()) {
        per_unit
    } else {
        let raw = match group(m, 1) { "" => "1".to_string(), r => r.to_lowercase() };
        let amount = match raw.as_str() {
            "half an" => 0.5,
            "a" | "an" => 1.0,
            r => words.hours.get(r).map(|h| f64::from(*h))
                .or(words.halves.get(r).copied())
                .unwrap_or_else(|| r.parse().unwrap_or(1.0)),
        };
        amount * per_unit
    };
    let extra = group(m, 3).trim();
    if let Some(fraction) = words.fractions.get(extra) {
        let base = if per_unit == 60.0 || per_unit == 120.0 { 60.0 } else if per_unit < 60.0 { 1.0 } else { 1440.0 };
        minutes += *fraction as f64 / 60.0 * base;
    }
    minutes
}

/// "الساعة خمسة ونص المسا", "at 5 pm", "17:30": the moment, or None for a time that
/// cannot be (25:00).
fn clock_moment(
    clock: &Captures,
    day: Option<NaiveDate>,
    part: Option<&str>,
    now: NaiveDateTime,
    sentence: &str,
) -> Option<NaiveDateTime> {
    let words = &*WORDS;
    let raw = group(clock, 1).to_lowercase();
    let (mut hour, minute) = match words.hours.get(raw.as_str()) {
        Some(hour) => (*hour, 0),
        None => {
            let (head, tail) = raw.split_once(':').unwrap_or((&raw, "0"));
            (head.parse().ok()?, tail.parse().ok()?)
        }
    };
    if hour > 24 || minute > 59 {
        return None;
    }
    hour %= 24;
    let shift = words.fractions.get(group(clock, 2).trim()).copied().unwrap_or(0);
    let suffix = group(clock, 3).replace('.', "").to_lowercase();
    match (suffix.as_str(), part) {
        ("pm" | "م", _) if hour < 12 => hour += 12,
        ("am" | "ص", _) if hour == 12 => hour = 0,
        ("", Some(part)) => {
            let (low, high) = words.day_parts.get(part).copied().unwrap_or((0, 23));
            let fits = (low..=high).contains(&hour);
            if hour < 12 && !fits && low <= hour + 12 && hour + 12 <= high.max(12) {
                hour += 12;
            }
        }
        _ => {}
    }
    let unmarked = suffix.is_empty() && part.is_none();
    let mut moment = at(day.unwrap_or(now.date()), hour, minute) + Duration::minutes(shift);
    let twelve = Duration::hours(12);
    match day {
        // "at 5" said at 2 p.m. means 17:00, not tomorrow morning.
        None if moment <= now => {
            if unmarked && (1..12).contains(&hour) && moment + twelve > now {
                moment += twelve;
            } else {
                moment += Duration::days(1);
            }
        }
        Some(date) if date == now.date() && moment <= now && unmarked && hour < 12 && moment + twelve > now => {
            moment += twelve;
        }
        _ => {}
    }
    if day.is_some() && moment <= now && names_weekday(sentence) {
        moment += Duration::days(7);
    }
    Some(moment)
}

fn names_weekday(sentence: &str) -> bool {
    PATTERNS.weekday.is_match(sentence).unwrap_or(false)
}

/// A written date: `2026-12-24`, `24/12` or `24/12/2026`, with an optional `HH:MM`.
/// A date without a time means 9 in the morning.
fn written_date(rest: &str, now: NaiveDateTime) -> (Option<NaiveDateTime>, String) {
    let Some(m) = find(&PATTERNS.written_date, rest) else {
        return (None, tidy(rest));
    };
    let number = |i: usize| group(&m, i).parse::<u32>().ok();
    let (year, month, day) = match number(1) {
        Some(year) => (year as i32, number(2), number(3)),
        None => (number(6).map_or(now.year(), |y| y as i32), number(5), number(4)),
    };
    let (hour, minute) = (number(7).unwrap_or(9), number(8).unwrap_or(0));
    let moment = NaiveDate::from_ymd_opt(year, month.unwrap_or(0), day.unwrap_or(0))
        .and_then(|date| date.and_hms_opt(hour, minute, 0))
        .filter(|moment| *moment > now);
    match moment {
        Some(moment) => (Some(moment), tidy(&cut(rest, &m))),
        None => (None, tidy(rest)),
    }
}

/// The reminder's own words: no time leftovers, no leading "to"/"إني".
fn tidy(text: &str) -> String {
    static TAIL: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?:^|\s)(?:في|على|ع|on|at)$"));
    let spaced = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = spaced.trim_matches(|c| " ،,.؟?!".contains(c));
    let trimmed = TAIL.replace(trimmed, "").trim().to_string();
    let trimmed = PATTERNS.trail.replace(&trimmed, "").to_string();
    trimmed.trim_matches(|c| " ،,.".contains(c)).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monday 2026-12-07, 14:00.
    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 7).unwrap().and_hms_opt(14, 0, 0).unwrap()
    }

    fn when(sentence: &str) -> (String, String) {
        let (moment, rest) = parse_when(sentence, now());
        (moment.map(|m| m.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default(), rest)
    }

    /// Same answers as the Python version on the sentences in `tests/data/when_cases.json`.
    #[test]
    fn matches_python() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../tests/data/when_cases.json")).unwrap();
        let mismatches: Vec<String> = cases
            .iter()
            .filter_map(|case| {
                let sentence = case["sentence"].as_str().unwrap();
                let expected = (case["due"].as_str().unwrap().to_string(), case["rest"].as_str().unwrap().to_string());
                let got = when(sentence);
                (got != expected).then(|| format!("{sentence}: got {got:?}, Python {expected:?}"))
            })
            .collect();
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }

    #[test]
    fn dialect_clock_and_day() {
        assert_eq!(when("ذكرني بكرا الساعة خمسة ونص المسا أتصل بأمي"), ("2026-12-08 17:30".into(), "أتصل بأمي".into()));
        assert_eq!(when("remind me tomorrow at 9 am to call Sam"), ("2026-12-08 09:00".into(), "call Sam".into()));
        assert_eq!(when("ذكرني الساعة ٥ إني أطلع"), ("2026-12-07 17:00".into(), "أطلع".into()));
        assert_eq!(when("نبهني الساعة تسعة إلا ربع الصبح"), ("2026-12-08 08:45".into(), "".into()));
    }

    #[test]
    fn relative_amounts() {
        assert_eq!(when("ذكرني بعد ساعتين أشرب مي").0, "2026-12-07 16:00");
        assert_eq!(when("remind me in half an hour to stretch").0, "2026-12-07 14:30");
        assert_eq!(when("بعد ساعة ونص").0, "2026-12-07 15:30");
        assert_eq!(when("in 10 minutes").0, "2026-12-07 14:10");
    }

    #[test]
    fn weekdays_parts_and_dates() {
        assert_eq!(when("ذكرني يوم الخميس اجتماع").0, "2026-12-10 09:00");
        assert_eq!(when("remind me on monday at 9 am gym"), ("2026-12-14 09:00".into(), "gym".into()));
        assert_eq!(when("ذكرني العصر"), ("2026-12-07 16:00".into(), "".into()));
        assert_eq!(when("remind me on 24/12 party"), ("2026-12-24 09:00".into(), "party".into()));
        assert_eq!(when("ذكرني أتصل بأمي").0, "");
        assert_eq!(when("الساعة 25").0, "");
    }
}
