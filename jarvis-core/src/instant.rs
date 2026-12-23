//! Commands that need no model: "وقف الموسيقى", "ارفع الصوت", "lock the screen".
//!
//! Only a whole sentence that can mean one thing is taken; anything else goes to the model.
//! The calls run through the registry like the model's own: same permissions, same audit.
//! (After Freefall's `instant.py`, MIT.)

use serde_json::{json, Value};

use crate::textsim::{normalize_ar, words};

/// One tool call.
#[derive(Debug, Clone, PartialEq)]
pub struct Order {
    pub tool: &'static str,
    pub arguments: Value,
}

fn order(tool: &'static str, arguments: Value) -> Order {
    Order { tool, arguments }
}

/// Said before or after a command without changing it (longest first).
const POLITE: &[&str] = &[
    "من فضلك", "لو سمحت", "الله يخليك", "can you", "could you", "يا", "جارفيس", "جارفس", "رجاء", "ممكن", "الان", "هلا", "هلق",
    "hey", "ok", "okay", "jarvis", "please", "now",
];
const HALT: &[&str] = &["وقف", "توقف", "قف", "اوقف", "كفي", "اسكت", "stop", "halt", "pause", "stop it", "be quiet", "shut up", "enough"];
const CANCEL: &[&str] = &["الغ", "الغي", "الغاء", "الغيها", "الغ المهمه", "الغي المهمه", "cancel", "cancel it", "abort"];

const PAUSE: &[&str] = &["وقف", "اوقف", "pause", "stop"];
const PLAY: &[&str] = &["شغل", "كمل", "play", "resume", "continue"];
const MUSIC: &[&str] = &[
    "الموسيقي", "موسيقي", "الاغنيه", "الاغاني", "الفيديو", "music", "the music", "the song", "song", "the video",
];
const NEXT: &[&str] = &[
    "الاغنيه التاليه", "الاغنيه الجايه", "الاغنيه اللي بعدها", "next song", "next track", "skip this song", "skip the song", "skip song",
];
const PREVIOUS: &[&str] = &["الاغنيه السابقه", "الاغنيه اللي قبلها", "previous song", "previous track", "last song"];

const UP: &[&str] = &["ارفع", "علي", "زيد", "زود", "raise", "increase", "turn up"];
const DOWN: &[&str] = &["اخفض", "خفض", "وطي", "نزل", "قلل", "lower", "decrease", "reduce", "turn down"];
const SET: &[&str] = &["اضبط", "حط", "خلي", "اجعل", "set", "put"];
const VOLUME: &[&str] = &["الصوت", "صوت", "the volume", "volume", "the sound"];
const BRIGHTNESS: &[&str] = &["سطوع الشاشه", "السطوع", "اضاءه الشاشه", "the screen brightness", "the brightness", "brightness"];
const LOUDER: &[&str] = &["volume up", "turn the volume up", "turn it up", "louder"];
const QUIETER: &[&str] = &["volume down", "turn the volume down", "turn it down", "quieter"];
const LITTLE: &[&str] = &["شوي", "شويه", "قليلا", "a little", "a bit", "a little bit"];
const LOT: &[&str] = &["كتير", "كثير", "كثيرا", "a lot"];

/// Whole sentences with one meaning: tool and its arguments.
const FIXED: &[(&[&str], &str, &str)] = &[
    (&["اكتم الصوت", "اكتم", "mute", "mute the sound", "mute the volume"], "mute_audio", r#"{"toggle": false, "mode": "1"}"#),
    (&["الغ كتم الصوت", "الغي كتم الصوت", "الغاء كتم الصوت", "رجع الصوت", "unmute", "unmute the sound"], "mute_audio", r#"{"toggle": false, "mode": "0"}"#),
    (&["اقفل الشاشه", "قفل الشاشه", "lock the screen", "lock screen", "lock my screen"], "lock_screen", "{}"),
    (&["صور الشاشه", "خذ لقطه شاشه", "خد لقطه شاشه", "لقطه شاشه", "screenshot", "take a screenshot"], "screenshot", "{}"),
    (NEXT, "media_control", r#"{"action": "next"}"#),
    (PREVIOUS, "media_control", r#"{"action": "previous"}"#),
    (LOUDER, "set_volume", r#"{"delta": 10}"#),
    (QUIETER, "set_volume", r#"{"delta": -10}"#),
];

const NUMBERS: &[(&str, i64)] = &[
    ("صفر", 0), ("خمسه", 5), ("عشره", 10), ("عشرين", 20), ("ثلاثين", 30), ("تلاتين", 30), ("اربعين", 40), ("خمسين", 50),
    ("ستين", 60), ("سبعين", 70), ("ثمانين", 80), ("تمانين", 80), ("تسعين", 90), ("ميه", 100), ("مئه", 100),
    ("ten", 10), ("twenty", 20), ("thirty", 30), ("forty", 40), ("fifty", 50), ("sixty", 60), ("seventy", 70),
    ("eighty", 80), ("ninety", 90), ("hundred", 100), ("a hundred", 100),
];

/// The sentence without its politeness, marks and letter variants.
pub(crate) fn plain(text: &str) -> String {
    let text = normalize_ar(text).replace(['%', '٪'], " percent ");
    let joined = words(&text).join(" ");
    let mut rest = joined.as_str();
    'again: loop {
        for word in POLITE {
            if let Some(shorter) = after(rest, word).or_else(|| before(rest, word)).filter(|s| !s.is_empty()) {
                rest = shorter;
                continue 'again;
            }
        }
        return rest.to_string();
    }
}

/// What follows `phrase`, when the text starts with it as whole words.
fn after<'a>(text: &'a str, phrase: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(phrase)?;
    if rest.is_empty() { Some(rest) } else { rest.strip_prefix(' ') }
}

fn before<'a>(text: &'a str, phrase: &str) -> Option<&'a str> {
    text.strip_suffix(phrase)?.strip_suffix(' ')
}

fn after_any<'a>(text: &'a str, phrases: &[&str]) -> Option<&'a str> {
    phrases.iter().find_map(|phrase| after(text, phrase))
}

