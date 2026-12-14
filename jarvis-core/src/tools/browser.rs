//! Jarvis using a real browser: open a page, read it, click, type.
//!
//! It drives Jarvis's own browser ([`crate::browser`]): its own profile, never yours, so
//! none of your logins or saved passwords are there. Pages that need JavaScript work.
//!
//! - Reading uses the accessibility tree: every link, button and field gets a number
//!   (`[12] button "Search"`), which is cheaper and more exact than a screenshot.
//! - Clicking asks first; a click that sends, buys, pays, orders or deletes is dangerous.
//!   Typing asks first. Password and card fields are never typed in.
//! - Every connection goes through [`crate::net_guard`]: links clicked, redirects, scripts
//!   and frames too. An address in this machine or network opens only when you agreed to
//!   open it; metadata addresses and Jarvis's dashboards never. At most [`MAX_PAGES`] pages
//!   an hour; the browser closes itself after [`IDLE`] unused.
//! - A download waits in a folder of its own; it is saved only when you agree.
//! - Page text is other people's writing: it reaches the model as quoted data.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{json, Value};

use super::{arg_bool, arg_i64, arg_str, schema, Assessment, Registry, Tool};
use crate::browser::EmbeddedBrowser;
use crate::permissions::Risk;

const INTERACTIVE: &[&str] = &[
    "link", "button", "textbox", "searchbox", "combobox", "checkbox", "radio", "menuitem", "menuitemcheckbox",
    "menuitemradio", "tab", "option", "switch", "slider", "spinbutton", "listbox",
];
const TYPEABLE: &[&str] = &["textbox", "searchbox", "combobox", "spinbutton"];
const MAX_ITEMS: usize = 120;
const MAX_TEXT: usize = 6000;
/// Pages opened per hour.
pub const MAX_PAGES: usize = 30;
pub const IDLE: Duration = Duration::from_secs(600);
const LOAD: Duration = Duration::from_secs(15);
const STEP: Duration = Duration::from_secs(20);

/// Words on a button that make the click a commitment (English + Arabic).
static COMMIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(send|submit|buy|purchase|pay|checkout|check out|order|place order|confirm|delete|remove|transfer|book now|subscribe|sign up|post|publish)\b|(إرسال|ارسال|أرسل|ارسل|شراء|اشتر|ادفع|دفع|اطلب|طلب الآن|تأكيد|أكد|احذف|حذف|تحويل|احجز|اشترك|انشر|نشر)",
    )
    .unwrap()
});
static SECRET_FIELD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)pass(word|code)?|pwd|card|cc-|cvv|cvc|csc|iban|pin\b|secret").unwrap());

#[derive(Clone, Debug)]
pub struct Ref {
    node: i64,
    role: String,
    name: String,
}

