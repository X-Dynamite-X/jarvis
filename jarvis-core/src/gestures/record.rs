//! A recording session for tuning, run by hand: asks for one gesture after another (a
//! desktop notice) and writes the hand and body points of each frame (numbers only, no
//! picture) to the file in `GESTURE_RECORD`.
//!
//! `GESTURE_RECORD=/tmp/points.jsonl cargo test -p jarvis-core --lib gestures::record -- --ignored --nocapture`

use std::io::Write;
use std::time::{Duration, Instant};

use serde_json::json;

const STEPS: &[(&str, &str)] = &[
    ("open", "كف مفتوح ثابت، اليد في منتصف الكاميرا"),
    ("pinch", "اقرص الإبهام مع السبابة فقط وأمسك"),
    ("gather", "اجمع أطراف الإبهام والسبابة والوسطى معًا وأمسك"),
    ("gather_move", "وأنت جامع الأصابع: حرّك يدك ببطء للأعلى ثم للأسفل"),
    ("victory", "علامة النصر ✌: السبابة والوسطى مرفوعتان والباقي مثني"),
    ("victory_move", "✌ حرّكها ببطء للأعلى ثم للأسفل"),
    ("point", "أشِر بالسبابة وحدها للأعلى"),
    ("middle_pinch", "الإبهام على طرف الوسطى، والسبابة مرفوعة"),
    ("fist", "قبضة"),
    ("swipe_side", "كف مفتوح: حرّكه بسرعة يمينًا ثم يسارًا"),
    ("none", "أنزل يديك بعيدًا عن الكاميرا"),
];

/// Shows `text`, and with `GESTURE_SPEAK` (the running Jarvis's server.json) Jarvis says it
/// too, so the user need not look away from the camera.
fn notice(text: &str) {
    let _ = std::process::Command::new("notify-send").args(["-t", "3500", "Jarvis ✋", text]).status();
    let Ok(path) = std::env::var("GESTURE_SPEAK") else { return };
    let server: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let (url, token) = (server["url"].as_str().unwrap(), server["token"].as_str().unwrap());
    // The token goes through curl's standard input, not its arguments.
    let mut curl = std::process::Command::new("curl")
        .args(["-s", "-o", "/dev/null", "-H", "@-", "-H", "content-type: application/json"])
        .args(["-d", &json!({ "text": text }).to_string(), &format!("{url}/api/voice/speak")])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(curl.stdin.take().unwrap(), "x-jarvis-token: {token}").unwrap();
    let _ = curl.wait();
}

#[test]
#[ignore]
fn record_session() {
    let path = std::env::var("GESTURE_RECORD").expect("GESTURE_RECORD");
    let mut out = std::fs::File::create(&path).unwrap();
    let camera = super::camera::Camera::open("/dev/video0", 640, 360).unwrap();
    let mut hands = super::hands::Tracker::new(2).unwrap();
    let mut body = super::body::BodyTracker::new().unwrap();
    notice("تسجيل الإيماءات يبدأ بعد 5 ثوانٍ. ارفع يدك إلى منتصف الكاميرا في كل حركة");
    std::thread::sleep(Duration::from_secs(5));
    for (label, ask) in STEPS {
        notice(&format!("استعد: {ask}"));
        let ready = Instant::now();
        // Keep reading frames while the user gets ready: the trackers follow the hand.
        while ready.elapsed() < Duration::from_secs(7) {
            if let Some(frame) = camera.next(Duration::from_millis(200)).unwrap() {
                hands.hands(&frame).unwrap();
            }
        }
        notice("الآن");
        let start = Instant::now();
        let mut frames = 0;
        while start.elapsed() < Duration::from_secs(4) {
            let Some(frame) = camera.next(Duration::from_millis(200)).unwrap() else { continue };
            frames += 1;
            let found = hands.hands(&frame).unwrap();
            let arms = if frames % 3 == 0 { body.body(&frame).unwrap() } else { None };
            let line = json!({
                "label": label,
                "t": start.elapsed().as_secs_f32(),
                "w": frame.width, "h": frame.height,
                "hands": found.iter().map(|h| json!({
                    "score": h.score,
                    "pose": format!("{:?}", super::pose::pose(h, false)),
                    "points": h.points.iter().map(|p| [p.x, p.y, p.z]).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
                "body": arms.map(|b| b.joints.iter().map(|j| [j.x, j.y, j.seen]).collect::<Vec<_>>()),
            });
            writeln!(out, "{line}").unwrap();
        }
        println!("{label}: {frames} frames");
    }
    notice("انتهى التسجيل، شكرًا");
}

/// Replays a recording through the poses as gesture mode reads them (the raised hand,
/// steadied), and prints what each asked gesture was read as in its last 2.5 s.
#[test]
#[ignore]
fn replay() {
    use super::hands::{Hand, Point};
    use super::pose::{pose, Steady};
    let text = std::fs::read_to_string(std::env::var("GESTURE_RECORD").expect("GESTURE_RECORD")).unwrap();
    let mut counts: Vec<(String, std::collections::BTreeMap<String, usize>)> = vec![];
    let mut steady = Steady::default();
    for line in text.lines() {
        let row: serde_json::Value = serde_json::from_str(line).unwrap();
        let label = row["label"].as_str().unwrap().to_string();
        let aspect = row["w"].as_f64().unwrap() as f32 / row["h"].as_f64().unwrap() as f32;
        let mut hands: Vec<Hand> = row["hands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| {
                let mut points = [Point::default(); 21];
                for (i, p) in h["points"].as_array().unwrap().iter().enumerate() {
                    let v = |k: usize| p[k].as_f64().unwrap() as f32;
                    points[i] = Point { x: v(0), y: v(1), z: v(2) };
                }
                Hand { points, score: 1.0, aspect }
            })
            .collect();
        hands.sort_by(|a, b| a.points[0].y.total_cmp(&b.points[0].y));
        let read = steady.feed(hands.first().map(|h| pose(h, false)));
        if row["t"].as_f64().unwrap() < 1.5 {
            continue;
        }
        if counts.last().is_none_or(|(l, _)| *l != label) {
            counts.push((label.clone(), Default::default()));
        }
        let name = read.map_or_else(|| "-".to_string(), |p| format!("{p:?}"));
        *counts.last_mut().unwrap().1.entry(name).or_default() += 1;
    }
    for (label, seen) in counts {
        let mut seen: Vec<_> = seen.into_iter().collect();
        seen.sort_by_key(|s| std::cmp::Reverse(s.1));
        println!("{label:13} {seen:?}");
    }
}
