//! The web: fetch a page, search, weather, prayer times, currency and Wikipedia.
//!
//! `web_fetch` guards your network: an address inside this machine or the home network
//! asks first, cloud/system metadata addresses and the dashboards of Jarvis, Jarvis and
//! Hermes are never fetched. Every hop of a redirect is checked, and the connection is
//! pinned to the address that was checked (no DNS rebinding in between).

use std::net::{IpAddr, SocketAddr};
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

use super::{arg_str, schema, Assessment, Registry, Tool};
use crate::permissions::Risk;

const MAX_WEB_CHARS: usize = 16_000;
const USER_AGENT: &str = "Jarvis/0.1 (+https://local)";
/// Dashboards never fetched by the model: Jarvis 8765, Hermes 8642/9119, and this app.
pub static FORBIDDEN_PORTS: RwLock<Vec<u16>> = RwLock::new(Vec::new());
/// Search engines filter adult results unless `[tools] safe_search = false`.
pub static SAFE_SEARCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn safe_search() -> bool {
    SAFE_SEARCH.load(std::sync::atomic::Ordering::Relaxed)
}

/// DuckDuckGo's safe-search switch: moderate, or off.
pub fn ddg_safe_search() -> &'static str {
    if safe_search() { "-1" } else { "-2" }
}

static SCRIPT_STYLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<(script|style|noscript)[^>]*>.*?</(script|style|noscript)>").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

/// Every byte but the unreserved ones percent-encoded (a path segment, a text fragment).
pub fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn html_to_text(raw: &str) -> String {
    let cleaned = SCRIPT_STYLE.replace_all(raw, " ");
    let cleaned = TAG.replace_all(&cleaned, " ");
    let cleaned = html_escape::decode_html_entities(&cleaned);
    SPACE.replace_all(&cleaned, " ").trim().to_string()
}

fn forbidden_ports() -> Vec<u16> {
    let mut ports = vec![8765, 8642, 9119];
    ports.extend(FORBIDDEN_PORTS.read().unwrap().iter().copied());
    ports
}

/// Not on the public internet (loopback, LAN, link-local, CGNAT, unique-local…).
pub fn is_private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified()
                || v4.is_broadcast() || v4.is_multicast() || v4.is_documentation()
                || o[0] == 0 || (o[0] == 100 && (64..128).contains(&o[1])) // CGNAT, e.g. Tailscale
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) || o[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private(&IpAddr::V4(v4));
            }
            let seg = v6.segments();
            v6.is_loopback() || v6.is_unspecified() || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // unique local
                || (seg[0] & 0xffc0) == 0xfe80 // link local
        }
    }
}

fn is_metadata(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local() || v4.is_multicast() || v4.octets() == [169, 254, 169, 254],
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80 || v6.is_multicast()
            || v6.segments() == [0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254],
    }
}

async fn addresses(host: &str, port: u16) -> Vec<SocketAddr> {
    let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
    tokio::net::lookup_host((host.as_str(), port)).await.map(|i| i.collect()).unwrap_or_default()
}

pub fn refusal(port: u16, found: &[SocketAddr]) -> Option<&'static str> {
    if found.iter().any(|a| is_metadata(&a.ip())) {
        return Some("عنوان خدمات داخلية للنظام أو السحابة");
    }
    if found.iter().any(|a| is_private(&a.ip())) && forbidden_ports().contains(&port) {
        return Some("لوحة Jarvis أو Hermes: لا تُقرأ بهذه الأداة");
    }
    None
}

fn host_port(url: &str) -> Option<(String, u16)> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_string();
    Some((host, parsed.port_or_known_default()?))
}

/// False for addresses inside this machine or network: a page must not lead there.
pub async fn public_url(url: &str) -> bool {
    let Some((host, port)) = host_port(url).filter(|_| url.starts_with("http://") || url.starts_with("https://"))
    else {
        return false;
    };
    let found = addresses(&host, port).await;
    !found.is_empty() && found.iter().all(|a| !is_private(&a.ip()) && !is_metadata(&a.ip()))
}

