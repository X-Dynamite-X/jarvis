//! What can be watched: how each kind is read, and when what it reads is news.
//!
//! - `page`: a public web page's text (the same address checks as `web_fetch`);
//! - `site`: whether a public site answers;
//! - `price`: the price on a product's page, told when it drops;
//! - `news`: new headlines on a topic (Google News);
//! - `coin`, `stock`: told when the price moves by some percent since it was last told;
//! - `ci`: `owner/repo`, GitHub Actions on the default branch fails or recovers;
//! - `release`: `owner/repo`, a new latest release on GitHub;
//! - `advisory`: a Python package installed here, new known vulnerabilities (OSV.dev).
//!
//! `page`, `release` and `advisory` are prose: any change of the text is news, described by
//! a model. The others are judged here by rule ([`judge`]).

use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

use crate::tools::exec::run;
use crate::tools::market::{amount, coin, stock, valid_symbol};
use crate::tools::web::{get_page, public_url, web_fetch};

pub const KINDS: &[&str] = &["page", "site", "price", "news", "coin", "stock", "ci", "release", "advisory"];

/// Percent a coin or a share must move by, unless the watch says otherwise.
const MOVE: f64 = 5.0;
const HEADLINES: usize = 30;
/// Headlines told in one alert.
const TOLD: usize = 5;

pub fn is_prose(kind: &str) -> bool {
    matches!(kind, "page" | "release" | "advisory")
}

pub fn usual_interval(kind: &str) -> i64 {
    match kind {
        "site" => 15,
        "news" | "price" => 360,
        _ => 60,
    }
}

pub async fn check_target(kind: &str, target: &str) -> Result<(), String> {
    static REPO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w.-]+/[\w.-]+$").unwrap());
    match kind {
        "page" | "site" | "price" if !(target.starts_with("http://") || target.starts_with("https://")) => Err(format!("a {kind} needs an http(s) address")),
        "page" | "site" | "price" if !public_url(target).await => Err("only public web addresses can be watched".into()),
        "release" | "ci" if !REPO.is_match(target) => Err(format!("a {kind} watch needs owner/repo")),
        "coin" | "stock" if !valid_symbol(target) => Err(format!("a {kind} needs its symbol")),
        _ if target.is_empty() => Err("what should be watched?".into()),
        _ if KINDS.contains(&kind) => Ok(()),
        _ => Err(format!("kind must be one of {}", KINDS.join(", "))),
    }
}

fn http() -> reqwest::Client {
    reqwest::Client::builder().timeout(Duration::from_secs(20)).user_agent("Jarvis-monitor").build().unwrap_or_default()
}

async fn json_of(request: reqwest::RequestBuilder) -> Result<Value, String> {
    let response = request.send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    response.json().await.map_err(|e| e.to_string())
}

/// Whether this machine reaches the internet at all.
pub async fn online() -> bool {
    http().get("https://cloudflare.com/cdn-cgi/trace").send().await.is_ok()
}

/// GitHub's API, with `GITHUB_TOKEN` when it is set (private projects, higher limits).
async fn github(path: &str) -> Result<Value, String> {
    let request = http().get(format!("https://api.github.com/repos/{path}"));
    let token = std::env::var("GITHUB_TOKEN").unwrap_or_default();
    json_of(if token.trim().is_empty() { request } else { request.bearer_auth(token.trim()) }).await
}

/// The installed version of a Python package, from the system's python3.
async fn python_version(package: &str) -> Result<String, String> {
    let argv = ["python3", "-c", "import importlib.metadata as m, sys; print(m.version(sys.argv[1]))", package].map(String::from);
    let out = run(&argv, Duration::from_secs(20), None, None, None).await;
    match out.stdout.trim() {
        version if out.code == 0 && !version.is_empty() => Ok(version.to_string()),
        _ => Err(format!("{package} is not installed here")),
    }
}

/// "up", or "down (why)". Being refused as a robot is still an answer.
async fn site(url: &str) -> Result<String, String> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).redirect(reqwest::redirect::Policy::none())
        .user_agent("Mozilla/5.0").build().map_err(|e| e.to_string())?;
    let mut why = String::new();
    // One lost answer is not an outage.
    for pause in [0, 5, 15] {
        tokio::time::sleep(Duration::from_secs(pause)).await;
        if !public_url(url).await {
            why = "its name does not lead to a public address".into();
            continue;
        }
        match client.get(url).send().await {
            Ok(r) if r.status().as_u16() < 400 || matches!(r.status().as_u16(), 401 | 403 | 405 | 429) => return Ok("up".into()),
            Ok(r) => why = format!("HTTP {}", r.status().as_u16()),
            Err(e) => why = if e.is_timeout() { "no answer in time".into() } else { "cannot connect".into() },
        }
    }
    // With our own connection down every site looks down.
    if !online().await {
        return Err("this machine is offline".into());
    }
    Ok(format!("down ({why})"))
}