fn number(text: &str) -> Option<i64> {
    let digits: Option<String> = text.chars().map(|c| match c {
        '٠'..='٩' => char::from_digit(c as u32 - '٠' as u32, 10),
        _ => c.is_ascii_digit().then_some(c),
    }).collect();
    let spelled = || NUMBERS.iter().find(|(name, _)| *name == text).map(|(_, value)| *value);
    digits.and_then(|d| d.parse().ok()).or_else(spelled).filter(|n| (0..=100).contains(n))
}

/// "الى 50", "ل50", "to 50 percent", "50%": a level. A bare number could be a step: None.
fn level(text: &str) -> Option<i64> {
    let percent = ["percent", "بالميه", "بالمئه", "في الميه"].iter().find_map(|p| before(text, p));
    let body = percent.unwrap_or(text);
    let to = after_any(body, &["الي", "علي", "ل", "to", "at"]).or_else(|| body.strip_prefix('ل'));
    match to {
        Some(value) => number(value),
        None => number(body).filter(|_| percent.is_some()),
    }
}

/// "ارفع الصوت", "turn the brightness down a bit", "اضبط الصوت على 50".
fn adjust(text: &str, things: &[&str], tool: &'static str) -> Option<Order> {
    let signs = [(UP, 1), (DOWN, -1), (SET, 0)];
    let (sign, rest) = signs.iter().find_map(|(verbs, sign)| Some((*sign, after_any(text, verbs)?)))?;
    let tail = after_any(rest, things)?;
    if let Some(level) = level(tail) {
        return Some(order(tool, json!({"level": level})));
    }
    let step = match tail {
        "" => 10,
        _ if LITTLE.contains(&tail) => 5,
        _ if LOT.contains(&tail) => 25,
        _ => return None,
    };
    (sign != 0).then(|| order(tool, json!({"delta": sign * step})))
}

/// Is the whole sentence an order to stop? "وقف الموسيقى" is not: it says what to stop.
pub fn is_stop(text: &str) -> bool {
    let text = plain(text);
    HALT.contains(&text.as_str()) || CANCEL.contains(&text.as_str())
}

/// The calls that do what `text` says, to be tried in turn until one works; empty when a
/// model must read it. `app` gives the id of the app with exactly that name.
pub fn orders(text: &str, app: impl Fn(&str) -> Option<String>) -> Vec<Order> {
    let text = plain(text);
    let text = text.as_str();
    // A guide on the screen first: it is what talks while nothing else runs.
    let guide_off = || order("screen_guide", json!({"stop": true}));
    if CANCEL.contains(&text) {
        return vec![guide_off(), order("task_control", json!({"action": "cancel"}))];
    }
    let pause = || order("media_control", json!({"action": "pause"}));
    if HALT.contains(&text) {
        return vec![guide_off(), order("task_control", json!({"action": "pause"})), pause()];
    }
    if let Some((_, tool, arguments)) = FIXED.iter().find(|(said, _, _)| said.contains(&text)) {
        return vec![order(tool, serde_json::from_str(arguments).expect("FIXED holds JSON"))];
    }
    let of_music = |verbs: &[&str]| after_any(text, verbs).is_some_and(|rest| MUSIC.contains(&rest));
    let found = if of_music(PAUSE) {
        Some(pause())
    } else if of_music(PLAY) {
        Some(order("media_control", json!({"action": "play"})))
    } else {
        adjust(text, VOLUME, "set_volume").or_else(|| adjust(text, BRIGHTNESS, "set_brightness")).or_else(|| {
            let name = after_any(text, &["افتح", "افتحلي", "افتح لي", "open", "launch"])?;
            Some(order("open_app", json!({"name": app(name)?})))
        })
    };
    found.into_iter().collect()
}