/// Synchronous assessment (it runs before the confirmation): resolves the name once.
pub fn assess_fetch(args: &Value) -> Assessment {
    let url = arg_str(args, "url").trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Assessment::of(Risk::Read);
    }
    let Some((host, port)) = host_port(&url) else { return Assessment::of(Risk::Read) };
    let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
    let found: Vec<SocketAddr> = std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), port))
        .map(|i| i.collect())
        .unwrap_or_default();
    if let Some(reason) = refusal(port, &found) {
        return Assessment { risk: Risk::Dangerous, reason: reason.into(), blocked: true };
    }
    if found.iter().any(|a| is_private(&a.ip())) {
        return Assessment { risk: Risk::Write, reason: "يقرأ عنوانًا داخل جهازك أو شبكتك المنزلية".into(), blocked: false };
    }
    Assessment::of(Risk::Read)
}

/// A page as the server sent it.
pub struct Page {
    /// After the redirects.
    pub url: String,
    /// The content type, in lower case.
    pub kind: String,
    pub body: String,
}

/// Get a page. Every hop's address is checked, and a public page cannot lead inside this
/// machine or network. An error starts with "error".
pub async fn get_page(url: &str) -> Result<Page, String> {
    let mut url = url.trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("error: only http(s) URLs are allowed".into());
    }
    let mut public: Option<bool> = None;
    for _hop in 0..6 {
        let (host, port) = host_port(&url).ok_or("error: not a valid URL")?;
        let found = addresses(&host, port).await;
        if found.is_empty() {
            return Err(format!("error fetching {url}: the name {host} does not resolve"));
        }
        if let Some(reason) = refusal(port, &found) {
            return Err(format!("error: refused ({reason})"));
        }
        let here_public = found.iter().all(|a| !is_private(&a.ip()));
        match public {
            None => public = Some(here_public),
            // A public page must not bounce the request into this machine or network.
            Some(true) if !here_public => return Err("error: redirect to a private address was refused".into()),
            _ => {}
        }
        // Pin the connection to the address just checked.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .user_agent(USER_AGENT)
            .resolve(&host, found[0])
            .build()
            .map_err(|e| format!("error: {e}"))?;
        let resp = match client.get(&url).send().await {
            Ok(r) => r,
            Err(e) => return Err(format!("error fetching {url}: {e}")),
        };
        if resp.status().is_redirection() {
            let Some(next) = resp.headers().get("location").and_then(|l| l.to_str().ok()) else {
                return Err(format!("error fetching {url}: redirect without a location"));
            };
            url = reqwest::Url::parse(&url).and_then(|base| base.join(next)).map_err(|e| format!("error: {e}"))?.to_string();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err("error: redirect to a non-http address was refused".into());
            }
            continue;
        }
        if !resp.status().is_success() {
            return Err(format!("error fetching {url}: HTTP {}", resp.status().as_u16()));
        }
        let kind = resp.headers().get("content-type").and_then(|c| c.to_str().ok()).unwrap_or("").to_lowercase();
        let body = resp.text().await.map_err(|e| format!("error: {e}"))?;
        return Ok(Page { url, kind, body });
    }
    Err("error: too many redirects".into())
}

pub async fn web_fetch(args: Value) -> Result<String, String> {
    let page = match get_page(&arg_str(&args, "url")).await {
        Ok(page) => page,
        Err(problem) => return Ok(problem),
    };
    let head: String = page.body.chars().take(500).collect::<String>().to_lowercase();
    let html = page.kind.contains("html") || head.contains("<html");
    let mut text = if html { html_to_text(&page.body) } else { page.body.trim().to_string() };
    if text.chars().count() > MAX_WEB_CHARS {
        text = text.chars().take(MAX_WEB_CHARS).collect::<String>() + "\n… truncated";
    }
    Ok(if text.is_empty() { "(empty response)".into() } else { text })
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(USER_AGENT)
        .build()
        .unwrap_or_default()
}

