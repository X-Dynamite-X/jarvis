//! A Google service behind its own sign-in (Gmail, Calendar): its own scope and its
//! own keyring entry, so each can be connected or removed alone.
//!
//! The client id and secret come from `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET`. The
//! refresh token lives only in the system keyring; without one, connecting is refused
//! rather than writing the token to a file.

pub mod oauth;
pub mod vault;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use oauth::{Attempt, Callback};
use vault::TokenVault;

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// An access token is renewed this long before Google says it ends.
const EXPIRY_MARGIN: u64 = 60;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct GoogleError {
    pub message: String,
    /// Google could not be reached or answered with an error (not something to fix here).
    pub upstream: bool,
}

impl GoogleError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), upstream: false }
    }

    fn upstream(message: impl Into<String>) -> Self {
        Self { message: message.into(), upstream: true }
    }

    fn keyring(error: secret_service::Error) -> Self {
        Self::new(format!("keyring: {error}"))
    }

    fn http(label: &str, error: reqwest::Error) -> Self {
        let kind = if error.is_timeout() { "timed out" } else if error.is_connect() { "cannot connect" } else { "request failed" };
        Self::upstream(format!("{label}: {kind}"))
    }
}

/// What tells one Google service from another.
pub struct Spec {
    pub label: &'static str,
    pub api: &'static str,
    pub scope: &'static str,
    /// The keyring entry's service name.
    pub keyring: &'static str,
}

struct AccessToken {
    token: String,
    until: Instant,
}

#[derive(Default)]
struct SignIn {
    connecting: bool,
    error: String,
    task: Option<tokio::task::JoinHandle<()>>,
}

pub struct GoogleService {
    spec: Spec,
    vault: TokenVault,
    http: reqwest::Client,
    access: tokio::sync::Mutex<Option<AccessToken>>,
    sign_in: Mutex<SignIn>,
}

/// The OAuth client from `.env`; nothing is sent to Google without it.
fn client_credentials() -> Result<(String, String), GoogleError> {
    let read = |name: &str| std::env::var(name).unwrap_or_default().trim().to_string();
    let (id, secret) = (read("GOOGLE_CLIENT_ID"), read("GOOGLE_CLIENT_SECRET"));
    if id.is_empty() {
        return Err(GoogleError::new("set GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET in .env first"));
    }
    Ok((id, secret))
}

impl GoogleService {
    pub fn new(spec: Spec) -> Arc<Self> {
        let http = reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build().unwrap_or_default();
        Arc::new(Self {
            vault: TokenVault::new(spec.keyring),
            spec,
            http,
            access: tokio::sync::Mutex::new(None),
            sign_in: Mutex::default(),
        })
    }

