//! The network around this machine: the devices on it, the internet's speed, a site's
//! certificate, and Bluetooth devices nearby.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

use futures::StreamExt;
use regex::Regex;
use serde_json::{json, Value};

use super::exec::which;
use super::system::cmd;
use super::web::{assess_fetch, is_private};
use super::{arg_i64, arg_str, schema, Registry, Tool};
use crate::permissions::Risk;

const MAC_PREFIXES: &str = "/usr/share/nmap/nmap-mac-prefixes";
const SPEED: &str = "https://speed.cloudflare.com";
const DOWN_BYTES: usize = 25_000_000;
const UP_BYTES: usize = 10_000_000;

/// The interface that leads to the internet, and this machine's address on it.
async fn own_address() -> Result<(String, Ipv4Addr), String> {
    let out = cmd(&["ip", "-4", "route", "get", "1.1.1.1"], 5, None).await;
    let words: Vec<&str> = out.stdout.split_whitespace().collect();
    let after = |key: &str| words.iter().position(|w| *w == key).and_then(|i| words.get(i + 1)).copied();
    let (Some(device), Some(Ok(address))) = (after("dev"), after("src").map(str::parse)) else {
        return Err("not connected to a network".into());
    };
    Ok((device.to_string(), address))
}

/// `ip neigh`: address → MAC, for the neighbours that answered.
fn parse_neighbours(text: &str) -> BTreeMap<Ipv4Addr, String> {
    text.lines()
        .filter(|l| !l.ends_with("FAILED") && !l.ends_with("INCOMPLETE"))
        .filter_map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            let mac = words.iter().position(|w| *w == "lladdr").and_then(|i| words.get(i + 1))?;
            Some((words.first()?.parse().ok()?, mac.to_lowercase()))
        })
        .collect()
}

fn maker(mac: &str, prefixes: &str) -> String {
    let digits: String = mac.chars().filter(char::is_ascii_hexdigit).collect::<String>().to_uppercase();
    // The second digit says whether the address is the maker's or made up (phones do that).
    if digits.chars().nth(1).is_some_and(|c| "26AE".contains(c)) {
        return "a private address (usually a phone)".into();
    }
    let Some(prefix) = digits.get(..6) else { return String::new() };
    prefixes.lines().find_map(|l| l.strip_prefix(prefix).filter(|rest| rest.starts_with(' '))).unwrap_or("").trim().to_string()
}

async fn name_of(address: Ipv4Addr) -> String {
    let out = cmd(&["getent", "hosts", &address.to_string()], 3, None).await;
    out.stdout.split_whitespace().nth(1).unwrap_or("").to_string()
}

async fn devices(_: Value) -> Result<String, String> {
    let (interface, own) = own_address().await?;
    if !is_private(&IpAddr::V4(own)) {
        return Err(format!("{own} is a public address, not a home network: not scanned"));
    }
    let [a, b, c, _] = own.octets();
    // Asking for a connection is enough for the system to find the neighbour; whether the
    // port is open does not matter.
    futures::stream::iter((1..255u8).map(|last| Ipv4Addr::new(a, b, c, last)).filter(|ip| *ip != own))
        .for_each_concurrent(64, |ip| async move {
            let _ = tokio::time::timeout(Duration::from_millis(700), tokio::net::TcpStream::connect((ip, 80))).await;
        })
        .await;
    let found = parse_neighbours(&cmd(&["ip", "-4", "neigh", "show", "dev", &interface], 5, None).await.stdout);
    let gateway = cmd(&["ip", "-4", "route", "show", "default"], 5, None).await.stdout;
    let gateway = gateway.split_whitespace().nth(2).unwrap_or("").to_string();
    let prefixes = std::fs::read_to_string(MAC_PREFIXES).unwrap_or_default();
    let names = futures::future::join_all(found.keys().map(|ip| name_of(*ip))).await;
    let mut lines = vec![format!("{} other device(s) on {a}.{b}.{c}.0/24 ({interface}); this machine is {own}", found.len())];
    for ((ip, mac), name) in found.iter().zip(names) {
        let details = [if ip.to_string() == gateway { "the router".into() } else { String::new() }, name, maker(mac, &prefixes)];
        let details: Vec<String> = details.into_iter().filter(|d| !d.is_empty()).collect();
        lines.push(format!("- {ip}  {mac}  {}", details.join(" · ")).trim_end().to_string());
    }
    lines.push("(Sleeping devices may be missing.)".into());
    Ok(lines.join("\n"))
}