async fn get_json(request: reqwest::RequestBuilder) -> Result<Value, String> {
    let resp = request.send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    resp.json().await.map_err(|e| e.to_string())
}

fn wmo_ar(code: i64) -> String {
    match code {
        0 => "صحو".into(),
        1 => "صحو غالبًا".into(),
        2 => "غائم جزئيًا".into(),
        3 => "غائم".into(),
        45 | 48 => "ضباب".into(),
        51 | 53 | 55 => "رذاذ".into(),
        61 => "مطر خفيف".into(),
        63 => "مطر متوسط".into(),
        65 => "مطر غزير".into(),
        71 | 73 | 75 | 77 => "ثلج".into(),
        80 => "زخات مطر خفيفة".into(),
        81 => "زخات مطر متوسطة".into(),
        82 => "زخات مطر غزيرة".into(),
        95 | 96 | 99 => "عاصفة رعدية".into(),
        other => format!("code {other}"),
    }
}

pub async fn get_weather(args: Value) -> Result<String, String> {
    let city = arg_str(&args, "city").trim().to_string();
    if city.is_empty() {
        return Ok("error: city is required".into());
    }
    let client = http();
    let geo = get_json(client.get("https://geocoding-api.open-meteo.com/v1/search")
        .query(&[("name", city.as_str()), ("count", "1"), ("language", "ar"), ("format", "json")]))
        .await
        .map_err(|e| format!("error fetching weather for {city:?}: {e}"))?;
    let Some(place) = geo["results"].get(0) else {
        return Ok(format!("could not find coordinates for {city:?}"));
    };
    let (lat, lon) = (place["latitude"].to_string(), place["longitude"].to_string());
    let wx = get_json(client.get("https://api.open-meteo.com/v1/forecast").query(&[
        ("latitude", lat.as_str()), ("longitude", lon.as_str()),
        ("current", "temperature_2m,relative_humidity_2m,apparent_temperature,wind_speed_10m,weather_code"),
    ]))
    .await
    .map_err(|e| format!("error fetching weather for {city:?}: {e}"))?;
    let c = &wx["current"];
    let show = |v: &Value| if v.is_null() { "?".into() } else { v.to_string() };
    Ok(format!(
        "{} ({}): {}, الحرارة {}°C (الملموسة {}°C), الرطوبة {}%, الرياح {} km/h",
        place["name"].as_str().unwrap_or(&city), place["country"].as_str().unwrap_or(""),
        wmo_ar(c["weather_code"].as_i64().unwrap_or(0)), show(&c["temperature_2m"]),
        show(&c["apparent_temperature"]), show(&c["relative_humidity_2m"]), show(&c["wind_speed_10m"])
    ))
}

static DDG_RESULT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)<a[^>]+class="result__a"[^>]+href="([^"]+)"[^>]*>(.*?)</a>(?:.*?<a[^>]+class="result__snippet"[^>]*>(.*?)</a>)?"#).unwrap()
});

fn ddg_target(href: &str) -> String {
    let href = html_escape::decode_html_entities(href).to_string();
    let full = if href.contains("://") { href.clone() } else { format!("https:{href}") };
    reqwest::Url::parse(&full)
        .ok()
        .and_then(|u| u.query_pairs().find(|(k, _)| k == "uddg").map(|(_, v)| v.to_string()))
        .unwrap_or(href)
}

/// One search result.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// The results of DuckDuckGo's HTML page, without the sponsored ones.
pub fn ddg_hits(body: &str, limit: usize) -> Vec<Hit> {
    DDG_RESULT
        .captures_iter(body)
        .map(|caps| Hit {
            url: ddg_target(&caps[1]),
            title: html_to_text(&caps[2]),
            snippet: caps.get(3).map(|m| html_to_text(m.as_str())).unwrap_or_default(),
        })
        .filter(|hit| !hit.url.contains("duckduckgo.com/y.js"))
        .take(limit)
        .collect()
}