    pub fn label(&self) -> &'static str {
        self.spec.label
    }

    /// `{configured, connected, connecting, error}`, as the dashboard shows it.
    pub async fn status(&self) -> Value {
        let configured = client_credentials().is_ok();
        let (connected, keyring_error) = if configured {
            match self.vault.get().await {
                Ok(token) => (!token.is_empty(), None),
                // A locked keyring is a state, not a crash.
                Err(e) => (false, Some(e.message)),
            }
        } else {
            (false, None)
        };
        let sign_in = self.sign_in.lock().unwrap();
        let error = keyring_error.unwrap_or_else(|| sign_in.error.clone());
        json!({"configured": configured, "connected": connected, "connecting": sign_in.connecting, "error": error})
    }

    // ------------------------------------------------------------------ sign in

    /// Start the one-shot loopback server; returns Google's sign-in address.
    pub async fn connect(self: &Arc<Self>) -> Result<String, GoogleError> {
        let (client_id, _) = client_credentials()?;
        self.vault.get().await?; // fail early when there is no keyring
        self.cancel();
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| GoogleError::new(e.to_string()))?;
        let port = listener.local_addr().map_err(|e| GoogleError::new(e.to_string()))?.port();
        let redirect = format!("http://127.0.0.1:{port}/");
        let attempt = Attempt::new();
        let url = attempt.url(&client_id, &redirect, self.spec.scope);
        let me = self.clone();
        let task = tokio::spawn(async move {
            let outcome = match tokio::time::timeout(SIGN_IN_TIMEOUT, wait_for_code(&listener, &attempt)).await {
                Ok(Ok(code)) => me.finish(&code, &attempt.verifier, &redirect).await,
                Ok(Err(e)) => Err(e),
                Err(_) => Err(GoogleError::new("sign-in was not finished in time")),
            };
            let mut sign_in = me.sign_in.lock().unwrap();
            sign_in.connecting = false;
            sign_in.error = outcome.err().map(|e| e.message.chars().take(200).collect()).unwrap_or_default();
        });
        *self.sign_in.lock().unwrap() = SignIn { connecting: true, error: String::new(), task: Some(task) };
        Ok(url)
    }

    async fn finish(&self, code: &str, verifier: &str, redirect: &str) -> Result<(), GoogleError> {
        let data = self
            .token(&[("grant_type", "authorization_code"), ("code", code), ("code_verifier", verifier), ("redirect_uri", redirect)])
            .await?;
        let refresh = data["refresh_token"].as_str().filter(|t| !t.is_empty()).ok_or(GoogleError::new("Google gave no refresh token"))?;
        self.vault.set(refresh).await
    }

    /// Stop a sign-in that is waiting.
    pub fn cancel(&self) {
        let mut sign_in = self.sign_in.lock().unwrap();
        if let Some(task) = sign_in.task.take() {
            task.abort();
        }
        sign_in.connecting = false;
    }

    pub async fn disconnect(&self) -> Result<(), GoogleError> {
        self.cancel();
        let token = self.vault.get().await?;
        *self.access.lock().await = None;
        self.vault.clear().await?;
        if !token.is_empty() {
            let _ = self.http.post(REVOKE_URL).form(&[("token", token)]).send().await;
        }
        Ok(())
    }

    // ------------------------------------------------------------------ calls

    async fn token(&self, fields: &[(&str, &str)]) -> Result<Value, GoogleError> {
        let (client_id, secret) = client_credentials()?;
        let mut form: Vec<(&str, &str)> = vec![("client_id", &client_id), ("client_secret", &secret)];
        form.extend_from_slice(fields);
        let response = self.http.post(TOKEN_URL).form(&form).send().await.map_err(|e| GoogleError::http("Google sign-in", e))?;
        let status = response.status();
        let data: Value = response.json().await.unwrap_or_default();
        if !status.is_success() {
            let reason = data["error"].as_str().unwrap_or("");
            if reason == "invalid_grant" {
                self.vault.clear().await?;
                return Err(GoogleError::new("Google ended the connection; connect again"));
            }
            return Err(GoogleError::new(format!("Google sign-in failed ({} {reason})", status.as_u16())));
        }
        let token = data["access_token"].as_str().unwrap_or("").to_string();
        let lifetime = data["expires_in"].as_u64().unwrap_or(3600).saturating_sub(EXPIRY_MARGIN);
        *self.access.lock().await = Some(AccessToken { token, until: Instant::now() + Duration::from_secs(lifetime) });
        Ok(data)
    }

    /// A fresh access token, renewed from the refresh token when needed.
    async fn bearer(&self) -> Result<String, GoogleError> {
        if let Some(access) = self.access.lock().await.as_ref().filter(|a| Instant::now() < a.until) {
            return Ok(access.token.clone());
        }
        let refresh = self.vault.get().await?;
        if refresh.is_empty() {
            return Err(GoogleError::new(format!("{} is not connected", self.spec.label)));
        }
        let data = self.token(&[("grant_type", "refresh_token"), ("refresh_token", &refresh)]).await?;
        Ok(data["access_token"].as_str().unwrap_or("").to_string())
    }

    pub async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value, GoogleError> {
        let request = self.http.get(format!("{}{path}", self.spec.api)).query(query);
        self.call(request).await
    }

    /// A write call: same token handling as reads.
    pub async fn send(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value, GoogleError> {
        let mut request = self.http.request(method, format!("{}{path}", self.spec.api));
        if let Some(body) = body {
            request = request.json(&body);
        }
        self.call(request).await
    }

    async fn call(&self, request: reqwest::RequestBuilder) -> Result<Value, GoogleError> {
        let label = self.spec.label;
        let response = request.bearer_auth(self.bearer().await?).send().await.map_err(|e| GoogleError::http(label, e))?;
        if !response.status().is_success() {
            return Err(GoogleError::upstream(format!("{label} error {}", response.status().as_u16())));
        }
        let bytes = response.bytes().await.map_err(|e| GoogleError::http(label, e))?;
        if bytes.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_slice(&bytes).map_err(|_| GoogleError::upstream(format!("{label} sent an answer that is not JSON")))
    }
}

/// Answer each request to the loopback server until Google redirects with a code.
async fn wait_for_code(listener: &TcpListener, attempt: &Attempt) -> Result<String, GoogleError> {
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        if tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line)).await.is_err() {
            continue;
        }
        let callback = attempt.read_callback(line.trim_end());
        let mut stream = reader.into_inner();
        let _ = stream.write_all(&oauth::reply_page(matches!(callback, Callback::Code(_)))).await;
        let _ = stream.shutdown().await;
        match callback {
            Callback::Code(code) => return Ok(code),
            Callback::Refused => return Err(GoogleError::new("sign-in was cancelled")),
            Callback::Other => {}
        }
    }
}

/// Text from outside on one line, cut to `limit` characters.
pub fn one_line(text: &str, limit: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(limit).collect()
}