fn megabits(bytes: usize, time: Duration) -> f64 {
    bytes as f64 * 8.0 / 1_000_000.0 / time.as_secs_f64().max(0.001)
}

async fn speed(_: Value) -> Result<String, String> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
    let failed = |e: reqwest::Error| format!("speed test: {e}");
    let mut delays = vec![];
    for _ in 0..6 {
        let started = Instant::now();
        client.get(format!("{SPEED}/__down?bytes=0")).send().await.map_err(failed)?;
        delays.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    delays.remove(0); // the first one also opened the connection
    delays.sort_by(f64::total_cmp);

    let started = Instant::now();
    let response = client.get(format!("{SPEED}/__down?bytes={DOWN_BYTES}")).send().await.and_then(reqwest::Response::error_for_status).map_err(failed)?;
    let mut body = response.bytes_stream();
    let mut received = 0;
    // A slow line gives its answer after 15 seconds too.
    while let Some(chunk) = body.next().await {
        received += chunk.map_err(failed)?.len();
        if started.elapsed() > Duration::from_secs(15) {
            break;
        }
    }
    let down = megabits(received, started.elapsed());

    let started = Instant::now();
    // Sized from the download, so that a slow line does not wait a minute.
    let upload = ((down * 1_000_000.0 / 8.0) as usize).clamp(500_000, UP_BYTES);
    let sent = client.post(format!("{SPEED}/__up")).body(vec![0u8; upload]).send().await.and_then(reqwest::Response::error_for_status);
    let up = match sent {
        Ok(_) => format!("{:.0} Mbit/s", megabits(upload, started.elapsed())),
        Err(e) => format!("not measured ({e})"),
    };
    Ok(format!("download: {down:.0} Mbit/s\nupload: {up}\ndelay: {:.0} ms (to Cloudflare's nearest servers)", delays[delays.len() / 2]))
}

/// "example.com", "example.com:8443" or a whole address → (host, port).
fn site(raw: &str) -> Result<(String, u16), String> {
    let raw = raw.trim();
    let url = if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
    let url = reqwest::Url::parse(&url).map_err(|_| format!("{raw:?} is not a site"))?;
    let host = url.host_str().unwrap_or("").trim_start_matches('[').trim_end_matches(']').to_string();
    if host.is_empty() || host.starts_with('-') {
        return Err(format!("{raw:?} is not a site"));
    }
    Ok((host, url.port().unwrap_or(443)))
}

fn days_left(end: &str) -> Option<i64> {
    let end = chrono::NaiveDateTime::parse_from_str(end.trim().trim_end_matches(" GMT"), "%b %e %H:%M:%S %Y").ok()?;
    Some((end.and_utc() - chrono::Utc::now()).num_days())
}