/// The price a product's page declares for shops and search engines: "19.99 USD".
fn page_price(html: &str) -> Option<String> {
    static LD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<script[^>]*application/ld\+json[^>]*>(.*?)</script>"#).unwrap());
    static META: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<meta\b[^>]*>"#).unwrap());
    static ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)\b(property|name|itemprop|content)\s*=\s*["']([^"']*)["']"#).unwrap());
    let declared = LD.captures_iter(html).filter_map(|c| serde_json::from_str::<Value>(c[1].trim()).ok()).find_map(|data| offer(&data));
    if let Some((price, currency)) = declared {
        return Some(format!("{price} {currency}").trim().to_string());
    }
    let (mut price, mut currency) = (None, String::new());
    for tag in META.find_iter(html) {
        let (mut name, mut content) = (String::new(), String::new());
        for attr in ATTR.captures_iter(tag.as_str()) {
            if attr[1].eq_ignore_ascii_case("content") { content = attr[2].to_string() } else { name = attr[2].to_lowercase() }
        }
        match name.as_str() {
            "product:price:amount" | "og:price:amount" | "price" => price = price.or_else(|| number(&content)),
            "product:price:currency" | "og:price:currency" | "pricecurrency" => currency = content,
            _ => {}
        }
    }
    price.map(|p| format!("{p} {currency}").trim().to_string())
}

/// The first price in schema.org data, wherever it is nested.
fn offer(data: &Value) -> Option<(f64, String)> {
    match data {
        Value::Array(items) => items.iter().find_map(offer),
        Value::Object(fields) => {
            let price = ["price", "lowPrice"].iter().find_map(|key| match fields.get(*key)? {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => number(s),
                _ => None,
            });
            match price {
                Some(price) => Some((price, fields.get("priceCurrency").and_then(Value::as_str).unwrap_or("").to_string())),
                None => fields.values().find_map(offer),
            }
        }
        _ => None,
    }
}

/// "1,299.00" and "1.299,00" are both 1299.
fn number(text: &str) -> Option<f64> {
    let digits: String = text.chars().filter(|c| c.is_ascii_digit() || matches!(c, '.' | ',')).collect();
    let decimal = digits.rfind(['.', ',']).filter(|at| digits.len() - at - 1 != 3 || digits.starts_with('0'));
    let plain: String = digits.char_indices().filter_map(|(i, c)| if Some(i) == decimal { Some('.') } else { c.is_ascii_digit().then_some(c) }).collect();
    plain.parse().ok().filter(|n| *n > 0.0)
}

fn headlines(rss: &str) -> Vec<String> {
    static TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<item>.*?<title>(.*?)</title>").unwrap());
    TITLE.captures_iter(rss).take(HEADLINES)
        .map(|c| html_escape::decode_html_entities(c[1].trim_start_matches("<![CDATA[").trim_end_matches("]]>")).split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| !t.is_empty()).collect()
}

async fn news(topic: &str) -> Result<String, String> {
    let arabic = topic.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c));
    let (language, region) = if arabic { ("ar", "EG") } else { ("en-US", "US") };
    let short = if arabic { "ar" } else { "en" };
    let url = reqwest::Url::parse_with_params("https://news.google.com/rss/search",
        [("q", topic), ("hl", language), ("gl", region), ("ceid", &format!("{region}:{short}"))]).map_err(|e| e.to_string())?;
    let found = headlines(&get_page(url.as_str()).await?.body);
    if found.is_empty() { Err("no headlines found".into()) } else { Ok(found.join("\n")) }
}