pub fn parse_ddg_html(body: &str, limit: usize) -> Vec<String> {
    ddg_hits(body, limit)
        .into_iter()
        .map(|hit| {
            let detail = if hit.snippet.is_empty() { String::new() } else { format!(": {}", hit.snippet) };
            format!("- {}{detail} ({})", hit.title, hit.url)
        })
        .collect()
}

pub async fn web_search(args: Value) -> Result<String, String> {
    let query = arg_str(&args, "query").trim().to_string();
    if query.is_empty() {
        return Ok("error: query is required".into());
    }
    let client = http();
    if let Ok(data) = get_json(client.get("https://api.duckduckgo.com/")
        .query(&[("q", query.as_str()), ("format", "json"), ("no_html", "1"), ("skip_disambig", "1"), ("kp", ddg_safe_search())])).await
    {
        let mut lines = vec![];
        if let Some(text) = data["AbstractText"].as_str().filter(|t| !t.is_empty()) {
            lines.push(format!("{text} ({})", data["AbstractURL"].as_str().unwrap_or("")));
        }
        for topic in data["RelatedTopics"].as_array().into_iter().flatten().take(6) {
            if let Some(text) = topic["Text"].as_str() {
                lines.push(format!("- {text} ({})", topic["FirstURL"].as_str().unwrap_or("")));
            }
        }
        if !lines.is_empty() {
            return Ok(lines.join("\n"));
        }
    }
    // The instant-answer API is empty for most queries: real results from the HTML page.
    let body = client
        .post("https://html.duckduckgo.com/html/")
        .form(&[("q", query.as_str()), ("kp", ddg_safe_search())])
        .send()
        .await
        .map_err(|e| format!("error searching {query:?}: {e}"))?
        .text()
        .await
        .unwrap_or_default();
    let results = parse_ddg_html(&body, 6);
    Ok(if results.is_empty() {
        format!("no results for {query:?}; try web_fetch with a specific URL")
    } else {
        results.join("\n")
    })
}

pub async fn prayer_times(args: Value) -> Result<String, String> {
    let city = arg_str(&args, "city").trim().to_string();
    if city.is_empty() {
        return Ok("error: city is required".into());
    }
    let mut params = vec![("address".to_string(), city.clone())];
    if let Some(m) = args["method"].as_i64() {
        params.push(("method".into(), m.to_string()));
    }
    let data = get_json(http().get("https://api.aladhan.com/v1/timingsByAddress").query(&params))
        .await
        .map_err(|e| format!("error fetching prayer times for {city:?}: {e}"))?;
    let timings = &data["data"]["timings"];
    if !timings.is_object() {
        return Ok(format!("could not find prayer times for {city:?}"));
    }
    let names = [("Fajr", "الفجر"), ("Sunrise", "الشروق"), ("Dhuhr", "الظهر"), ("Asr", "العصر"), ("Maghrib", "المغرب"), ("Isha", "العشاء")];
    let parts: Vec<String> = names
        .iter()
        .filter_map(|(k, ar)| timings[k].as_str().map(|t| format!("{ar} {}", t.split(' ').next().unwrap_or(t))))
        .collect();
    let h = &data["data"]["date"]["hijri"];
    let hijri = if h.is_object() {
        format!(" — {} {} {}هـ", h["day"].as_str().unwrap_or(""), h["month"]["ar"].as_str().unwrap_or(""), h["year"].as_str().unwrap_or(""))
    } else {
        String::new()
    };
    Ok(format!("مواقيت الصلاة في {city}{hijri}: {}", parts.join("، ")))
}

