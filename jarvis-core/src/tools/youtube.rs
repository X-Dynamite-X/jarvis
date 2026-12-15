//! A YouTube video read instead of watched: its captions through `yt-dlp`, summed up by the
//! active model (`video_summary`).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::exec::{run, which};
use super::{arg_str, schema, Registry, Tool};
use crate::permissions::Risk;
use crate::quick::QuickModel;

/// The address of one video, rebuilt from its id: nothing else reaches yt-dlp.
pub fn video_url(raw: &str) -> Result<String, String> {
    let wrong = || "give the address of one YouTube video".to_string();
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| wrong())?;
    let host = url.host_str().unwrap_or("").trim_start_matches("www.").trim_start_matches("m.").trim_start_matches("music.").to_string();
    let mut path = url.path_segments().into_iter().flatten();
    let id = match host.as_str() {
        "youtu.be" => path.next().map(str::to_string),
        "youtube.com" | "youtube-nocookie.com" => match path.next() {
            Some("watch") => url.query_pairs().find(|(k, _)| k == "v").map(|(_, v)| v.into_owned()),
            Some("shorts" | "live" | "embed") => path.next().map(str::to_string),
            _ => None,
        },
        _ => None,
    };
    let id = id.filter(|id| id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))).ok_or_else(wrong)?;
    Ok(format!("https://www.youtube.com/watch?v={id}"))
}

/// The captions to read: written by people before automatic ones, the video's own language
/// before any translation. (language, automatic)
fn choose_captions(info: &Value) -> Option<(String, bool)> {
    let spoken = info["language"].as_str().unwrap_or("");
    let listed = |key: &str| -> Vec<String> {
        info[key].as_object().into_iter().flatten().map(|(lang, _)| lang.clone()).filter(|lang| lang != "live_chat").collect()
    };
    let own = |langs: &[String]| {
        let same = |l: &&String| !spoken.is_empty() && l.split('-').next() == spoken.split('-').next();
        langs.iter().find(|l| l.ends_with("-orig")).or_else(|| langs.iter().find(same)).cloned()
    };
    let (written, automatic) = (listed("subtitles"), listed("automatic_captions"));
    let preferred = |langs: &[String]| ["ar", "en"].iter().find_map(|p| langs.iter().find(|l| l.split('-').next() == Some(p))).or(langs.first()).cloned();
    own(&written).map(|l| (l, false))
        .or_else(|| own(&automatic).map(|l| (l, true)))
        .or_else(|| preferred(&written).map(|l| (l, false)))
        .or_else(|| preferred(&automatic).map(|l| (l, true)))
}

fn clock(seconds: u64) -> String {
    if seconds >= 3600 { format!("{}:{:02}:{:02}", seconds / 3600, seconds % 3600 / 60, seconds % 60) } else { format!("{}:{:02}", seconds / 60, seconds % 60) }
}

/// YouTube's json3 captions as text, with the time about once a minute.
fn captions_text(data: &Value) -> String {
    let mut out = String::new();
    let mut marked = None;
    for event in data["events"].as_array().into_iter().flatten() {
        let said: String = event["segs"].as_array().into_iter().flatten().filter_map(|s| s["utf8"].as_str()).collect();
        let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
        if said.is_empty() {
            continue;
        }
        let minute = event["tStartMs"].as_u64().unwrap_or(0) / 60_000;
        if marked != Some(minute) {
            marked = Some(minute);
            out.push_str(&format!("\n[{}] ", clock(minute * 60)));
        }
        out.push_str(&said);
        out.push(' ');
    }
    out.trim().to_string()
}

async fn yt_dlp(args: &[&str], folder: &Path) -> Result<String, String> {
    if which("yt-dlp").is_none() {
        return Err("yt-dlp is not installed (pipx install yt-dlp)".into());
    }
    let argv: Vec<String> = ["yt-dlp", "--ignore-config", "--no-playlist", "--no-warnings", "--skip-download"].iter().chain(args).map(|s| s.to_string()).collect();
    let out = run(&argv, Duration::from_secs(120), Some(folder), None, None).await;
    if out.code == 0 {
        return Ok(out.stdout);
    }
    if out.stderr.contains("not a bot") {
        return Err("YouTube refuses this connection (it asks for proof of not being a bot). That is usual through a VPN: turn it off and try again".into());
    }
    let why = out.stderr.lines().rev().find(|l| l.starts_with("ERROR")).unwrap_or(&out.stderr).chars().take(300).collect::<String>();
    Err(format!("{why} (if YouTube changed something, update yt-dlp)"))
}