/// The last finished run of GitHub Actions on the default branch: "success|main|title|url".
async fn ci(repo: &str) -> Result<String, String> {
    let branch = github(repo).await?["default_branch"].as_str().unwrap_or("main").to_string();
    let query = reqwest::Url::parse_with_params("https://x/", [("branch", branch.as_str()), ("status", "completed"), ("per_page", "1")]).map_err(|e| e.to_string())?;
    let data = github(&format!("{repo}/actions/runs?{}", query.query().unwrap_or_default())).await?;
    let run = &data["workflow_runs"][0];
    let field = |key: &str| run[key].as_str().unwrap_or("").replace('|', "/");
    if run.is_null() {
        return Err("no finished GitHub Actions run".into());
    }
    Ok(format!("{}|{branch}|{}|{}", field("conclusion"), field("display_title"), field("html_url")))
}

/// What a watch reads.
pub async fn fetch(kind: String, target: String) -> Result<String, String> {
    match kind.as_str() {
        "page" => {
            let text = web_fetch(json!({"url": target})).await?;
            if text.starts_with("error") { Err(text) } else { Ok(text) }
        }
        "site" => site(&target).await,
        "price" => page_price(&get_page(&target).await?.body).ok_or_else(|| "this page does not declare a price".into()),
        "news" => news(&target).await,
        "coin" => coin(&target).await.map(|q| format!("{} {}", q.price, q.currency)),
        "stock" => stock(&target).await.map(|q| format!("{} {}", q.price, q.currency)),
        "ci" => ci(&target).await,
        "release" => {
            let data = github(&format!("{target}/releases/latest")).await?;
            let field = |key: &str| data[key].as_str().unwrap_or("").to_string();
            Ok(format!("{} {} {}", field("tag_name"), field("name"), field("html_url")))
        }
        "advisory" => {
            let installed = python_version(&target).await?;
            let query = json!({"package": {"name": target, "ecosystem": "PyPI"}, "version": installed});
            let data = json_of(http().post("https://api.osv.dev/v1/query").json(&query)).await?;
            let mut ids: Vec<&str> = data["vulns"].as_array().into_iter().flatten().filter_map(|v| v["id"].as_str()).collect();
            ids.sort_unstable();
            let found = if ids.is_empty() { "no known advisories".to_string() } else { ids.join(", ") };
            Ok(format!("{target} {installed}: {found}"))
        }
        other => Err(format!("unknown watch kind {other:?}")),
    }
}

/// What to remember after a look, and what to tell (None = nothing worth telling).
#[derive(Debug, PartialEq)]
pub struct News {
    pub remember: String,
    pub tell: Option<String>,
}

/// `before` is what was remembered (None on the first look).
pub fn judge(kind: &str, before: Option<&str>, now: &str, threshold: f64) -> News {
    let keep = |tell| News { remember: now.to_string(), tell };
    let Some(before) = before else {
        // A site that is down, or a build that fails, when the watch begins is news already.
        return keep(match kind {
            "site" if now.starts_with("down") => Some(format!("الموقع لا يعمل: {now}")),
            "ci" if failed(now) => Some(ci_text(now)),
            _ => None,
        });
    };
    match kind {
        "site" => keep(match (before.starts_with("up"), now.starts_with("up")) {
            (true, false) => Some(format!("توقف الموقع: {now}")),
            (false, true) => Some("عاد الموقع للعمل".into()),
            _ => None,
        }),
        "ci" => keep((before != now && failed(now) || failed(before) && !failed(now)).then(|| ci_text(now))),
        "news" => {
            let seen: HashSet<&str> = before.lines().collect();
            let fresh: Vec<&str> = now.lines().filter(|title| !seen.contains(title)).collect();
            // Older headlines stay known: the feed changes its order and its choice.
            let remember = fresh.iter().copied().chain(before.lines()).take(HEADLINES * 4).collect::<Vec<_>>().join("\n");
            let more = fresh.len().saturating_sub(TOLD);
            let mut told: Vec<String> = fresh.iter().take(TOLD).map(|t| format!("• {t}")).collect();
            if more > 0 {
                told.push(format!("و{more} غيرها"));
            }
            News { remember, tell: (!told.is_empty()).then(|| told.join("\n")) }
        }
        _ => moved(kind, before, now, threshold),
    }
}

fn failed(run: &str) -> bool {
    matches!(run.split('|').next().unwrap_or(""), "failure" | "timed_out" | "startup_failure")
}

fn ci_text(run: &str) -> String {
    let mut parts = run.splitn(4, '|').skip(1);
    let mut part = || parts.next().unwrap_or("");
    let (branch, title, url) = (part(), part(), part());
    format!("{} ({branch}): {title}\n{url}", if failed(run) { "❌ فشل البناء" } else { "✅ البناء يعمل من جديد" })
}