fn currency_code(raw: &str) -> String {
    let aliases: &[(&str, &str)] = &[
        ("دولار", "USD"), ("دولار امريكي", "USD"), ("دولار أمريكي", "USD"), ("dollar", "USD"),
        ("يورو", "EUR"), ("euro", "EUR"), ("جنيه استرليني", "GBP"), ("استرليني", "GBP"),
        ("pound sterling", "GBP"), ("ريال سعودي", "SAR"), ("ريال", "SAR"), ("riyal", "SAR"),
        ("درهم اماراتي", "AED"), ("درهم إماراتي", "AED"), ("درهم", "AED"), ("dirham", "AED"),
        ("جنيه مصري", "EGP"), ("جنيه", "EGP"), ("دينار اردني", "JOD"), ("دينار أردني", "JOD"),
        ("دينار كويتي", "KWD"), ("دينار بحريني", "BHD"), ("دينار عراقي", "IQD"),
        ("دينار جزائري", "DZD"), ("دينار تونسي", "TND"), ("دينار ليبي", "LYD"), ("ريال قطري", "QAR"),
        ("ريال عماني", "OMR"), ("ريال يمني", "YER"), ("درهم مغربي", "MAD"), ("ليرة تركية", "TRY"),
        ("ليرة لبنانية", "LBP"), ("ليرة سورية", "SYP"), ("شيكل", "ILS"), ("ين", "JPY"), ("yen", "JPY"),
        ("يوان", "CNY"), ("yuan", "CNY"), ("روبية", "INR"), ("rupee", "INR"), ("روبل", "RUB"),
        ("ruble", "RUB"), ("بيتكوين", "BTC"),
    ];
    let text = raw.trim();
    aliases
        .iter()
        .find(|(k, _)| *k == text.to_lowercase() || *k == text)
        .map(|(_, v)| v.to_string())
        .unwrap_or_else(|| text.to_uppercase())
}

pub async fn currency_convert(args: Value) -> Result<String, String> {
    let amount = args["amount"].as_f64().or_else(|| arg_str(&args, "amount").parse().ok()).unwrap_or(1.0);
    let (src, dst) = (currency_code(&arg_str(&args, "from_currency")), currency_code(&arg_str(&args, "to_currency")));
    let iso = Regex::new(r"^[A-Z]{3}$").unwrap();
    if !iso.is_match(&src) || !iso.is_match(&dst) {
        return Ok("error: use ISO 4217 currency codes such as USD, EUR, SAR, EGP".into());
    }
    let data = get_json(http().get(format!("https://open.er-api.com/v6/latest/{src}")))
        .await
        .map_err(|e| format!("error fetching exchange rate: {e}"))?;
    if data["result"] != "success" {
        return Ok(format!("error: unknown currency {src}"));
    }
    let Some(rate) = data["rates"][&dst].as_f64() else {
        return Ok(format!("error: unknown currency {dst}"));
    };
    Ok(format!(
        "{amount} {src} = {:.2} {dst} (1 {src} = {rate:.4} {dst}; updated {})",
        amount * rate,
        data["time_last_update_utc"].as_str().unwrap_or("")
    ))
}