async fn summary(model: Arc<QuickModel>, args: Value) -> Result<String, String> {
    let url = video_url(&arg_str(&args, "url"))?;
    let folder = tempfile::tempdir().map_err(|e| e.to_string())?;
    let info: Value = serde_json::from_str(&yt_dlp(&["--dump-single-json", "--", &url], folder.path()).await?).map_err(|e| format!("yt-dlp: {e}"))?;
    let title = info["title"].as_str().unwrap_or("");
    let head = format!("{title}\n{} · {}\n{url}", info["channel"].as_str().unwrap_or(""), clock(info["duration"].as_f64().unwrap_or(0.0) as u64));
    let Some((language, automatic)) = choose_captions(&info) else {
        let about: String = info["description"].as_str().unwrap_or("").chars().take(1500).collect();
        return Ok(format!("{head}\n\nThis video has no captions, so what is said in it is unknown. Its description:\n{about}"));
    };
    let kind = if automatic { "--write-auto-subs" } else { "--write-subs" };
    yt_dlp(&[kind, "--sub-langs", &language, "--sub-format", "json3", "-o", "captions", "--", &url], folder.path()).await?;
    let file = std::fs::read_dir(folder.path()).map_err(|e| e.to_string())?.flatten().map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "json3")).ok_or("YouTube gave no captions")?;
    let data: Value = serde_json::from_str(&std::fs::read_to_string(file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let text = captions_text(&data);
    if text.is_empty() {
        return Err("the captions are empty".into());
    }
    let question = arg_str(&args, "question").trim().to_string();
    let language = match arg_str(&args, "language").trim() { "" => "Arabic".to_string(), l => l.to_string() };
    let task = if question.is_empty() {
        format!("These are the captions of the video \"{title}\", with times. In {language}, say in two sentences what it is about, then list its \
            main points with the time of each as [m:ss], then what to take away from it. Only what the captions say: add no name, place or fact \
            from elsewhere.")
    } else {
        format!("These are the captions of the video \"{title}\", with times. Answer in {language}, from the captions only, with the times that support it: {question}")
    };
    let answer = model.condense(&text, &task, 1200).await?;
    Ok(format!("{head}\n\n{answer}"))
}

pub fn register(registry: &mut Registry, model: Arc<QuickModel>) {
    registry.add(
        Tool::new("video_summary", "Summarise a YouTube video from its captions, or answer a question about what is said in it (with times).",
            schema(json!({
                "url": {"type": "string"},
                "question": {"type": "string", "description": "optional: what to find out; default: a summary"},
                "language": {"type": "string", "description": "of the answer; default Arabic"}}), &["url"]),
            Risk::Read,
            move |a| summary(model.clone(), a))
            .untrusted()
            .timeout(Some(Duration::from_secs(900)))
            .tags(&["web"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_video_only() {
        for url in ["https://youtu.be/dQw4w9WgXcQ?t=3", "https://www.youtube.com/watch?list=x&v=dQw4w9WgXcQ", "https://m.youtube.com/shorts/dQw4w9WgXcQ"] {
            assert_eq!(video_url(url).unwrap(), "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        }
        for url in ["https://evil.com/watch?v=dQw4w9WgXcQ", "https://www.youtube.com/playlist?list=x", "--exec=id", "https://youtu.be/short"] {
            assert!(video_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn the_spoken_language_comes_first() {
        let info = json!({"language": "ar", "subtitles": {"live_chat": [], "fr": []}, "automatic_captions": {"en": [], "ar-orig": []}});
        assert_eq!(choose_captions(&info), Some(("ar-orig".into(), true)));
        let info = json!({"language": "en-US", "subtitles": {"en": [], "fr": []}, "automatic_captions": {"en-orig": []}});
        assert_eq!(choose_captions(&info), Some(("en".into(), false)));
        assert_eq!(choose_captions(&json!({"subtitles": {"live_chat": []}})), None);
    }

    #[test]
    fn captions_carry_the_time_once_a_minute() {
        let data = json!({"events": [{"tStartMs": 0}, {"tStartMs": 1000, "segs": [{"utf8": "hello\n"}, {"utf8": "there"}]},
            {"tStartMs": 2000, "segs": [{"utf8": "\n"}]}, {"tStartMs": 30000, "segs": [{"utf8": "more"}]}, {"tStartMs": 3_660_000u64, "segs": [{"utf8": "end"}]}]});
        assert_eq!(captions_text(&data), "[0:00] hello there more \n[1:01:00] end");
    }
}
