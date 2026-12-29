//! Voice commands: `voices`, `setup`, `tts-test`, `ptt`, `voice-enroll` and `voice-verify`.

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use jarvis::config::Settings;
use jarvis::runtime::{ProfileStore, Runtime};
use jarvis::voice::audio::{Mic, Player};
use jarvis::voice::identity::{self, dialects, find_dialect, find_voice, personas, Dialect, Identity};
use jarvis::voice::speaker::{SpeakerId, ENROLL_PROMPTS_AR};
use jarvis::voice::tts::TtsEngine;

/// A sample in each dialect family, with numbers, a time and an app name to judge.
const SAMPLES: [(&str, &str); 5] = [
    ("levantine", "أهلين! هلّق الساعة 3:30، وعندك 2 مواعيد بكرا. بدك افتحلك Spotify؟"),
    ("egyptian", "أهلاً! الساعة دلوقتي 3:30، وعندك 2 مواعيد بكرة. عايز أفتحلك Spotify؟"),
    ("gulf", "هلا والله! الحين الساعة 3:30، وعندك 2 مواعيد بكرة. تبي أشغّل لك Spotify؟"),
    ("msa", "مرحبًا! الساعة الآن 3:30، ولديك 3 مواعيد غدًا. هل تريد أن أفتح لك Spotify؟"),
    ("english", "Hi there! It's 3:30 now and you've got 2 meetings tomorrow. Want me to open Spotify?"),
];
/// So a sample never uses another dialect's giveaway words.
const DIALECT_SAMPLES: [(&str, &str); 2] = [
    ("syrian", "أهلين! هلأ الساعة 3:30، وعندك 2 مواعيد بكرا. بدك افتحلك Spotify؟"),
    ("jordanian", "أهلين! هسّا الساعة 3:30، وعندك 2 مواعيد بكرا. بدك أفتحلك Spotify؟"),
];
const NAMES_IN_LATIN: [(&str, &str); 22] = [
    ("أحمد", "Ahmed"), ("احمد", "Ahmed"), ("محمد", "Mohammed"), ("محمود", "Mahmoud"), ("سارة", "Sara"),
    ("ساره", "Sara"), ("توني", "Tony"), ("خالد", "Khaled"), ("علي", "Ali"), ("عمر", "Omar"),
    ("يوسف", "Youssef"), ("كريم", "Kareem"), ("ليلى", "Layla"), ("نور", "Noor"), ("رامي", "Rami"),
    ("سامي", "Sami"), ("طارق", "Tariq"), ("زيد", "Zaid"), ("حسن", "Hassan"), ("حسين", "Hussein"),
    ("عبدالله", "Abdullah"), ("عبد الله", "Abdullah"),
];

fn letter_in_latin(c: char) -> Option<&'static str> {
    Some(match c {
        'ا' | 'أ' | 'ع' | 'ة' | 'ى' => "a",
        'إ' => "i",
        'آ' => "aa",
        'ب' => "b",
        'ت' | 'ط' => "t",
        'ث' => "th",
        'ج' => "j",
        'ح' | 'ه' => "h",
        'خ' => "kh",
        'د' | 'ض' => "d",
        'ذ' => "dh",
        'ر' => "r",
        'ز' | 'ظ' => "z",
        'س' | 'ص' => "s",
        'ش' => "sh",
        'غ' => "gh",
        'ف' => "f",
        'ق' => "q",
        'ك' => "k",
        'ل' => "l",
        'م' => "m",
        'ن' => "n",
        'و' | 'ؤ' => "w",
        'ي' | 'ئ' => "y",
        'ء' => "",
        _ => return None,
    })
}