/// A price against the one last told. Only drops are news for a product; there, a higher
/// price becomes the one to drop from.
fn moved(kind: &str, before: &str, now: &str, threshold: f64) -> News {
    let price = |text: &str| text.split(' ').next().and_then(|n| n.parse::<f64>().ok()).filter(|n| *n > 0.0);
    let currency = |text: &str| text.split_once(' ').map_or("", |(_, c)| c).to_string();
    let same = || News { remember: before.to_string(), tell: None };
    let silent = || News { remember: now.to_string(), tell: None };
    let (Some(old), Some(new)) = (price(before), price(now)) else { return silent() };
    if currency(before) != currency(now) {
        return silent();
    }
    let percent = (new - old) / old * 100.0;
    let product = kind == "price";
    if product && new > old {
        return silent();
    }
    let least = if threshold > 0.0 { threshold } else if product { f64::EPSILON } else { MOVE };
    if percent.abs() < least {
        return same();
    }
    let direction = if new < old { "📉 انخفض السعر" } else { "📈 ارتفع السعر" };
    News { remember: now.to_string(), tell: Some(format!("{direction} {percent:+.1}%: من {} إلى {} {}", amount(old), amount(new), currency(now))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(kind: &str, before: &str, now: &str, threshold: f64) -> Option<String> {
        judge(kind, Some(before), now, threshold).tell
    }

    #[test]
    fn prices_are_read_from_a_page() {
        let ld = r#"<script type="application/ld+json">{"@graph":[{"@type":"Product","offers":{"@type":"Offer","price":"1,299.00","priceCurrency":"USD"}}]}</script>"#;
        assert_eq!(page_price(ld).unwrap(), "1299 USD");
        let meta = r#"<meta property="og:price:amount" content="19,99"><meta content="EUR" property="og:price:currency">"#;
        assert_eq!(page_price(meta).unwrap(), "19.99 EUR");
        assert_eq!(page_price("<p>100$</p>"), None);
        assert_eq!((number("1.299,00"), number("1,299"), number("0.125"), number("free")), (Some(1299.0), Some(1299.0), Some(0.125), None));
    }

    #[test]
    fn only_news_is_told() {
        assert!(told("site", "up", "down (HTTP 503)", 0.0).unwrap().contains("503"));
        assert!(told("site", "down (HTTP 503)", "down (no answer in time)", 0.0).is_none());
        assert!(told("site", "down (x)", "up", 0.0).is_some());
        assert!(judge("site", None, "down (x)", 0.0).tell.is_some());

        assert!(told("ci", "success|main|a|u1", "success|main|b|u2", 0.0).is_none());
        assert!(told("ci", "success|main|a|u1", "failure|main|b|u2", 0.0).unwrap().contains("u2"));
        assert!(told("ci", "failure|main|b|u2", "failure|main|b|u2", 0.0).is_none());
        assert!(told("ci", "failure|main|b|u2", "success|main|c|u3", 0.0).unwrap().contains("✅"));

        let news = judge("news", Some("a\nb"), "c\nb", 0.0);
        assert_eq!((news.remember.as_str(), news.tell.as_deref()), ("c\na\nb", Some("• c")));
        assert!(told("news", "a\nb", "b\na", 0.0).is_none());
    }

    #[test]
    fn prices_move_from_the_one_last_told() {
        assert_eq!(judge("stock", Some("100 USD"), "97 USD", 0.0), News { remember: "100 USD".into(), tell: None });
        assert!(told("stock", "100 USD", "94 USD", 0.0).unwrap().contains("-6.0%"));
        assert!(told("stock", "100 USD", "97 USD", 2.0).is_some());
        // A product: any drop, from the highest seen; a rise is kept in silence.
        assert!(told("price", "100 USD", "99 USD", 0.0).is_some());
        assert_eq!(judge("price", Some("100 USD"), "120 USD", 0.0), News { remember: "120 USD".into(), tell: None });
        assert!(told("price", "100 USD", "90 EUR", 0.0).is_none());
        assert!(told("price", "100 USD", "100 USD", 0.0).is_none());
    }

    #[test]
    fn headlines_of_a_feed() {
        let rss = "<channel><title>Google</title><item><title>One &amp; two</title></item><item><title><![CDATA[ثلاثة]]></title></item></channel>";
        assert_eq!(headlines(rss), ["One & two", "ثلاثة"]);
    }
}