async fn certificate(args: Value) -> Result<String, String> {
    let (host, port) = site(&arg_str(&args, "site"))?;
    let target = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    let shake = cmd(&["openssl", "s_client", "-connect", &target, "-servername", &host, "-verify_hostname", &host], 20, Some("")).await;
    let pem = shake.stdout.find("-----BEGIN CERTIFICATE-----").zip(shake.stdout.find("-----END CERTIFICATE-----"))
        .map(|(from, to)| format!("{}-----END CERTIFICATE-----\n", &shake.stdout[from..to]));
    let Some(pem) = pem else {
        return Err(format!("{target} gave no certificate: {}", shake.stderr.lines().last().unwrap_or("no answer")));
    };
    let details = cmd(&["openssl", "x509", "-noout", "-subject", "-issuer", "-startdate", "-enddate", "-ext", "subjectAltName"], 10, Some(&pem)).await;
    let field = |name: &str| details.stdout.lines().find_map(|l| l.strip_prefix(name)).unwrap_or("").trim().to_string();
    let end = field("notAfter=");
    let left = match days_left(&end) {
        Some(days) if days < 0 => format!("EXPIRED {} day(s) ago", -days),
        Some(days) if days < 14 => format!("ends in {days} day(s): renew it now"),
        Some(days) => format!("{days} days left"),
        None => String::new(),
    };
    let verdict = Regex::new(r"Verify return code: \d+ \(([^)]*)\)").ok()
        .and_then(|re| re.captures_iter(&shake.stdout).last().map(|c| c[1].to_string())).unwrap_or_else(|| "unknown".into());
    let protocol = Regex::new(r"(?m)(TLSv1(?:\.\d)?|SSLv3), Cipher is (\S+)").ok()
        .and_then(|re| re.captures(&shake.stdout).map(|c| format!("{} · {}", &c[1], &c[2]))).unwrap_or_default();
    let names = details.stdout.lines().find(|l| l.trim().starts_with("DNS:")).unwrap_or("").trim().chars().take(300).collect::<String>();
    Ok(format!("{target}\ntrusted: {}\nvalid until: {end} ({left})\nfor: {}\nnames: {names}\nissued by: {}\nconnection: {protocol}",
        if verdict == "ok" { "yes".into() } else { format!("NO — {verdict}") }, field("subject="), field("issuer=")))
}

/// What `bluetoothctl scan on` printed: address → (name, strongest signal).
fn parse_bluetooth(text: &str) -> BTreeMap<String, (String, Option<i64>)> {
    let colours = Regex::new(r"\x1b\[[0-9;]*[A-Za-z]|[\x01\x02]").unwrap();
    let line = Regex::new(r"\[(NEW|CHG)\] Device ((?:[0-9A-F]{2}:){5}[0-9A-F]{2}) (.+)").unwrap();
    let signal = Regex::new(r"^RSSI: .*?(-\d+)\)?$").unwrap();
    let mut found: BTreeMap<String, (String, Option<i64>)> = BTreeMap::new();
    for caps in text.lines().filter_map(|l| line.captures(&colours.replace_all(l, "")).map(|c| (c[1].to_string(), c[2].to_string(), c[3].trim().to_string()))) {
        let (event, address, rest) = caps;
        let device = found.entry(address.clone()).or_default();
        if let Some(value) = signal.captures(&rest).and_then(|c| c[1].parse().ok()) {
            device.1 = Some(device.1.map_or(value, |v: i64| v.max(value)));
        } else if let Some(name) = rest.strip_prefix("Name: ") {
            device.0 = name.to_string();
        } else if event == "NEW" && rest != address.replace(':', "-") {
            device.0 = rest;
        }
    }
    found
}

/// An adapter that was just switched on takes a moment to say so.
async fn bluetooth_is_on() -> bool {
    for pause in [0, 500, 1000, 2000] {
        tokio::time::sleep(Duration::from_millis(pause)).await;
        if cmd(&["bluetoothctl", "show"], 10, None).await.stdout.contains("Powered: yes") {
            return true;
        }
    }
    false
}

async fn bluetooth(args: Value) -> Result<String, String> {
    if which("bluetoothctl").is_none() {
        return Err("bluetoothctl is not installed (sudo apt install bluez)".into());
    }
    let seconds = arg_i64(&args, "seconds", 10).clamp(5, 30);
    if !bluetooth_is_on().await {
        return Err("Bluetooth is off (turn it on with set_radio)".into());
    }
    let out = cmd(&["bluetoothctl", "--timeout", &seconds.to_string(), "scan", "on"], seconds as u64 + 10, None).await;
    let known = cmd(&["bluetoothctl", "devices", "Paired"], 10, None).await.stdout;
    let found = parse_bluetooth(&out.stdout);
    if found.is_empty() {
        return Ok("no Bluetooth devices nearby".into());
    }
    let mut rows: Vec<_> = found.into_iter().collect();
    rows.sort_by_key(|(_, (_, signal))| -signal.unwrap_or(-200));
    let total = rows.len();
    let mut lines = vec![format!("{total} Bluetooth device(s) nearby, the strongest signal (closest) first:")];
    lines.extend(rows.into_iter().take(40).map(|(address, (name, signal))| {
        let name = if name.is_empty() { "(no name)".into() } else { name };
        let signal = signal.map(|s| format!(" · {s} dBm")).unwrap_or_default();
        format!("- {name}  {address}{signal}{}", if known.contains(&address) { " · paired with this computer" } else { "" })
    }));
    Ok(lines.join("\n"))
}