pub async fn wikipedia(args: Value) -> Result<String, String> {
    let topic = arg_str(&args, "topic").trim().to_string();
    if topic.is_empty() {
        return Ok("error: topic is required".into());
    }
    let mut lang = arg_str(&args, "lang").trim().to_lowercase();
    if lang != "ar" && lang != "en" {
        lang = if topic.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c)) { "ar".into() } else { "en".into() };
    }
    let base = format!("https://{lang}.wikipedia.org");
    let client = http();
    let found = get_json(client.get(format!("{base}/w/api.php")).query(&[
        ("action", "opensearch"), ("search", topic.as_str()), ("limit", "1"), ("namespace", "0"), ("format", "json"),
    ]))
    .await
    .map_err(|e| format!("error reading Wikipedia for {topic:?}: {e}"))?;
    let Some(title) = found[1][0].as_str() else {
        return Ok(format!("no Wikipedia article found for {topic:?}"));
    };
    let mut page_url = reqwest::Url::parse(&format!("{base}/api/rest_v1/page/summary/")).unwrap();
    page_url.path_segments_mut().unwrap().pop_if_empty().push(&title.replace(' ', "_"));
    let data = get_json(client.get(page_url))
        .await
        .map_err(|e| format!("error reading Wikipedia for {topic:?}: {e}"))?;
    let extract = data["extract"].as_str().unwrap_or("").trim().to_string();
    if extract.is_empty() {
        return Ok(format!("the article {title:?} has no summary"));
    }
    let page = data["content_urls"]["desktop"]["page"].as_str().unwrap_or("");
    let suffix = if page.is_empty() { String::new() } else { format!(" ({page})") };
    Ok(format!("{}: {extract}{suffix}", data["title"].as_str().unwrap_or(title)))
}

pub fn register(registry: &mut Registry, own_port: u16) {
    FORBIDDEN_PORTS.write().unwrap().push(own_port);
    registry.add(Tool::new("get_weather", "Current weather for a city (Open-Meteo).",
        schema(json!({"city": {"type": "string"}}), &["city"]), Risk::Read, get_weather).untrusted());
    registry.add(Tool::new("web_fetch", "Fetch a web page and return its text (16k characters max).",
        schema(json!({"url": {"type": "string"}}), &["url"]), Risk::Read, web_fetch)
        .with_assess(assess_fetch)
        .with_summary(|a| format!("قراءة الصفحة {}", arg_str(a, "url")))
        .untrusted());
    registry.add(Tool::new("web_search", "Search the web (DuckDuckGo) and return titles, snippets and links.",
        schema(json!({"query": {"type": "string"}}), &["query"]), Risk::Read, web_search).untrusted());
    registry.add(Tool::new("prayer_times", "Today's prayer times for a city, with the Hijri date.",
        schema(json!({"city": {"type": "string"}, "method": {"type": "integer"}}), &["city"]), Risk::Read, prayer_times).untrusted());
    registry.add(Tool::new("currency_convert", "Convert an amount between currencies (live rates).",
        schema(json!({"amount": {"type": "number"}, "from_currency": {"type": "string"}, "to_currency": {"type": "string"}}),
            &["from_currency", "to_currency"]), Risk::Read, currency_convert).untrusted());
    registry.add(Tool::new("wikipedia", "Summary of a Wikipedia article (Arabic or English).",
        schema(json!({"topic": {"type": "string"}, "lang": {"type": "string", "enum": ["ar", "en"]}}), &["topic"]),
        Risk::Read, wikipedia).untrusted());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_addresses_and_guards() {
        for ip in ["127.0.0.1", "10.1.2.3", "192.168.1.1", "100.64.0.1", "::1", "fd00::1", "fe80::1"] {
            assert!(is_private(&ip.parse().unwrap()), "{ip}");
        }
        assert!(!is_private(&"8.8.8.8".parse().unwrap()));
        assert!(is_metadata(&"169.254.169.254".parse().unwrap()));
        let local = assess_fetch(&json!({"url": "http://127.0.0.1:3000/"}));
        assert_eq!(local.risk, Risk::Write);
        assert!(assess_fetch(&json!({"url": "http://127.0.0.1:8765/"})).blocked);
        assert!(assess_fetch(&json!({"url": "http://169.254.169.254/latest"})).blocked);
        assert_eq!(currency_code("دولار"), "USD");
        assert_eq!(html_to_text("<p>a &amp; b</p><script>x</script>"), "a & b");
        let body = r#"<a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.org%2F">Example</a>
            <a class="result__snippet" href="x">Snip</a>"#;
        assert_eq!(parse_ddg_html(body, 5), vec!["- Example: Snip (https://example.org/)"]);
    }
}
