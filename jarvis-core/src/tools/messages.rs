//! Writing to other people: the chat opens with the message already in it, and the user
//! presses send. Jarvis never sends to anyone else by itself: a message to the wrong
//! person cannot be taken back.

use std::time::Duration;

use serde_json::{json, Value};

use super::exec::detach;
use super::system::cmd;
use super::{arg_str, schema, Registry, Tool};
use crate::life::proactive::active_window;
use crate::permissions::Risk;

const LONGEST: usize = 4000;

/// Digits of an international number: +962 7…, 00962 7… → 9627…
fn phone(raw: &str) -> Result<String, String> {
    let latin: String = raw.chars().map(|c| match c {
        '٠'..='٩' => char::from_digit(c as u32 - '٠' as u32, 10).unwrap_or(c),
        other => other,
    }).collect();
    if latin.chars().any(char::is_alphabetic) {
        return Err(format!("{raw:?} is a name: WhatsApp needs the phone number (ask the user, or recall it)"));
    }
    let digits: String = latin.chars().filter(char::is_ascii_digit).collect();
    let international = latin.trim().starts_with('+') || digits.starts_with("00");
    let digits = digits.trim_start_matches('0').to_string();
    if !international || !(8..=15).contains(&digits.len()) {
        return Err("the number needs its country code, like +9627…".into());
    }
    Ok(digits)
}

/// The address that opens the chat (or the mail) with the text in it.
fn draft(app: &str, to: &str, text: &str, subject: &str) -> Result<String, String> {
    let to = to.trim();
    let url = match app {
        "whatsapp" => reqwest::Url::parse_with_params(&format!("https://wa.me/{}", phone(to)?), [("text", text)]),
        "telegram" => {
            let name = to.trim_start_matches('@');
            if !(4..=32).contains(&name.len()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err("Telegram needs the person's @username".into());
            }
            reqwest::Url::parse_with_params(&format!("https://t.me/{name}"), [("text", text)])
        }
        "email" => {
            let fine = |c: char| c.is_ascii_alphanumeric() || "@._+-".contains(c);
            if to.matches('@').count() != 1 || !to.chars().all(fine) {
                return Err("an e-mail needs the person's address".into());
            }
            let encode = super::web::percent_encode;
            return Ok(format!("mailto:{to}?subject={}&body={}", encode(subject), encode(text)));
        }
        _ => return Err("app must be whatsapp, telegram, discord or email".into()),
    };
    url.map(String::from).map_err(|e| e.to_string())
}

/// Discord has no such address: its quick switcher finds the person and the text is typed.
/// Each step first makes sure Discord still has the keyboard.
async fn discord(to: &str, text: &str) -> Result<String, String> {
    let in_front = || async { active_window().await.wm_class.to_lowercase().contains("discord") };
    let _ = cmd(&["wmctrl", "-x", "-a", "discord"], 8, None).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let steps: [&[&str]; 4] = [
        &["xdotool", "key", "--clearmodifiers", "ctrl+k"],
        &["xdotool", "type", "--clearmodifiers", "--delay", "20", to],
        &["xdotool", "key", "--clearmodifiers", "Return"],
        &["xdotool", "type", "--clearmodifiers", "--delay", "12", text],
    ];
    for step in steps {
        if !in_front().await {
            return Err("Discord is not in front: open it first (open_app), then try again".into());
        }
        let out = cmd(step, 60, None).await;
        if out.code != 0 {
            return Err(out.stderr);
        }
        tokio::time::sleep(Duration::from_millis(900)).await;
    }
    Ok(format!("the message is typed in Discord's chat for {to:?}. Tell the user to check that it is the right person and press Enter: it is NOT sent yet"))
}

async fn write(args: Value) -> Result<String, String> {
    let (app, to, text) = (arg_str(&args, "app"), arg_str(&args, "to"), arg_str(&args, "text"));
    let text = text.trim();
    if text.is_empty() || to.trim().is_empty() {
        return Err("to and text are required".into());
    }
    if text.chars().count() > LONGEST {
        return Err(format!("the message is too long (over {LONGEST} characters)"));
    }
    if app == "discord" {
        // A line break would send the message.
        let line = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        return discord(&line(&to), &line(text)).await;
    }
    let url = draft(&app, &to, text, &arg_str(&args, "subject"))?;
    detach(&["xdg-open".into(), url]).map_err(|e| e.to_string())?;
    Ok(format!("{app} is opening with the message written for {}. Tell the user to check it and press send: it is NOT sent yet", to.trim()))
}

pub fn register(registry: &mut Registry) {
    registry.add(
        Tool::new("message_person", "Write a message to another person on WhatsApp (phone number with country code), Telegram (@username), \
            Discord (name) or by e-mail (address). It opens the chat with the text ready; the user presses send. To reach the user \
            themselves use telegram_send.",
            schema(json!({
                "app": {"type": "string", "enum": ["whatsapp", "telegram", "discord", "email"]},
                "to": {"type": "string"},
                "text": {"type": "string"},
                "subject": {"type": "string", "description": "e-mail only"}}), &["app", "to", "text"]),
            Risk::Write, write)
            .with_summary(|a| format!("كتابة رسالة إلى {} على {}: {}", arg_str(a, "to"), arg_str(a, "app"), arg_str(a, "text").chars().take(200).collect::<String>()))
            .tags(&["connector"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_need_a_country_code() {
        assert_eq!(phone("+962 79-000 0000").unwrap(), "962790000000");
        assert_eq!(phone("00٩٦٢790000000").unwrap(), "962790000000");
        assert!(phone("0790000000").is_err() && phone("أحمد").is_err() && phone("+12").is_err());
    }

    #[test]
    fn drafts_carry_the_text_safely() {
        assert_eq!(draft("whatsapp", "+962790000000", "أهلا & سهلا", "").unwrap(),
            "https://wa.me/962790000000?text=%D8%A3%D9%87%D9%84%D8%A7+%26+%D8%B3%D9%87%D9%84%D8%A7");
        assert_eq!(draft("telegram", "@some_one", "hi", "").unwrap(), "https://t.me/some_one?text=hi");
        assert!(draft("telegram", "a/b?x", "hi", "").is_err());
        assert_eq!(draft("email", "a@example.com", "one two", "Hi & bye").unwrap(), "mailto:a@example.com?subject=Hi%20%26%20bye&body=one%20two");
        assert!(draft("email", "a@example.com?cc=b@example.com", "x", "").is_err());
    }
}