pub fn register(registry: &mut Registry) {
    let empty = schema(json!({}), &[]);
    registry.add(Tool::new("lan_devices", "The devices on the user's own home network: address, name, maker. Who is on my Wi-Fi.",
        empty.clone(), Risk::Write, devices)
        .with_summary(|_| "البحث عن الأجهزة المتصلة بشبكتك".into()).untrusted().tags(&["security"]));
    registry.add(Tool::new("speed_test", "Measure the internet connection: download, upload and delay (uses up to 35 MB).",
        empty, Risk::Safe, speed).tags(&["web"]));
    registry.add(Tool::new("site_certificate", "Check a site's TLS certificate: whether it is trusted, when it ends, who issued it.",
        schema(json!({"site": {"type": "string", "description": "example.com or example.com:8443"}}), &["site"]), Risk::Read, certificate)
        .with_assess(|a| match site(&arg_str(a, "site")) {
            // The same rules as reading a page there.
            Ok((host, port)) => assess_fetch(&json!({"url": if host.contains(':') { format!("https://[{host}]:{port}/") } else { format!("https://{host}:{port}/") }})),
            Err(_) => super::Assessment::of(Risk::Read),
        })
        .untrusted().tags(&["security"]));
    registry.add(Tool::new("bluetooth_scan", "Bluetooth devices nearby, the closest first (about 10 seconds).",
        schema(json!({"seconds": {"type": "integer", "default": 10}}), &[]), Risk::Safe, bluetooth)
        .untrusted().tags(&["security"]));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_and_makers() {
        let text = "192.168.1.1 lladdr A0:B1:C2:00:00:01 REACHABLE\n192.168.1.7 FAILED\n192.168.1.9 lladdr 5e:00:00:00:00:02 STALE\n";
        let found = parse_neighbours(text);
        assert_eq!(found.len(), 2);
        let prefixes = "# comment\nA0B1C2 Acme Routers\n";
        assert_eq!(maker(&found[&Ipv4Addr::new(192, 168, 1, 1)], prefixes), "Acme Routers");
        assert!(maker(&found[&Ipv4Addr::new(192, 168, 1, 9)], prefixes).contains("private"));
        assert_eq!(maker("00:00:00:00:00:00", prefixes), "");
    }

    #[test]
    fn sites_are_parsed() {
        assert_eq!(site("example.com").unwrap(), ("example.com".into(), 443));
        assert_eq!(site("https://example.com:8443/x").unwrap(), ("example.com".into(), 8443));
        assert!(site("-proxy").is_err() && site("").is_err());
        assert!(days_left("Jan  1 00:00:00 2020 GMT").unwrap() < 0);
        assert!(days_left("Jan 11 00:00:00 2090 GMT").unwrap() > 0);
    }

    #[test]
    fn bluetooth_lines() {
        let text = "Discovery started\n[\x1b[0;92mNEW\x1b[0m] Device AA:BB:CC:DD:EE:01 Galaxy Buds\n\
            [NEW] Device AA:BB:CC:DD:EE:02 AA-BB-CC-DD-EE-02\n[CHG] Device AA:BB:CC:DD:EE:01 RSSI: 0xffffffc4 (-60)\n\
            [CHG] Device AA:BB:CC:DD:EE:01 RSSI: -48\n[CHG] Device AA:BB:CC:DD:EE:02 Name: Mi Band\n";
        let found = parse_bluetooth(text);
        assert_eq!(found["AA:BB:CC:DD:EE:01"], ("Galaxy Buds".into(), Some(-48)));
        assert_eq!(found["AA:BB:CC:DD:EE:02"], ("Mi Band".into(), None));
    }
}
