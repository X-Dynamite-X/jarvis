//! Google sign-in for a desktop app: PKCE and a one-shot server on 127.0.0.1.
//! The user signs in on Google's own page; Jarvis never sees the password.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::Rng;
use sha2::{Digest, Sha256};

pub const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";

fn random_text(bytes: usize) -> String {
    let raw: Vec<u8> = (0..bytes).map(|_| rand::rng().random()).collect();
    URL_SAFE_NO_PAD.encode(raw)
}

/// What one sign-in attempt keeps secret: the PKCE verifier and the state.
pub struct Attempt {
    pub verifier: String,
    pub state: String,
}

impl Attempt {
    pub fn new() -> Self {
        Self { verifier: random_text(64), state: random_text(24) }
    }

    fn challenge(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()))
    }

    /// Google's sign-in page for this attempt.
    pub fn url(&self, client_id: &str, redirect: &str, scope: &str) -> String {
        let challenge = self.challenge();
        let query = [
            ("client_id", client_id),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("scope", scope),
            ("state", &self.state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("access_type", "offline"),
            ("prompt", "consent"),
        ];
        reqwest::Url::parse_with_params(AUTH_URL, query).map(String::from).unwrap_or_default()
    }

    /// What a request to the loopback server says about this attempt.
    pub fn read_callback(&self, request_line: &str) -> Callback {
        let target = request_line.strip_prefix("GET ").and_then(|rest| rest.split(' ').next()).unwrap_or("");
        let Ok(url) = reqwest::Url::parse(&format!("http://127.0.0.1{target}")) else {
            return Callback::Other;
        };
        let value = |key: &str| url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned()).unwrap_or_default();
        let ours = url.path() == "/" && same(&value("state"), &self.state);
        match (ours, value("code")) {
            (true, code) if !code.is_empty() => Callback::Code(code),
            (true, _) => Callback::Refused,
            _ => Callback::Other,
        }
    }
}

impl Default for Attempt {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Callback {
    /// Signed in: the code to exchange for tokens.
    Code(String),
    /// The user cancelled on Google's page.
    Refused,
    /// Anything else (a favicon request, a stranger): ignored.
    Other,
}

/// The page the browser shows after the redirect.
pub fn reply_page(done: bool) -> Vec<u8> {
    let text = if done { "تم. يمكنك إغلاق هذه الصفحة / Done, close this page." } else { "—" };
    let body = format!("<!doctype html><meta charset=utf-8><p>{text}</p>");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// Constant-time comparison.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_and_callback() {
        let attempt = Attempt::new();
        assert_eq!(attempt.verifier.len(), 86);
        let url = attempt.url("id", "http://127.0.0.1:5000/", "scope-x");
        assert!(url.starts_with(AUTH_URL) && url.contains("code_challenge_method=S256") && url.contains("scope=scope-x"));
        assert!(!url.contains(&attempt.verifier));

        let line = |q: &str| format!("GET /?{q} HTTP/1.1");
        let state = &attempt.state;
        assert_eq!(attempt.read_callback(&line(&format!("state={state}&code=abc"))), Callback::Code("abc".into()));
        assert_eq!(attempt.read_callback(&line(&format!("state={state}&error=access_denied"))), Callback::Refused);
        assert_eq!(attempt.read_callback(&line("state=wrong&code=abc")), Callback::Other);
        assert_eq!(attempt.read_callback("GET /favicon.ico HTTP/1.1"), Callback::Other);
        assert_eq!(attempt.read_callback("POST / HTTP/1.1"), Callback::Other);
    }
}