fn arabic(text: &str) -> bool {
    text.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
}

/// Said when it is done, in the language of the command.
pub fn done(text: &str) -> &'static str {
    if arabic(text) { "تم." } else { "Done." }
}

/// The end of a turn that was stopped, in the language of its question.
pub fn stopped(text: &str) -> &'static str {
    if arabic(text) { "توقفت." } else { "Stopped." }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Option<(&'static str, Value)> {
        let app = |name: &str| (name == "فايرفوكس" || name == "firefox").then(|| "firefox-esr".to_string());
        let mut found = orders(text, app);
        assert!(found.len() <= 1, "{text}");
        found.pop().map(|o| (o.tool, o.arguments))
    }

    #[test]
    fn every_fixed_phrase_is_reachable() {
        for (said, tool, _) in FIXED {
            for phrase in *said {
                assert_eq!(plain(phrase), *phrase, "written as `plain` leaves it");
                assert_eq!(one(phrase).map(|o| o.0), Some(*tool), "{phrase}");
            }
        }
        for phrase in [HALT, CANCEL].concat() {
            assert!(is_stop(phrase), "{phrase}");
        }
        for list in [PAUSE, PLAY, MUSIC, UP, DOWN, SET, VOLUME, BRIGHTNESS, LITTLE, LOT] {
            for phrase in list {
                assert_eq!(normalize_ar(phrase), *phrase);
            }
        }
    }

    #[test]
    fn commands() {
        let cases = [
            ("وقّف الموسيقى.", "media_control", json!({"action": "pause"})),
            ("يا جارفيس، شغّل الموسيقى لو سمحت", "media_control", json!({"action": "play"})),
            ("الأغنية التالية", "media_control", json!({"action": "next"})),
            ("ارفع الصوت", "set_volume", json!({"delta": 10})),
            ("علّي الصوت شوي", "set_volume", json!({"delta": 5})),
            ("وطّي الصوت كتير", "set_volume", json!({"delta": -25})),
            ("اضبط الصوت على 50", "set_volume", json!({"level": 50})),
            ("اخفض الصوت إلى ٣٠٪", "set_volume", json!({"level": 30})),
            ("خلي الصوت ل40", "set_volume", json!({"level": 40})),
            ("ارفع الصوت لسبعين", "set_volume", json!({"level": 70})),
            ("Turn up the volume a bit, please", "set_volume", json!({"delta": 5})),
            ("set the volume to 20%", "set_volume", json!({"level": 20})),
            ("اخفض سطوع الشاشة", "set_brightness", json!({"delta": -10})),
            ("اقفل الشاشة", "lock_screen", json!({})),
            ("افتح فايرفوكس", "open_app", json!({"name": "firefox-esr"})),
            ("Open Firefox", "open_app", json!({"name": "firefox-esr"})),
        ];
        for (text, tool, arguments) in cases {
            assert_eq!(one(text), Some((tool, arguments)), "{text}");
        }
    }

    #[test]
    fn everything_else_goes_to_the_model() {
        for text in [
            "لا توقف الموسيقى", "ارفع الصوت بعشرين", "ارفع الصوت 20", "ارفع صوت التلفاز", "اضبط الصوت", "سكر الشاشة",
            "شغل أغنية فيروز", "افتح الملف الأخير", "اقفل الشاشة بعد ساعة", "وقف الموسيقى وافتح فايرفوكس", "set the volume to 900",
            "next", "كمل", "pause the download", "جارفيس", "", "؟",
        ] {
            assert_eq!(one(text), None, "{text}");
        }
    }

    #[test]
    fn stopping() {
        for text in ["وقف", "جارفيس، توقّف!", "إلغاء", "Stop.", "please stop"] {
            assert!(is_stop(text), "{text}");
        }
        for text in ["وقف الموسيقى", "توقف المطر؟", "stop at five", "لا", "خلص"] {
            assert!(!is_stop(text), "{text}");
        }
        let tools: Vec<_> = orders("وقف", |_| None).iter().map(|o| o.tool).collect();
        assert_eq!(tools, ["screen_guide", "task_control", "media_control"], "a guide, else a task, else the music");
        assert_eq!(orders("cancel", |_| None).len(), 2, "the music is not cancelled");
    }
}