/// An Arabic-script name in pronounceable Latin letters, for English speech.
fn latin_name(name: &str) -> String {
    let clean = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let known = |word: &str| NAMES_IN_LATIN.iter().find(|(ar, _)| *ar == word).map(|(_, en)| en.to_string());
    if !clean.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c)) {
        return clean;
    }
    if let Some(name) = known(&clean) {
        return name;
    }
    clean
        .split(' ')
        .map(|word| {
            known(word).unwrap_or_else(|| {
                let out: String = word
                    .chars()
                    .map(|c| letter_in_latin(c).map(String::from).unwrap_or_else(|| if c.is_ascii() { c.to_string() } else { String::new() }))
                    .collect();
                let mut chars = out.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().chain(chars).collect(),
                    None => word.to_string(),
                }
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn name_for(identity: &Identity, language: &str) -> String {
    let order = if language == "en" {
        [&identity.user_name_en, &identity.user_name_ar, &identity.user_name]
    } else {
        [&identity.user_name_ar, &identity.user_name_en, &identity.user_name]
    };
    order.into_iter().find(|n| !n.is_empty()).cloned().unwrap_or_default()
}

/// What the voice says to be judged: the dialect's sample with the user's name in it.
fn sample_text(dialect: &Dialect, user_name: &str, persona: &str) -> String {
    let arabic = dialect.language == "ar";
    if persona == "jarvis" {
        if arabic {
            let greet = if user_name.is_empty() { "مساء الخير سيدي.".into() } else { format!("مساء الخير {user_name}.") };
            return format!("{greet} جميع الأنظمة تعمل بكفاءة تامة، وأنا في خدمتك.");
        }
        let name = latin_name(user_name);
        let greet = if name.is_empty() { "Good evening, sir.".into() } else { format!("Good evening, {name}.") };
        return format!("{greet} All systems are online and at your service.");
    }
    let pick = |table: &[(&str, &'static str)], key: &str| table.iter().find(|(k, _)| *k == key).map(|(_, t)| *t);
    let mut text = pick(&DIALECT_SAMPLES, &dialect.id)
        .or_else(|| pick(&SAMPLES, &dialect.family))
        .unwrap_or(SAMPLES[3].1)
        .to_string();
    if user_name.is_empty() {
        return text;
    }
    if arabic {
        if let Some(opener) = ["أهلين!", "أهلاً!", "هلا والله!", "مرحبًا!"].into_iter().find(|o| text.contains(o)) {
            let bare = opener.trim_end_matches('!');
            text = text.replacen(opener, &format!("{bare} {user_name}!"), 1);
        }
    } else {
        let name = latin_name(user_name);
        if !name.is_empty() {
            text = text.replacen("Hi there!", &format!("Hi {name}!"), 1);
        }
    }
    text
}

/// Say `text` (or the sample) with `identity` on the configured speakers.
async fn speak_sample(settings: &Settings, identity: &Identity, language: &str, text: Option<&str>) -> Result<String> {
    let speech = identity.speech(language);
    let text = text
        .map(String::from)
        .unwrap_or_else(|| sample_text(speech.dialect, &name_for(identity, language), &speech.persona.id));
    let tts = TtsEngine::new(settings.clone(), None);
    let clip = tts.synthesize(&text, Some(language), identity, "").await.map_err(|e| anyhow!("{e}"))?;
    let device = jarvis::voice::pipeline::voice_str(settings, "output_device");
    Player::new(&device).play(&clip.samples, clip.rate).await?;
    Ok(format!("{} · {}", clip.engine, clip.voice))
}

/// A line from the terminal; `default` when it is left empty.
fn ask(question: &str, default: &str) -> Result<String> {
    if default.is_empty() {
        eprint!("{question}: ");
    } else {
        eprint!("{question} [{default}]: ");
    }
    std::io::stderr().flush()?;
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer)? == 0 {
        bail!("cancelled");
    }
    let answer = answer.trim();
    Ok(if answer.is_empty() { default.to_string() } else { answer.to_string() })
}

/// A numbered choice; returns the chosen key.
fn pick(title: &str, options: &[(String, String)], default: &str) -> Result<String> {
    eprintln!("\n{title}");
    for (number, (key, label)) in options.iter().enumerate() {
        eprintln!("  {}. {label}{}", number + 1, if key == default { "  ●" } else { "" });
    }
    let fallback = options.iter().position(|(key, _)| key == default).unwrap_or(0);
    let answer = ask("اختر رقمًا / choose", &(fallback + 1).to_string())?;
    let index = answer.parse::<usize>().ok().filter(|n| (1..=options.len()).contains(n)).map_or(fallback, |n| n - 1);
    Ok(options[index].0.clone())
}

fn yes(question: &str) -> Result<bool> {
    Ok(matches!(ask(&format!("{question} (y/n)"), "y")?.to_lowercase().as_str(), "y" | "yes" | "نعم" | "ن"))
}

/// Your name and gender, then the assistant's dialects, voice, personality and name.
pub async fn setup(settings: &Settings) -> Result<()> {
    let store = ProfileStore::new(&settings.app.data_path());
    let profile = store.load();
    let current = identity::resolve(settings, &profile);
    let saved = |section: &str, key: &str| profile[section][key].as_str().unwrap_or("").to_string();
    eprintln!("إعداد Jarvis — Jarvis setup\n");

    let name_ar = ask("اسمك بالعربي (اختياري) / Arabic name", &saved("user", "name_ar"))?;
    let english_default = if name_ar.is_empty() { saved("user", "display_name") } else { String::new() };
    let name_en = ask("اسمك بالإنجليزي (اختياري) / English name", &or(saved("user", "name_en"), &english_default))?;
    let genders = [("male".to_string(), "ذكر / male".to_string()), ("female".into(), "أنثى / female".into())];
    let gender_now = if current.user_gender == "unset" { "male" } else { &current.user_gender };
    let gender = pick("جنسك (لتصريف الضمائر صح) / Your gender", &genders, gender_now)?;
    let choices = |language: &str| -> Vec<(String, String)> {
        dialects()
            .values()
            .filter(|d| d.language == language)
            .map(|d| (d.id.clone(), format!("{} — {}", d.label_native, d.label)))
            .collect()
    };
    let dialect_ar = pick("لهجة المساعد بالعربي / Arabic dialect", &choices("ar"), &current.ar.dialect.id)?;
    let dialect_en = pick("لهجة المساعد بالإنجليزي / English accent", &choices("en"), &current.en.dialect.id)?;
    store.update(&[
        ("user.name_ar", json!(name_ar)),
        ("user.name_en", json!(name_en)),
        ("user.display_name", json!(or(name_ar.clone(), &name_en))),
        ("user.gender", json!(gender)),
        // Choosing voices means the custom mode: J.A.R.V.I.S. mode would ignore them.
        ("assistant.voice_mode", json!("custom")),
        ("assistant.dialect_ar", json!(dialect_ar)),
        ("assistant.dialect_en", json!(dialect_en)),
    ])?;

    let dialect = find_dialect(&dialect_ar).ok_or_else(|| anyhow!("unknown dialect {dialect_ar}"))?;
    let voices: Vec<(String, String)> = dialect
        .voices
        .iter()
        .map(|v| {
            let who = if v.gender == "female" { "امرأة" } else { "رجل" };
            (v.id.clone(), format!("{who} {}", v.id.rsplit('.').next().unwrap_or("")))
        })
        .collect();
    loop {
        let default = if current.ar.dialect.id == dialect.id { current.ar.voice.id.clone() } else { dialect.voices[0].id.clone() };
        let voice = pick("صوت المساعد / Assistant voice", &voices, &default)?;
        store.update(&[("assistant.voice_ar", json!(voice))])?;
        if !yes("تسمع عيّنة؟ / Hear a sample?")? {
            break;
        }
        let chosen = identity::resolve(settings, &store.load());
        if let Err(e) = speak_sample(settings, &chosen, "ar", None).await {
            eprintln!("sample failed: {e}");
        }
        if yes("تعتمد هذا الصوت؟ / Keep it?")? {
            break;
        }
    }

    let mut characters = vec![(String::new(), "حسب الصوت / follow the voice".to_string())];
    characters.extend(personas().values().map(|p| (p.id.clone(), format!("{} — {}", p.label_native, p.shown_label()))));
    let persona = pick("الشخصية / Personality", &characters, &saved("assistant", "persona"))?;
    let assistant_name = ask("اسم المساعد / Assistant name", &or(saved("assistant", "name"), &settings.app.name))?;
    store.update(&[("assistant.persona", json!(persona)), ("assistant.name", json!(assistant_name))])?;

    let done = identity::resolve(settings, &store.load());
    let user = if done.user_name.is_empty() { "—" } else { &done.user_name };
    println!("\n✓ {user} ({}) · {} · {} · {}", done.user_gender, done.ar.dialect.label_native, done.ar.voice.id, done.ar.persona.label_native);
    if !has_elevenlabs_voices(settings) {
        println!("ElevenLabs voice ids are not set yet: Jarvis uses the edge voice. `jarvis voices --search` lists human-sounding ones.");
    }
    Ok(())
}

fn or(value: String, fallback: &str) -> String {
    if value.is_empty() { fallback.to_string() } else { value }
}

fn elevenlabs_voices(settings: &Settings) -> Option<&toml::Table> {
    settings.raw.get("voice")?.get("elevenlabs_voices")?.as_table()
}

fn has_elevenlabs_voices(settings: &Settings) -> bool {
    elevenlabs_voices(settings).is_some_and(|t| !t.is_empty())
}

pub struct VoicesArgs<'a> {
    pub elevenlabs: bool,
    pub search: bool,
    pub language: &'a str,
    pub gender: &'a str,
    pub accent: &'a str,
}

/// Jarvis's voices with their ElevenLabs mapping, or the ElevenLabs voices to map to them.
pub async fn voices(settings: &Settings, args: VoicesArgs<'_>) -> Result<()> {
    if !args.elevenlabs && !args.search {
        let mapping = elevenlabs_voices(settings);
        println!("{:<16} {:<14} {:<7} {:<28} ElevenLabs id", "voice id", "dialect", "gender", "edge voice");
        for dialect in dialects().values() {
            for option in &dialect.voices {
                let eleven = mapping.and_then(|m| m.get(&option.id)).and_then(|v| v.as_str()).unwrap_or("—");
                println!("{:<16} {:<14} {:<7} {:<28} {eleven}", option.id, dialect.label_native, option.gender, option.edge_voice);
            }
        }
        println!("\nMap a voice in jarvis.toml: [voice.elevenlabs_voices] \"lebanese.f1\" = \"<voice id>\"");
        return Ok(());
    }
    let key = std::env::var("ELEVENLABS_API_KEY").ok().filter(|k| !k.trim().is_empty()).ok_or_else(|| anyhow!("ELEVENLABS_API_KEY is not set"))?;
    let client = reqwest::Client::new();
    let request = if args.search {
        let filters = [("page_size", "50"), ("language", args.language), ("gender", args.gender), ("accent", args.accent)];
        let filters: Vec<_> = filters.into_iter().filter(|(_, v)| !v.is_empty()).collect();
        client.get("https://api.elevenlabs.io/v1/shared-voices").query(&filters)
    } else {
        client.get("https://api.elevenlabs.io/v1/voices")
    };
    let data: Value = request.header("xi-api-key", key).timeout(Duration::from_secs(30)).send().await?.error_for_status()?.json().await?;
    println!("ElevenLabs voices {}", if args.search { "(library)" } else { "(your account)" });
    for item in data["voices"].as_array().into_iter().flatten() {
        let field = |key: &str| -> String {
            let value = &item[key];
            let value = if value.as_str().is_some_and(|v| !v.is_empty()) { value } else { &item["labels"][key] };
            value.as_str().unwrap_or("").to_string()
        };
        let description: String = field("description").chars().take(80).collect();
        println!("{:<22} {:<24} {:<7} {:<14} {:<6} {description}", field("voice_id"), field("name"), field("gender"), field("accent"), field("language"));
    }
    if args.search {
        println!("Library voices must be added to your ElevenLabs account (Voice Library → Add) before their id works for speech.");
    }
    Ok(())
}

/// Speak a sample with another dialect, voice or engine; the saved choice stays as it is.
pub async fn tts_test(settings: &Settings, dialect: Option<&str>, voice: Option<&str>, engine: Option<&str>, text: Option<&str>) -> Result<()> {
    let mut profile = ProfileStore::new(&settings.app.data_path()).load();
    let mut language = "ar";
    if let Some(id) = dialect {
        let chosen = find_dialect(id).ok_or_else(|| anyhow!("unknown dialect {id:?}; see `jarvis voices`"))?;
        language = if chosen.language == "en" { "en" } else { "ar" };
        profile["assistant"][format!("dialect_{language}")] = json!(chosen.id);
        profile["assistant"][format!("voice_{language}")] = json!(chosen.voices[0].id);
    }
    if let Some(id) = voice {
        let option = find_voice(id).ok_or_else(|| anyhow!("unknown voice {id:?}; see `jarvis voices`"))?;
        language = if option.id.starts_with("en-") { "en" } else { "ar" };
        profile["assistant"][format!("voice_{language}")] = json!(option.id);
        profile["assistant"][format!("dialect_{language}")] = json!(option.id.rsplit_once('.').map_or("", |(d, _)| d));
    }
    if dialect.is_some() || voice.is_some() {
        profile["assistant"]["voice_mode"] = json!("custom");
    }
    if let Some(engine) = engine {
        if !identity::RUST_ENGINES.contains(&engine) {
            bail!("engine: {}", identity::RUST_ENGINES.join(", "));
        }
        profile["assistant"]["tts_engine"] = json!(engine);
    }
    let chosen = identity::resolve(settings, &profile);
    let speech = chosen.speech(language);
    println!("speaking: {} · {} ({}) · engine {}", speech.dialect.label, speech.voice.id, speech.voice.gender, chosen.tts_engine);
    let used = speak_sample(settings, &chosen, language, text).await?;
    println!("spoken by {used}");
    Ok(())
}

/// One spoken question without the wake word. With a running Jarvis (or `remote`), that
/// Jarvis listens; otherwise this program does.
pub async fn ptt(settings: Settings, model: Option<String>, remote: bool) -> Result<()> {
    if let Some(server) = jarvis::server::running(&settings.app.data_path()) {
        let reply: Value = reqwest::Client::new()
            .post(format!("{}/api/voice/ptt", server.url))
            .bearer_auth(&server.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        println!("{}", if reply["active"] == true { "the voice loop is already listening" } else { "listening (on the running Jarvis)…" });
        return Ok(());
    }
    if remote {
        bail!("Jarvis is not running: start it with `jarvis serve`");
    }
    let runtime = Runtime::new(settings).await?;
    if let Some(model) = model {
        runtime.assistant.set_model(&model).await.map_err(|e| anyhow!(e.message))?;
    }
    let mut events = runtime.bus.subscribe();
    let voice = runtime.voice();
    println!("Listening — speak.");
    let turn = voice.push_to_talk();
    tokio::pin!(turn);
    let outcome = loop {
        tokio::select! {
            done = &mut turn => break done,
            Ok(event) = events.recv() => match event["type"].as_str().unwrap_or("") {
                "user_text" => println!("You › {}", event["text"].as_str().unwrap_or("")),
                "assistant_done" => println!("Jarvis › {}", event["text"].as_str().unwrap_or("")),
                "error" => eprintln!("! {}", event["message"].as_str().unwrap_or("")),
                _ => {}
            },
        }
    };
    runtime.close().await;
    outcome
}

/// About `seconds` of the microphone, 16 kHz mono.
async fn record(settings: &Settings, seconds: f64) -> Result<Vec<i16>> {
    let mut mic = Mic::start(&jarvis::voice::pipeline::voice_str(settings, "input_device"))?;
    let deadline = Instant::now() + Duration::from_secs_f64(seconds);
    let mut audio = vec![];
    while let Ok(Some(frame)) = tokio::time::timeout_at(deadline.into(), mic.frames.recv()).await {
        audio.extend(frame);
    }
    mic.stop().await;
    Ok(audio)
}

/// Record five sentences so Jarvis knows your voice (others get only time and weather).
pub async fn voice_enroll(settings: &Settings, seconds: f64) -> Result<()> {
    let ids = Arc::new(SpeakerId::from_settings(settings));
    if !ids.model_path.is_file() {
        println!("The speaker model (about 25 MB) is downloaded once from:\n{}", jarvis::voice::speaker::MODEL_URL);
        if !super::confirm("Download it?")? {
            std::process::exit(1);
        }
        println!("downloading…");
    }
    println!("model sha256: {}", ids.download().await.map_err(|e| anyhow!(e))?);
    let mut recordings = vec![];
    for (number, sentence) in ENROLL_PROMPTS_AR.iter().enumerate() {
        ask(&format!("{}/{} — press Enter, then read aloud", number + 1, ENROLL_PROMPTS_AR.len()), "")?;
        println!("  «{sentence}»");
        recordings.push(record(settings, seconds).await?);
    }
    let enrolled = ids.clone();
    let data = tokio::task::spawn_blocking(move || enrolled.enroll(&recordings)).await?.map_err(|e| anyhow!(e))?;
    println!(
        "voiceprint saved ({} sentences; your own sentences score {}–{}).\nTurn it on with [voice] speaker_id = true, then try `jarvis voice-verify`.",
        data["sentences"], data["self_min"], data["self_mean"]
    );
    if data["self_min"].as_f64().unwrap_or(0.0) < ids.known as f64 {
        println!(
            "Some of your sentences scored below speaker_known ({}). Record again somewhere quieter, or lower [voice] speaker_known a little.",
            ids.known
        );
    }
    Ok(())
}

/// Say something and see whether Jarvis takes it for your voice; or delete the voiceprint.
pub async fn voice_verify(settings: &Settings, seconds: f64, forget: bool) -> Result<()> {
    let ids = Arc::new(SpeakerId::from_settings(settings));
    if forget {
        println!("{}", if ids.forget() { "voiceprint deleted" } else { "there was no voiceprint" });
        return Ok(());
    }
    let problem = ids.problem();
    if !problem.is_empty() {
        bail!(problem);
    }
    println!("speak for {seconds} seconds…");
    let audio = record(settings, seconds).await?;
    let checking = ids.clone();
    let verdict = tokio::task::spawn_blocking(move || checking.check(&audio)).await?.map_err(|e| anyhow!(e))?;
    println!(
        "{} (score {:.2}; known ≥ {}, someone else < {})",
        verdict.level.as_str(),
        verdict.score,
        ids.known,
        ids.unsure
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_names_are_spelled_for_english_speech() {
        assert_eq!(latin_name("أحمد"), "Ahmed");
        assert_eq!(latin_name("عبد الله"), "Abdullah");
        assert_eq!(latin_name("تامر"), "Tamr");
        assert_eq!(latin_name("Tony"), "Tony");
    }

    #[test]
    fn samples_greet_the_user_in_the_dialect() {
        let syrian = find_dialect("syrian").unwrap();
        assert!(sample_text(syrian, "سارة", "").starts_with("أهلين سارة!"));
        assert!(sample_text(syrian, "", "").contains("هلأ"));
        let english = find_dialect("en-US").unwrap();
        assert!(sample_text(english, "أحمد", "").starts_with("Hi Ahmed!"));
        assert_eq!(sample_text(english, "", "jarvis"), "Good evening, sir. All systems are online and at your service.");
    }
}