pub struct BrowserAgent {
    browser: Arc<EmbeddedBrowser>,
    refs: Mutex<HashMap<usize, Ref>>,
    opened: Mutex<Vec<Instant>>,
    idle: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl BrowserAgent {
    pub fn new(browser: Arc<EmbeddedBrowser>) -> Arc<Self> {
        Arc::new(Self { browser, refs: Mutex::default(), opened: Mutex::default(), idle: Mutex::default() })
    }

    pub fn describe(&self, number: i64) -> Option<Ref> {
        usize::try_from(number).ok().and_then(|n| self.refs.lock().unwrap().get(&n).cloned())
    }

    async fn send(&self, method: &str, params: Value, session: &str) -> Result<Value, String> {
        self.browser.send(method, params, session, STEP).await
    }

    // -- life ---------------------------------------------------------------------------
    async fn ready(self: &Arc<Self>) -> Result<String, String> {
        if !self.browser.running() {
            self.browser.start().await?;
            let mut idle = self.idle.lock().unwrap();
            if idle.as_ref().is_none_or(|t| t.is_finished()) {
                *idle = Some(tokio::spawn(self.clone().close_when_idle()));
            }
        }
        self.browser.touch();
        let session = self.browser.active_session();
        if session.is_empty() {
            return Err("the browser has no open tab".into());
        }
        Ok(session)
    }

    async fn close_when_idle(self: Arc<Self>) {
        while self.browser.running() {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if self.browser.idle_for() > IDLE {
                self.browser.stop().await;
                self.refs.lock().unwrap().clear();
                return;
            }
        }
    }

    pub async fn shut_down(&self) {
        if let Some(task) = self.idle.lock().unwrap().take() {
            task.abort();
        }
        self.browser.stop().await;
    }

    async fn wait_loaded(&self, session: &str) {
        let begun = Instant::now();
        while begun.elapsed() < LOAD {
            let state = json!({"expression": "document.readyState", "returnByValue": true});
            if let Ok(found) = self.send("Runtime.evaluate", state, session).await {
                if found["result"]["value"] == "complete" {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    // -- actions ------------------------------------------------------------------------
    pub async fn open(self: &Arc<Self>, url: &str) -> Result<String, String> {
        {
            let mut opened = self.opened.lock().unwrap();
            opened.retain(|t| t.elapsed() < Duration::from_secs(3600));
            if opened.len() >= MAX_PAGES {
                return Err(format!("{MAX_PAGES} pages already opened this hour"));
            }
            opened.push(Instant::now());
        }
        self.ready().await?;
        // You were asked before a private address was opened: it may pass the guard now.
        let url = url.trim();
        if let Ok(parsed) = reqwest::Url::parse(url) {
            if let (Some(host), Some(port)) = (parsed.host_str(), parsed.port_or_known_default()) {
                if !super::web::public_url(url).await {
                    self.browser.guard.approve(host, port);
                }
            }
        }
        self.browser.navigate(url).await?;
        tokio::time::sleep(Duration::from_millis(400)).await;
        // A page that opened a new tab is read there.
        self.wait_loaded(&self.browser.active_session()).await;
        self.read().await
    }

    pub async fn read(self: &Arc<Self>) -> Result<String, String> {
        let session = self.ready().await?;
        let (title, url, text) = self.browser.page_text(MAX_TEXT).await?;
        self.send("Accessibility.enable", json!({}), &session).await?;
        let tree = self.browser.send("Accessibility.getFullAXTree", json!({}), &session, Duration::from_secs(30)).await?;
        let mut refs = self.refs.lock().unwrap();
        refs.clear();
        let mut lines = vec![];
        for node in tree["nodes"].as_array().into_iter().flatten() {
            let role = node["role"]["value"].as_str().unwrap_or("");
            if node["ignored"] == true || !INTERACTIVE.contains(&role) {
                continue;
            }
            let Some(backend) = node["backendDOMNodeId"].as_i64() else { continue };
            let props: HashMap<&str, &Value> = node["properties"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| Some((p["name"].as_str()?, &p["value"]["value"])))
                .collect();
            let on = |key: &str| props.get(key).is_some_and(|v| **v == true || **v == "true");
            if on("disabled") {
                continue;
            }
            let shown = match &node["name"]["value"] {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            let name: String = shown.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(90).collect();
            let number = refs.len() + 1;
            refs.insert(number, Ref { node: backend, role: role.into(), name: name.clone() });
            lines.push(format!("[{number}] {role} \"{name}\"{}", if on("checked") { " (checked)" } else { "" }));
            if number >= MAX_ITEMS {
                lines.push("… more elements not listed".into());
                break;
            }
        }
        let listed = if lines.is_empty() { "(none)".into() } else { lines.join("\n") };
        let notes = self.browser.take_notes();
        let notes = if notes.is_empty() { String::new() } else { format!("\n\nOutside the page:\n{}", notes.join("\n")) };
        Ok(format!(
            "{title}\n{url}\n\nElements (use the number with browser_click / browser_type):\n{listed}\n\nText:\n{text}{notes}"
        ))
    }

    pub async fn click(self: &Arc<Self>, number: i64) -> Result<String, String> {
        let found = self.describe(number).ok_or("no such element number; call browser_read first")?;
        let session = self.ready().await?;
        let node = json!({"backendNodeId": found.node});
        self.send("DOM.scrollIntoViewIfNeeded", node.clone(), &session).await?;
        let shape = self.send("DOM.getBoxModel", node, &session).await?;
        let quad: Vec<f64> = shape["model"]["content"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        if quad.len() < 8 {
            return Err("the element has no place on the page".into());
        }
        let x = quad.iter().step_by(2).sum::<f64>() / 4.0;
        let y = quad.iter().skip(1).step_by(2).sum::<f64>() / 4.0;
        for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
            let press = json!({"type": kind, "x": x, "y": y, "button": "left", "buttons": 1, "clickCount": 1});
            self.send("Input.dispatchMouseEvent", press, &session).await?;
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
        self.wait_loaded(&self.browser.active_session()).await;
        Ok(format!("clicked [{number}] {} \"{}\"\n\n{}", found.role, found.name, self.read().await?))
    }

    /// What the page says about a field: its type, autocomplete, name and id.
    async fn field(&self, session: &str, node: i64) -> Result<(Value, String), String> {
        let resolved = self.send("DOM.resolveNode", json!({"backendNodeId": node}), session).await?;
        let object = resolved["object"]["objectId"].as_str().unwrap_or("").to_string();
        let describe = "function(){return JSON.stringify({tag:this.tagName,type:this.type||'',auto:this.autocomplete||'',\
                        name:this.name||'',id:this.id||'',inForm:!!(this.form||this.closest&&this.closest('form'))})}";
        let call = json!({"objectId": object, "functionDeclaration": describe, "returnByValue": true});
        let found = self.send("Runtime.callFunctionOn", call, session).await?;
        let info = serde_json::from_str(found["result"]["value"].as_str().unwrap_or("{}")).unwrap_or_default();
        Ok((info, object))
    }

    pub async fn type_text(self: &Arc<Self>, number: i64, text: &str, submit: bool) -> Result<String, String> {
        let found = self.describe(number).ok_or("no such element number; call browser_read first")?;
        if !TYPEABLE.contains(&found.role.as_str()) {
            return Err(format!("[{number}] is a {}, not a text field", found.role));
        }
        let session = self.ready().await?;
        let (info, object) = self.field(&session, found.node).await?;
        let label: String = ["type", "auto", "name", "id"].map(|k| arg_str(&info, k)).join(" ") + &found.name;
        if arg_str(&info, "type") == "password" || SECRET_FIELD.is_match(&label) {
            return Ok("refused: Jarvis never types into password or card fields".into());
        }
        self.send("DOM.focus", json!({"backendNodeId": found.node}), &session).await?;
        let clear = json!({"objectId": object, "functionDeclaration": "function(){if('value' in this)this.value='';}"});
        self.send("Runtime.callFunctionOn", clear, &session).await?;
        let text: String = text.chars().take(5000).collect();
        self.send("Input.insertText", json!({"text": text}), &session).await?;
        if !submit {
            return Ok(format!("typed {} characters into [{number}] {} \"{}\"", text.chars().count(), found.role, found.name));
        }
        for kind in ["rawKeyDown", "keyUp"] {
            let enter = json!({"type": kind, "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13});
            self.send("Input.dispatchKeyEvent", enter, &session).await?;
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
        self.wait_loaded(&self.browser.active_session()).await;
        Ok(format!("typed into [{number}] and pressed Enter\n\n{}", self.read().await?))
    }
}

fn open_risk(arguments: &Value) -> Assessment {
    let url = arg_str(arguments, "url").trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Assessment { risk: Risk::Dangerous, reason: "only http(s) pages".into(), blocked: true };
    }
    let found = super::web::assess_fetch(&json!({"url": url}));
    // A page you did not ask for still leaves a trace.
    if found.risk == Risk::Read { Assessment::of(Risk::Safe) } else { found }
}

pub fn register(registry: &mut Registry, agent: &Arc<BrowserAgent>) {
    let browser_error = |e: String| format!("browser: {e}");
    let a = agent.clone();
    registry.add(
        Tool::new(
            "browser_open",
            "Open a web page in Jarvis's own browser (runs JavaScript, separate from the user's browser) and read \
             it: title, numbered links/buttons/fields, text. Use when web_fetch cannot read a site or something \
             must be clicked or filled.",
            schema(json!({"url": {"type": "string"}}), &["url"]),
            Risk::Safe,
            move |args| {
                let agent = a.clone();
                async move { agent.open(&arg_str(&args, "url")).await.map_err(browser_error) }
            },
        )
        .with_assess(open_risk)
        .with_summary(|a| format!("open {}", arg_str(a, "url")))
        .tags(&["web", "browser"])
        .untrusted(),
    );
    let a = agent.clone();
    registry.add(
        Tool::new("browser_read", "Read the open page again (after it changed): numbered elements + text.",
            schema(json!({}), &[]), Risk::Read, move |_| {
                let agent = a.clone();
                async move { agent.read().await.map_err(browser_error) }
            })
        .tags(&["browser"])
        .untrusted(),
    );
    let (a, judge, named) = (agent.clone(), agent.clone(), agent.clone());
    registry.add(
        Tool::new("browser_click", "Click an element by its number from browser_open/browser_read.",
            schema(json!({"number": {"type": "integer"}}), &["number"]), Risk::Write, move |args| {
                let agent = a.clone();
                async move { agent.click(arg_i64(&args, "number", 0)).await.map_err(browser_error) }
            })
        .with_assess(move |args| match judge.describe(arg_i64(args, "number", 0)) {
            None => Assessment::of(Risk::Read), // the handler answers with the error
            Some(found) if found.role == "button" && COMMIT.is_match(&found.name) => Assessment {
                risk: Risk::Dangerous,
                reason: format!("يضغط «{}» — قد يرسل أو يشتري أو يحذف", found.name),
                blocked: false,
            },
            Some(found) => Assessment { risk: Risk::Write, reason: format!("يضغط «{}»", found.name), blocked: false },
        })
        .with_summary(move |args| {
            let number = arg_i64(args, "number", 0);
            format!("click [{number}] {}", named.describe(number).map(|r| r.name).unwrap_or_default())
        })
        .tags(&["web", "browser"])
        .untrusted(),
    );
    let (a, judge) = (agent.clone(), agent.clone());
    registry.add(
        Tool::new(
            "browser_type",
            "Type text into a field by its number (never passwords or card numbers). submit=true presses Enter \
             after typing.",
            schema(json!({"number": {"type": "integer"}, "text": {"type": "string"}, "submit": {"type": "boolean"}}), &["number", "text"]),
            Risk::Write,
            move |args| {
                let agent = a.clone();
                async move {
                    let (number, submit) = (arg_i64(&args, "number", 0), arg_bool(&args, "submit", false));
                    agent.type_text(number, &arg_str(&args, "text"), submit).await.map_err(browser_error)
                }
            },
        )
        .with_assess(move |args| match judge.describe(arg_i64(args, "number", 0)) {
            Some(found) if arg_bool(args, "submit", false) => Assessment {
                risk: Risk::Dangerous,
                reason: format!("يكتب في «{}» ثم يرسل النموذج", found.name),
                blocked: false,
            },
            _ => Assessment::of(Risk::Write),
        })
        .with_summary(|a| format!("type into [{}]: {}", arg_i64(a, "number", 0), arg_str(a, "text").chars().take(80).collect::<String>()))
        .tags(&["web", "browser"])
        .untrusted(),
    );
    let a = agent.clone();
    registry.add(
        Tool::new(
            "browser_keep_download",
            "Save a file the page downloaded (held until now) into the user's Downloads folder, by the name \
             browser_read reported. Only when the user wants the file.",
            schema(json!({"name": {"type": "string"}}), &["name"]),
            Risk::Write,
            move |args| {
                let agent = a.clone();
                async move {
                    let saved = agent.browser.keep_download(&arg_str(&args, "name"))?;
                    Ok(format!("saved to {}", saved.display()))
                }
            },
        )
        .with_summary(|a| format!("حفظ الملف المنزَّل «{}»", arg_str(a, "name")))
        .tags(&["browser"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risks() {
        assert!(open_risk(&json!({"url": "file:///etc/passwd"})).blocked);
        assert!(COMMIT.is_match("Place order") && COMMIT.is_match("احذف الحساب") && !COMMIT.is_match("Next page"));
        assert!(SECRET_FIELD.is_match("password  user-pass") && SECRET_FIELD.is_match("text cc-number  Card"));
        assert!(!SECRET_FIELD.is_match("search  q Search"));
    }
}
