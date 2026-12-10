//! Defensive security tools: host posture, exposure, threat intel and analysis helpers.
//!
//! Everything here detects and analyses. Active probing (`port_scan`) is limited by the
//! permission engine: loopback runs at once, LAN targets need a confirmation, and public
//! targets count as dangerous, because they must be systems the user may test.

use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use futures::StreamExt;
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::digest::DynDigest;
use tokio::io::AsyncReadExt;

use super::exec::run;
use super::paths::resolve_path;
use super::{arg_bool, arg_str, schema, Assessment, Registry, Tool};
use crate::permissions::{PermissionManager, Risk};

const USER_AGENT: &str = "Jarvis/0.1 (local security assistant)";
const MAX_SCAN_PORTS: usize = 4096;

/// Ports that should almost never be reachable from the network on a workstation.
fn risky_port(port: u16) -> Option<&'static str> {
    Some(match port {
        21 => "FTP (cleartext credentials)",
        23 => "Telnet (cleartext shell)",
        69 => "TFTP",
        111 => "rpcbind",
        135 => "MS-RPC",
        139 => "NetBIOS/SMB",
        445 => "SMB",
        1433 => "MSSQL",
        2375 => "Docker API without TLS (root-equivalent)",
        2376 => "Docker API",
        3306 => "MySQL",
        3389 => "RDP",
        5432 => "PostgreSQL",
        5900 | 5901 => "VNC",
        6379 => "Redis (often unauthenticated)",
        8765 => "Jarvis dashboard (can run shell commands)",
        9200 => "Elasticsearch",
        11211 => "Memcached",
        11434 => "Ollama API (unauthenticated model access)",
        27017 => "MongoDB",
        _ => return None,
    })
}

const SERVICES: &[(u16, &str)] = &[
    (20, "ftp-data"), (21, "ftp"), (22, "ssh"), (23, "telnet"), (25, "smtp"), (53, "dns"),
    (67, "dhcp"), (69, "tftp"), (80, "http"), (110, "pop3"), (111, "rpcbind"), (123, "ntp"),
    (135, "msrpc"), (137, "netbios-ns"), (139, "netbios"), (143, "imap"), (161, "snmp"),
    (389, "ldap"), (443, "https"), (445, "smb"), (465, "smtps"), (514, "syslog"),
    (587, "submission"), (631, "ipp"), (636, "ldaps"), (853, "dns-over-tls"), (993, "imaps"),
    (995, "pop3s"), (1080, "socks"), (1194, "openvpn"), (1433, "mssql"), (1521, "oracle"),
    (1883, "mqtt"), (2049, "nfs"), (2375, "docker"), (2376, "docker-tls"), (3000, "dev-http"),
    (3306, "mysql"), (3389, "rdp"), (5000, "dev-http"), (5353, "mdns"), (5432, "postgresql"),
    (5672, "amqp"), (5900, "vnc"), (6379, "redis"), (6443, "kube-api"), (8000, "http-alt"),
    (8080, "http-proxy"), (8443, "https-alt"), (8765, "jarvis"), (8888, "http-alt"),
    (9000, "http-alt"), (9090, "prometheus"), (9200, "elasticsearch"), (11211, "memcached"),
    (11434, "ollama"), (27017, "mongodb"), (51820, "wireguard"),
];

fn service(port: u16) -> &'static str {
    SERVICES.iter().find(|(p, _)| *p == port).map_or("", |(_, name)| name)
}

const SEVERITIES: [(&str, u32); 5] = [("critical", 30), ("high", 18), ("medium", 8), ("low", 3), ("info", 0)];

fn severity_rank(severity: &str) -> usize {
    SEVERITIES.iter().position(|(name, _)| *name == severity).unwrap_or(SEVERITIES.len())
}

// ---------------------------------------------------------------- addresses

/// Split an `ss` endpoint like `[::]:22` or `127.0.0.53%lo:53`.
pub fn split_endpoint(endpoint: &str) -> (String, Option<u16>) {
    let (host, port) = endpoint.rsplit_once(':').unwrap_or(("", endpoint));
    // The zone comes after the brackets: `[fe80::1]%eth0`.
    let host = host.split('%').next().unwrap_or_default();
    let host = host.trim_matches(|c| c == '[' || c == ']').to_string();
    (host, port.parse().ok())
}

/// loopback | any | private | multicast | public | unknown.
pub fn classify_address(host: &str) -> &'static str {
    if matches!(host, "*" | "0.0.0.0" | "::" | "") {
        return "any";
    }
    let Ok(ip) = host.strip_prefix("::ffff:").unwrap_or(host).parse::<IpAddr>() else {
        return "unknown";
    };
    if ip.is_loopback() {
        "loopback"
    } else if ip.is_multicast() {
        "multicast"
    } else if ip.is_unspecified() {
        "any"
    } else if is_private(&ip) {
        "private"
    } else {
        "public"
    }
}

/// Python's `is_private or is_link_local`: the reserved, documentation and local ranges.
fn is_private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || a == 0
                || a >= 240
                || (a == 198 && (b & 0xfe) == 18)
                || (a == 192 && b == 0 && c == 0)
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
                || (first == 0x2001 && v6.segments()[1] == 0x0db8)
                || (first == 0x2001 && v6.segments()[1] < 0x0200)
        }
    }
}

fn process_name(column: &str) -> String {
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\(\("([^"]+)""#).unwrap());
    NAME.captures(column).map_or_else(String::new, |c| c[1].to_string())
}

// ------------------------------------------------------------------ posture

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Socket {
    pub proto: String,
    pub host: String,
    pub port: u16,
    pub scope: &'static str,
    pub service: &'static str,
    pub process: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Connection {
    pub proto: String,
    pub local: String,
    pub peer_host: String,
    pub peer_port: Option<u16>,
    pub scope: &'static str,
    pub service: &'static str,
    pub process: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub severity: &'static str,
    pub title: String,
    pub detail: String,
    pub fix: String,
}

impl Finding {
    fn new(severity: &'static str, title: impl Into<String>, detail: impl Into<String>, fix: impl Into<String>) -> Self {
        Self { severity, title: title.into(), detail: detail.into(), fix: fix.into() }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Ssh {
    pub listening: bool,
    pub permit_root_login: String,
    pub password_auth: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Posture {
    pub score: u32,
    pub level: &'static str,
    pub listening: Vec<Socket>,
    pub connections: usize,
    pub external_connections: usize,
    pub firewall: String,
    pub ssh: Ssh,
    pub failed_logins_24h: usize,
    pub sudo_failures_24h: usize,
    pub findings: Vec<Finding>,
    pub checked_at: f64,
}

pub fn threat_level(score: u32) -> &'static str {
    match score {
        90.. => "LOW",
        75.. => "GUARDED",
        55.. => "ELEVATED",
        35.. => "HIGH",
        _ => "CRITICAL",
    }
}

pub fn score_findings(findings: &[Finding]) -> u32 {
    let lost: u32 = findings
        .iter()
        .map(|f| SEVERITIES.iter().find(|(name, _)| *name == f.severity).map_or(0, |(_, w)| *w))
        .sum();
    100u32.saturating_sub(lost)
}

pub fn parse_listening(output: &str) -> Vec<Socket> {
    let mut sockets = Vec::new();
    let mut seen = BTreeSet::new();
    for line in output.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        let (host, Some(port)) = split_endpoint(parts[4]) else { continue };
        let scope = classify_address(&host);
        if scope == "multicast" {
            continue;
        }
        let place = if matches!(scope, "any" | "loopback") { scope.to_string() } else { host.clone() };
        if !seen.insert((parts[0].to_string(), place, port)) {
            continue;
        }
        let process = if parts.len() > 6 { process_name(&parts[6..].join(" ")) } else { String::new() };
        sockets.push(Socket { proto: parts[0].into(), host, port, scope, service: service(port), process });
    }
    sockets.sort_by(|a, b| (a.scope == "loopback", &a.proto, a.port).cmp(&(b.scope == "loopback", &b.proto, b.port)));
    sockets
}

pub fn parse_connections(output: &str) -> Vec<Connection> {
    let mut rows = Vec::new();
    for line in output.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        // With "state established" ss leaves out the State column.
        let offset = usize::from(!parts[1].chars().all(|c| c.is_ascii_digit()) || parts[1].is_empty());
        let (Some(local), Some(peer)) = (parts.get(3 + offset), parts.get(4 + offset)) else { continue };
        let (local_host, local_port) = split_endpoint(local);
        let (peer_host, peer_port) = split_endpoint(peer);
        let local_port = local_port.map_or("None".to_string(), |p| p.to_string());
        rows.push(Connection {
            proto: parts[0].into(),
            local: format!("{local_host}:{local_port}"),
            scope: classify_address(&peer_host),
            service: service(peer_port.unwrap_or(0)),
            process: process_name(&parts.get(5 + offset..).unwrap_or_default().join(" ")),
            peer_host,
            peer_port,
        });
    }
    rows
}

/// sshd's options before the first `Match` block, keys and values in lower case.
pub fn parse_sshd_config(text: &str) -> HashMap<String, String> {
    let mut options = HashMap::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line.to_lowercase().starts_with("match ") {
            break; // options after Match blocks are conditional
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        options.entry(key.to_lowercase()).or_insert_with(|| value.trim().to_lowercase());
    }
    options
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

async fn firewall_state() -> String {
    let ufw_installed = match std::fs::read_to_string("/etc/ufw/ufw.conf") {
        Ok(text) => {
            if text.lines().any(|l| l.trim_start().strip_prefix("ENABLED").is_some_and(|r| r.trim_start().strip_prefix('=').is_some_and(|v| v.trim_start().starts_with("yes")))) {
                return "ufw: enabled".into();
            }
            true
        }
        Err(_) => false,
    };
    for unit in ["firewalld", "nftables"] {
        let out = run(&argv(&["systemctl", "is-active", unit]), Duration::from_secs(5), None, None, None).await;
        if out.code == 0 && out.stdout.trim() == "active" {
            return format!("{unit}: active");
        }
    }
    if ufw_installed { "ufw: disabled" } else { "none detected" }.into()
}

async fn journal_count(comm: &str, patterns: &[&str]) -> usize {
    let filter = format!("_COMM={comm}");
    let words = ["journalctl", "-q", "--no-pager", "--since=-24h", "-o", "cat", &filter];
    let out = run(&argv(&words), Duration::from_secs(15), None, None, None).await;
    if out.code != 0 {
        return 0;
    }
    out.stdout.lines().filter(|line| patterns.iter().any(|p| line.contains(p))).count()
}

fn in_docker_group() -> bool {
    let Ok(groups) = std::fs::read_to_string("/etc/group") else { return false };
    let Some(docker) = groups.lines().find_map(|line| {
        let mut fields = line.split(':');
        (fields.next() == Some("docker")).then(|| fields.nth(1)?.parse::<libc::gid_t>().ok()).flatten()
    }) else {
        return false;
    };
    let mut ids = vec![0 as libc::gid_t; 256];
    // SAFETY: the buffer holds `ids.len()` entries, and getgroups writes at most that many.
    let count = unsafe { libc::getgroups(ids.len() as i32, ids.as_mut_ptr()) };
    count > 0 && ids[..count as usize].contains(&docker)
}

pub async fn collect_posture(jarvis_host: &str, permission_mode: &str) -> Posture {
    let mut findings = Vec::new();
    let wait = Duration::from_secs(8);
    let out = run(&argv(&["ss", "-tulnpH"]), wait, None, None, None).await;
    let listening = if out.code == 0 { parse_listening(&out.stdout) } else { vec![] };
    let out = run(&argv(&["ss", "-tunpH", "state", "established"]), wait, None, None, None).await;
    let connections = if out.code == 0 { parse_connections(&out.stdout) } else { vec![] };

    let firewall = firewall_state().await;
    let exposed: Vec<&Socket> =
        listening.iter().filter(|s| s.proto == "tcp" && matches!(s.scope, "any" | "private")).collect();
    if matches!(firewall.as_str(), "none detected" | "ufw: disabled") {
        findings.push(Finding::new(
            if exposed.is_empty() { "medium" } else { "high" },
            "No active host firewall",
            format!("{} TCP service(s) listen on network interfaces.", exposed.len()),
            "sudo ufw default deny incoming && sudo ufw enable",
        ));
    }

    let firewalled = firewall.ends_with("enabled") || firewall.ends_with("active");
    let mut reported = BTreeSet::new();
    for sock in &exposed {
        let Some(what) = risky_port(sock.port) else { continue };
        if !reported.insert(sock.port) {
            continue;
        }
        let mut severity = if matches!(sock.port, 23 | 2375 | 8765) { "critical" } else { "high" };
        let host = if sock.host.is_empty() { "*" } else { &sock.host };
        let mut detail = format!("{what} on {host}");
        if !sock.process.is_empty() {
            detail.push_str(&format!(" ({})", sock.process));
        }
        if firewalled {
            severity = if severity == "critical" { "high" } else { "medium" };
            detail.push_str("; a firewall is active, verify it blocks this port");
        }
        findings.push(Finding::new(
            severity,
            format!("Risky service listening on the network: {}/tcp", sock.port),
            detail,
            "Bind it to 127.0.0.1 or deny it in the firewall.",
        ));
    }
    let others: BTreeSet<u16> =
        exposed.iter().map(|s| s.port).filter(|p| risky_port(*p).is_none() && *p != 22).collect();
    if !others.is_empty() {
        let listed: Vec<String> = others.iter().take(10).map(u16::to_string).collect();
        findings.push(Finding::new(
            "low",
            format!("{} other network-facing TCP service(s)", others.len()),
            format!("ports {}", listed.join(", ")),
            "Confirm each one is needed; close or firewall the rest.",
        ));
    }

    let options = std::fs::read_to_string("/etc/ssh/sshd_config").map(|t| parse_sshd_config(&t)).unwrap_or_default();
    let option = |key: &str, default: &str| options.get(key).cloned().unwrap_or_else(|| default.into());
    let ssh = Ssh {
        listening: exposed.iter().any(|s| s.port == 22),
        permit_root_login: option("permitrootlogin", "prohibit-password"),
        password_auth: option("passwordauthentication", "yes"),
    };
    if ssh.listening {
        if ssh.permit_root_login == "yes" {
            findings.push(Finding::new(
                "high",
                "SSH allows direct root login",
                "PermitRootLogin yes",
                "Set 'PermitRootLogin no' in /etc/ssh/sshd_config and reload sshd.",
            ));
        }
        if ssh.password_auth == "yes" {
            findings.push(Finding::new(
                "medium",
                "SSH accepts passwords",
                "Brute-force exposure.",
                "Use keys and set 'PasswordAuthentication no'.",
            ));
        }
    }

    let failed_logins = journal_count("sshd", &["Failed password", "Invalid user", "authentication failure"]).await;
    let sudo_failures = journal_count("sudo", &["authentication failure", "incorrect password"]).await;
    if failed_logins >= 20 {
        findings.push(Finding::new(
            if failed_logins >= 200 { "high" } else { "medium" },
            "SSH brute-force activity",
            format!("{failed_logins} failed SSH logins in 24h."),
            "Install fail2ban / CrowdSec and disable password auth.",
        ));
    }
    if sudo_failures >= 3 {
        findings.push(Finding::new(
            "medium",
            "Repeated sudo failures",
            format!("{sudo_failures} failed sudo attempts in 24h."),
            "Check 'journalctl _COMM=sudo' for who tried.",
        ));
    }

    use std::os::unix::fs::PermissionsExt;
    if std::fs::metadata("/etc/shadow").is_ok_and(|m| m.permissions().mode() & 0o004 != 0) {
        findings.push(Finding::new("critical", "/etc/shadow is world-readable", "Password hashes exposed.", "sudo chmod 640 /etc/shadow"));
    }
    if Path::new("/var/run/reboot-required").exists() {
        findings.push(Finding::new("low", "Reboot required", "Kernel or libraries were updated.", "Reboot."));
    }
    if in_docker_group() {
        findings.push(Finding::new(
            "info",
            "User is in the docker group",
            "docker group membership is root-equivalent.",
            "Use rootless Docker if this account may be compromised.",
        ));
    }
    if !matches!(jarvis_host, "127.0.0.1" | "localhost" | "::1") {
        findings.push(Finding::new(
            "critical",
            "Jarvis dashboard is bound to the network",
            format!("server.host = {jarvis_host}; anyone on the network could drive tools."),
            "Set [server] host = \"127.0.0.1\".",
        ));
    }
    if permission_mode == "full" {
        findings.push(Finding::new(
            "medium",
            "Jarvis permission mode is 'full'",
            "Destructive tools run without confirmation.",
            "Switch to balanced or strict.",
        ));
    }

    findings.sort_by_key(|f| severity_rank(f.severity));
    let score = score_findings(&findings);
    Posture {
        score,
        level: threat_level(score),
        connections: connections.len(),
        external_connections: connections.iter().filter(|c| c.scope == "public").count(),
        listening,
        firewall,
        ssh,
        failed_logins_24h: failed_logins,
        sudo_failures_24h: sudo_failures,
        findings,
        checked_at: crate::events::now(),
    }
}

pub fn format_posture(posture: &Posture) -> String {
    let facing = posture.listening.iter().filter(|s| s.scope != "loopback").count();
    let mut lines = vec![
        format!("SECURITY POSTURE: {}/100 · threat level {}", posture.score, posture.level),
        format!("firewall: {}", posture.firewall),
        format!("listening: {} sockets ({facing} network-facing)", posture.listening.len()),
        format!("connections: {} established ({} to public IPs)", posture.connections, posture.external_connections),
        format!("ssh failed logins (24h): {} · sudo failures: {}", posture.failed_logins_24h, posture.sudo_failures_24h),
    ];
    if posture.findings.is_empty() {
        lines.push("no findings".into());
    } else {
        lines.push("findings:".into());
        for f in &posture.findings {
            let fix = if f.fix.is_empty() { String::new() } else { format!(" → fix: {}", f.fix) };
            lines.push(format!("[{}] {}: {}{fix}", f.severity.to_uppercase(), f.title, f.detail));
        }
    }
    let exposed: Vec<&Socket> = posture.listening.iter().filter(|s| s.scope != "loopback").take(15).collect();
    if !exposed.is_empty() {
        lines.push("network-facing sockets:".into());
        for s in exposed {
            let host = if s.host.is_empty() { "*" } else { &s.host };
            let label = if s.service.is_empty() { "?" } else { s.service };
            let process = if s.process.is_empty() { String::new() } else { format!(" [{}]", s.process) };
            lines.push(format!("  {} {host}:{} {label}{process}", s.proto, s.port));
        }
    }
    lines.join("\n")
}

/// The posture for the dashboard, kept two minutes because it runs several programs.
pub struct PostureCache {
    host: String,
    permissions: PermissionManager,
    last: tokio::sync::Mutex<Option<(Instant, Value)>>,
}

impl PostureCache {
    pub fn new(host: &str, permissions: PermissionManager) -> Self {
        Self { host: host.into(), permissions, last: tokio::sync::Mutex::new(None) }
    }

    pub async fn status(&self, refresh: bool) -> Value {
        let mut last = self.last.lock().await;
        if let Some((at, data)) = last.as_ref() {
            if !refresh && at.elapsed() < Duration::from_secs(120) {
                return data.clone();
            }
        }
        let posture = collect_posture(&self.host, &self.permissions.mode()).await;
        let data = serde_json::to_value(&posture).unwrap_or_default();
        *last = Some((Instant::now(), data.clone()));
        data
    }
}

// ---------------------------------------------------------------- port scan

pub fn parse_ports(spec: &str) -> Result<Vec<u16>, String> {
    let text = spec.trim().to_lowercase();
    if matches!(text.as_str(), "top" | "common" | "") {
        return Ok(SERVICES.iter().map(|(p, _)| *p).collect());
    }
    let number = |s: &str| s.trim().parse::<i64>().map_err(|_| format!("invalid port: {s:?}"));
    let mut ports = BTreeSet::new();
    for chunk in text.split(',').map(str::trim).filter(|c| !c.is_empty()) {
        if let Some((start, end)) = chunk.split_once('-') {
            let (mut lo, mut hi) = (number(start)?, number(end)?);
            if lo > hi {
                std::mem::swap(&mut lo, &mut hi);
            }
            for port in lo.max(1)..=hi.min(65535) {
                ports.insert(port);
                if ports.len() > MAX_SCAN_PORTS {
                    break;
                }
            }
        } else {
            ports.insert(number(chunk)?);
        }
        if ports.len() > MAX_SCAN_PORTS {
            return Err(format!("at most {MAX_SCAN_PORTS} ports per scan"));
        }
    }
    Ok(ports.into_iter().filter(|p| (1..65536).contains(p)).map(|p| p as u16).collect())
}

pub fn scan_risk(args: &Value) -> Risk {
    let target = arg_str(args, "target").trim().to_lowercase();
    if matches!(target.as_str(), "localhost" | "127.0.0.1" | "::1") {
        return Risk::Read;
    }
    match classify_address(&target) {
        "loopback" => Risk::Read,
        "private" => Risk::Write,
        _ => Risk::Dangerous, // public addresses and host names: only authorised targets
    }
}

/// Python's `str.isprintable`, close enough: no control, separator or invisible format marks.
fn printable(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    !(c.is_control()
        || c.is_whitespace()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}'))
}

async fn probe(address: IpAddr, port: u16, timeout: Duration) -> Option<(u16, String)> {
    let connect = tokio::net::TcpStream::connect((address, port));
    let mut stream = tokio::time::timeout(timeout, connect).await.ok()?.ok()?;
    let mut buffer = [0u8; 160];
    let mut banner = String::new();
    if let Ok(Ok(read)) = tokio::time::timeout(Duration::from_millis(700), stream.read(&mut buffer)).await {
        let text = String::from_utf8_lossy(&buffer[..read]);
        let line: String = text.trim().lines().next().unwrap_or_default().chars().take(90).collect();
        let count = line.chars().count();
        // Binary handshakes (MySQL, TLS…) are noise: keep only readable banners.
        if count >= 4 && line.chars().filter(|c| printable(*c)).count() as f64 / count as f64 > 0.9 {
            banner = line;
        }
    }
    Some((port, banner))
}

pub async fn tcp_connect_scan(address: IpAddr, ports: &[u16]) -> Vec<(u16, String)> {
    let mut found: Vec<(u16, String)> = futures::stream::iter(ports.iter().copied())
        .map(|port| probe(address, port, Duration::from_millis(800)))
        .buffer_unordered(256)
        .filter_map(|r| async move { r })
        .collect()
        .await;
    found.sort();
    found
}

async fn port_scan(args: Value) -> Result<String, String> {
    let target = arg_str(&args, "target").trim().to_string();
    if target.is_empty() {
        return Err("target is required".into());
    }
    let ports = parse_ports(&arg_str(&args, "ports"))?;
    let address = tokio::net::lookup_host((target.as_str(), 0))
        .await
        .map_err(|e| format!("cannot resolve {target}: {e}"))?
        .next()
        .ok_or_else(|| format!("cannot resolve {target}"))?
        .ip();
    let started = Instant::now();
    let open = tcp_connect_scan(address, &ports).await;
    let header = format!(
        "TCP connect scan of {target} ({address}) · {} ports · {:.1}s · {} open",
        ports.len(),
        started.elapsed().as_secs_f64(),
        open.len()
    );
    if open.is_empty() {
        return Ok(format!("{header}\nno open ports found (filtered or closed)"));
    }
    let mut lines = vec![header];
    for (port, banner) in open {
        let name = match service(port) { "" => "unknown", name => name };
        let extra = if banner.is_empty() { String::new() } else { format!("  banner: {banner}") };
        let warn = risky_port(port).map_or(String::new(), |w| format!("  ⚠ {w}"));
        lines.push(format!("  {port}/tcp open  {name}{extra}{warn}"));
    }
    Ok(lines.join("\n"))
}

// -------------------------------------------------------------- connections

pub fn format_connections(rows: &[Connection], external_only: bool) -> String {
    let rows: Vec<&Connection> = rows.iter().filter(|r| !external_only || r.scope == "public").collect();
    if rows.is_empty() {
        return "no established connections".into();
    }
    let mut by_process: Vec<(String, usize)> = Vec::new();
    for row in &rows {
        let name = if row.process.is_empty() { "?" } else { &row.process };
        match by_process.iter_mut().find(|(n, _)| n == name) {
            Some(entry) => entry.1 += 1,
            None => by_process.push((name.to_string(), 1)),
        }
    }
    by_process.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    let summary: Vec<String> = by_process.iter().take(8).map(|(n, c)| format!("{n}×{c}")).collect();
    let mut lines = vec![format!("{} established connections · by process: {}", rows.len(), summary.join(", "))];
    for row in rows.iter().take(40) {
        let name = if row.service.is_empty() { String::new() } else { format!(" {}", row.service) };
        let usual = matches!(row.peer_port, Some(53 | 80 | 443 | 853 | 993 | 5228));
        let flag = if row.scope == "public" && !usual { "  ← unusual port" } else { "" };
        let process = if row.process.is_empty() { "?" } else { &row.process };
        let port = row.peer_port.map_or("None".into(), |p| p.to_string());
        lines.push(format!("  {} {process} → {}:{port}{name} [{}]{flag}", row.proto, row.peer_host, row.scope));
    }
    if rows.len() > 40 {
        lines.push(format!("  … {} more", rows.len() - 40));
    }
    lines.join("\n")
}

async fn active_connections(args: Value) -> Result<String, String> {
    let out = run(&argv(&["ss", "-tunpH", "state", "established"]), Duration::from_secs(8), None, None, None).await;
    if out.code != 0 {
        let why = if out.stderr.is_empty() { out.stdout } else { out.stderr };
        return Err(format!("ss failed: {why}"));
    }
    Ok(format_connections(&parse_connections(&out.stdout), arg_bool(&args, "external_only", false)))
}

// ------------------------------------------------------------- threat intel

const NVD: &str = "https://services.nvd.nist.gov/rest/json/cves/2.0";
const KEV_URL: &str = "https://www.cisa.gov/sites/default/files/feeds/known_exploited_vulnerabilities.json";

type Kev = Arc<HashMap<String, Value>>;
static KEV_CACHE: Mutex<Option<(Instant, Kev)>> = Mutex::new(None);

fn http(timeout: u64) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout))
        .user_agent(USER_AGENT)
        .build()
        .unwrap_or_default()
}

async fn get_json(request: reqwest::RequestBuilder) -> Result<Value, String> {
    let resp = request.send().await.map_err(|e| e.to_string())?;
    let resp = resp.error_for_status().map_err(|e| e.to_string())?;
    resp.json().await.map_err(|e| e.to_string())
}

/// CISA's list of known-exploited CVEs, fetched at most every twelve hours.
async fn kev_entry(client: &reqwest::Client, cve: &str) -> Option<Value> {
    let fresh = KEV_CACHE.lock().unwrap().as_ref().filter(|(at, _)| at.elapsed() < Duration::from_secs(12 * 3600)).map(|(_, k)| k.clone());
    let kev = match fresh {
        Some(kev) => kev,
        None => {
            let data = get_json(client.get(KEV_URL).timeout(Duration::from_secs(25))).await.ok()?;
            let ids: HashMap<String, Value> = data["vulnerabilities"]
                .as_array()?
                .iter()
                .filter_map(|item| Some((item["cveID"].as_str()?.to_string(), item.clone())))
                .collect();
            let kev = Arc::new(ids);
            *KEV_CACHE.lock().unwrap() = Some((Instant::now(), kev.clone()));
            kev
        }
    };
    kev.get(cve).cloned()
}

/// Python's `str(value)` for the JSON scalars NVD returns.
fn py_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i.to_string(),
            (None, Some(f)) if f.fract() == 0.0 => format!("{f:.1}"),
            _ => n.to_string(),
        },
        other => other.to_string(),
    }
}

/// (version, base score, "severity vector") of the newest CVSS metric present.
fn cvss(metrics: &Value) -> (String, Option<Value>, String) {
    for key in ["cvssMetricV40", "cvssMetricV31", "cvssMetricV30", "cvssMetricV2"] {
        let Some(first) = metrics[key].as_array().and_then(|e| e.first()) else { continue };
        let data = &first["cvssData"];
        let severity = data["baseSeverity"].as_str().filter(|s| !s.is_empty()).or(first["baseSeverity"].as_str()).unwrap_or("");
        let digits = key.trim_start_matches("cvssMetricV");
        let version = if digits.len() > 1 { format!("{}.{}", &digits[..1], &digits[1..]) } else { digits.to_string() };
        let vector = format!("{severity} {}", data["vectorString"].as_str().unwrap_or("")).trim().to_string();
        let score = Some(data["baseScore"].clone()).filter(|s| !s.is_null());
        return (version, score, vector);
    }
    (String::new(), None, String::new())
}

fn english(cve: &Value) -> String {
    cve["descriptions"]
        .as_array()
        .and_then(|d| d.iter().find(|d| d["lang"] == "en"))
        .and_then(|d| d["value"].as_str())
        .unwrap_or("")
        .to_string()
}

fn head(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

pub fn format_nvd_cve(item: &Value) -> String {
    let cve = if item.get("cve").is_some() { &item["cve"] } else { item };
    let (version, score, vector) = cvss(&cve["metrics"]);
    let cwes: BTreeSet<&str> = cve["weaknesses"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|w| w["description"].as_array().into_iter().flatten())
        .filter_map(|d| d["value"].as_str())
        .filter(|v| v.starts_with("CWE"))
        .collect();
    let published = head(&py_str(cve.get("published").unwrap_or(&json!(""))), 10);
    let mut parts = vec![format!("{} · published {published}", py_str(&cve["id"]))];
    if let Some(score) = score {
        parts.push(format!("CVSS {version}: {} {vector}", py_str(&score)));
    }
    if !cwes.is_empty() {
        parts.push(format!("weakness: {}", cwes.into_iter().collect::<Vec<_>>().join(", ")));
    }
    parts.push(head(&english(cve), 700));
    let refs: Vec<&str> = cve["references"]
        .as_array()
        .into_iter()
        .flatten()
        .take(3)
        .map(|r| r["url"].as_str().unwrap_or(""))
        .collect();
    if !refs.is_empty() {
        parts.push(format!("refs: {}", refs.join(" · ")));
    }
    parts.join("\n")
}

/// Recent CVEs for a product, newest first.
pub fn format_cve_search(keyword: &str, mut items: Vec<Value>) -> String {
    if items.is_empty() {
        return format!("no CVEs found for {}", crate::pyjson::repr(keyword));
    }
    items.sort_by(|a, b| b["cve"]["published"].as_str().unwrap_or("").cmp(a["cve"]["published"].as_str().unwrap_or("")));
    let mut lines = vec![format!("latest CVEs matching {} (of {} fetched):", crate::pyjson::repr(keyword), items.len())];
    for item in items.iter().take(6) {
        let cve = &item["cve"];
        let (_, score, vector) = cvss(&cve["metrics"]);
        let score = score.map_or("?".into(), |s| py_str(&s));
        let severity = vector.split(' ').next().unwrap_or("");
        lines.push(format!("- {} [{score} {severity}] {}", py_str(&cve["id"]), head(&english(cve), 160)));
    }
    lines.join("\n")
}

static CVE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^CVE-\d{4}-\d{4,}$").unwrap());

async fn cve_lookup(args: Value) -> Result<String, String> {
    let cve_id = arg_str(&args, "cve_id").trim().to_uppercase();
    let keyword = arg_str(&args, "keyword").trim().to_string();
    if cve_id.is_empty() && keyword.is_empty() {
        return Err("provide cve_id (CVE-YYYY-NNNN) or keyword".into());
    }
    if !cve_id.is_empty() && !CVE_ID.is_match(&cve_id) {
        return Err("cve_id must look like CVE-2024-3094".into());
    }
    let client = http(20);
    let failed = |e: String| format!("error querying vulnerability databases: {e}");
    if cve_id.is_empty() {
        let query = [("keywordSearch", keyword.as_str()), ("resultsPerPage", "50"), ("noRejected", "")];
        let data = get_json(client.get(NVD).query(&query)).await.map_err(failed)?;
        let items = data["vulnerabilities"].as_array().cloned().unwrap_or_default();
        return Ok(format_cve_search(&keyword, items));
    }
    let data = get_json(client.get(NVD).query(&[("cveId", &cve_id)])).await.map_err(failed)?;
    let report = match data["vulnerabilities"].as_array().and_then(|i| i.first()) {
        Some(item) => format_nvd_cve(item),
        None => format!("{cve_id}: not found in NVD"),
    };
    let mut extra = Vec::new();
    if let Ok(epss) = get_json(client.get("https://api.first.org/data/v1/epss").query(&[("cve", &cve_id)])).await {
        if let Some(row) = epss["data"].as_array().and_then(|r| r.first()) {
            let number = |v: &Value| v.as_f64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0.0);
            extra.push(format!(
                "EPSS: {:.2}% chance of exploitation in 30 days (percentile {:.0}%)",
                number(&row["epss"]) * 100.0,
                number(&row["percentile"]) * 100.0
            ));
        }
    }
    extra.push(match kev_entry(&client, &cve_id).await {
        Some(kev) => format!(
            "CISA KEV: ACTIVELY EXPLOITED — added {}, due {}; action: {}{}",
            kev["dateAdded"].as_str().unwrap_or(""),
            kev["dueDate"].as_str().unwrap_or(""),
            kev["requiredAction"].as_str().unwrap_or(""),
            if kev["knownRansomwareCampaignUse"] == "Known" { " · used in ransomware" } else { "" }
        ),
        None => "CISA KEV: not listed as known-exploited".into(),
    });
    Ok(format!("{report}\n{}", extra.join("\n")))
}

async fn reverse_dns(ip: &str) -> Option<String> {
    let out = run(&argv(&["getent", "hosts", ip]), Duration::from_secs(4), None, None, None).await;
    (out.code == 0).then(|| out.stdout.split_whitespace().nth(1).map(str::to_string)).flatten()
}

/// The owner details of an RDAP record.
pub fn format_rdap(data: &Value, is_ip: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let text = |key: &str, default: &str| data.get(key).map_or(default.to_string(), py_str);
    if is_ip {
        lines.push(format!(
            "network: {} · {}–{} · country {}",
            text("name", "?"),
            text("startAddress", ""),
            text("endAddress", ""),
            text("country", "?")
        ));
    }
    let mut events = HashMap::new();
    for event in data["events"].as_array().into_iter().flatten() {
        let date = head(&py_str(event.get("eventDate").unwrap_or(&json!(""))), 10);
        events.insert(event["eventAction"].as_str().unwrap_or("").to_string(), date);
    }
    if let Some(date) = events.get("registration").filter(|d| !d.is_empty()) {
        lines.push(format!("registered: {date}"));
    }
    if let Some(date) = events.get("expiration").filter(|d| !d.is_empty()) {
        lines.push(format!("expires: {date}"));
    }
    for entity in data["entities"].as_array().into_iter().flatten() {
        let roles: Vec<&str> = entity["roles"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let roles = roles.join(",");
        let name = entity["vcardArray"][1]
            .as_array()
            .and_then(|cards| cards.iter().find(|v| v[0] == "fn"))
            .and_then(|v| v[3].as_str())
            .unwrap_or("");
        if !name.is_empty() && ["registrant", "registrar", "abuse", "registr"].iter().any(|r| roles.contains(r)) {
            lines.push(format!("{roles}: {name}"));
        }
    }
    if !is_ip {
        let status: Vec<String> = data["status"].as_array().into_iter().flatten().take(4).map(py_str).collect();
        if !status.is_empty() {
            lines.push(format!("status: {}", status.join(", ")));
        }
    }
    lines
}

async fn ip_lookup(args: Value) -> Result<String, String> {
    let lowered = arg_str(&args, "target").trim().to_lowercase();
    let bare = lowered.strip_prefix("https://").or_else(|| lowered.strip_prefix("http://")).unwrap_or(&lowered);
    let target = bare.split('/').next().unwrap_or_default().to_string();
    if target.is_empty() {
        return Err("target is required".into());
    }
    let scope = classify_address(&target);
    let is_ip = scope != "unknown";
    let mut lines = Vec::new();
    if is_ip {
        lines.push(format!("{target}: {scope} address"));
        lines.push(match reverse_dns(&target).await {
            Some(name) => format!("reverse DNS: {name}"),
            None => "reverse DNS: none".into(),
        });
        if scope != "public" {
            return Ok(lines.join("\n"));
        }
    } else {
        match tokio::net::lookup_host((target.as_str(), 0)).await {
            Ok(found) => {
                let addresses: BTreeSet<String> = found.map(|a| a.ip().to_string()).collect();
                let shown: Vec<String> = addresses.into_iter().take(8).collect();
                lines.push(format!("{target} resolves to: {}", shown.join(", ")));
            }
            Err(_) => lines.push(format!("{target}: does not resolve")),
        }
    }
    let kind = if is_ip { "ip" } else { "domain" };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(USER_AGENT)
        .build()
        .unwrap_or_default();
    match client.get(format!("https://rdap.org/{kind}/{target}")).send().await {
        Ok(resp) if resp.status() == reqwest::StatusCode::NOT_FOUND => lines.push("RDAP: no registration record".into()),
        Ok(resp) => match resp.error_for_status() {
            Ok(resp) => match resp.json::<Value>().await {
                Ok(data) => lines.extend(format_rdap(&data, is_ip)),
                Err(e) => lines.push(format!("RDAP lookup failed: {e}")),
            },
            Err(e) => lines.push(format!("RDAP lookup failed: {e}")),
        },
        Err(e) => lines.push(format!("RDAP lookup failed: {e}")),
    }
    Ok(lines.join("\n"))
}

// --------------------------------------------------------- analysis helpers

const HASH_ALGORITHMS: [&str; 6] = ["md5", "sha1", "sha256", "sha512", "sha3_256", "blake2b"];

fn hasher(name: &str) -> Option<Box<dyn DynDigest + Send>> {
    use sha2::Digest;
    Some(match name {
        "md5" => Box::new(md5::Md5::new()),
        "sha1" => Box::new(sha1::Sha1::new()),
        "sha256" => Box::new(sha2::Sha256::new()),
        "sha512" => Box::new(sha2::Sha512::new()),
        "sha3_256" => Box::new(sha3::Sha3_256::new()),
        "blake2b" => Box::new(blake2::Blake2b512::new()),
        _ => return None,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_spaced(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

static HASH_PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"^\$2[aby]\$\d{2}\$[./A-Za-z0-9]{53}$", "bcrypt"),
        (r"^\$argon2(id|i|d)\$", "Argon2"),
        (r"^\$6\$", "SHA-512 crypt (Linux /etc/shadow)"),
        (r"^\$5\$", "SHA-256 crypt"),
        (r"^\$1\$", "MD5 crypt (weak)"),
        (r"^\$y\$", "yescrypt (Linux /etc/shadow)"),
        (r"(?i)^[a-f0-9]{32}$", "MD5 or NTLM (128-bit)"),
        (r"(?i)^[a-f0-9]{40}$", "SHA-1 (160-bit)"),
        (r"(?i)^[a-f0-9]{56}$", "SHA-224"),
        (r"(?i)^[a-f0-9]{64}$", "SHA-256 / SHA3-256 (256-bit)"),
        (r"(?i)^[a-f0-9]{96}$", "SHA-384"),
        (r"(?i)^[a-f0-9]{128}$", "SHA-512 / BLAKE2b (512-bit)"),
    ]
    .into_iter()
    .map(|(pattern, name)| (Regex::new(pattern).unwrap(), name))
    .collect()
});

pub fn identify_hash(value: &str) -> &'static str {
    let value = value.trim();
    HASH_PATTERNS.iter().find(|(pattern, _)| pattern.is_match(value)).map_or("unknown format", |(_, name)| name)
}

pub async fn hash_data(args: Value) -> Result<String, String> {
    let algorithm = match arg_str(&args, "algorithm").to_lowercase() {
        a if a.is_empty() => "sha256".to_string(),
        a => a,
    };
    let names: Vec<&'static str> = match HASH_ALGORITHMS.iter().find(|a| **a == algorithm) {
        _ if algorithm == "all" => HASH_ALGORITHMS.to_vec(),
        Some(name) => vec![*name],
        None => return Err(format!("algorithm must be one of {} or all", HASH_ALGORITHMS.join(", "))),
    };
    let mut hashers: Vec<_> = names.into_iter().filter_map(|name| Some((name, hasher(name)?))).collect();
    let path = arg_str(&args, "path").trim().to_string();
    let label = if path.is_empty() {
        let text = arg_str(&args, "text");
        for (_, h) in &mut hashers {
            h.update(text.as_bytes());
        }
        format!("text ({} chars)", text.chars().count())
    } else {
        let target = resolve_path(&path, true)?;
        if !target.is_file() {
            return Err(format!("{} is not a file", target.display()));
        }
        let shown = target.display().to_string();
        let (hashers_back, size) = tokio::task::spawn_blocking(move || -> Result<_, String> {
            use std::io::Read;
            let mut file = std::fs::File::open(&target).map_err(|e| e.to_string())?;
            let mut chunk = vec![0u8; 1 << 20];
            loop {
                let read = file.read(&mut chunk).map_err(|e| e.to_string())?;
                if read == 0 {
                    break;
                }
                for (_, h) in &mut hashers {
                    h.update(&chunk[..read]);
                }
            }
            let size = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
            Ok((hashers, size))
        })
        .await
        .map_err(|e| e.to_string())??;
        hashers = hashers_back;
        format!("{shown} ({size} bytes)")
    };
    let digests: Vec<(&str, String)> = hashers.into_iter().map(|(name, h)| (name, hex(&h.finalize()))).collect();
    let mut text: Vec<String> = digests.iter().map(|(name, d)| format!("{name}: {d}")).collect();
    let compare = arg_str(&args, "compare").trim().to_lowercase();
    if !compare.is_empty() {
        let same = digests.iter().any(|(_, d)| *d == compare);
        text.push(format!("compare: {}", if same { "MATCH ✓" } else { "MISMATCH ✕" }));
    }
    Ok(format!("{label}\n{}", text.join("\n")))
}

/// Base64 the way Python's decoder takes it: padding added, URL-safe when it looks so.
fn b64decode(value: &str) -> Result<Vec<u8>, String> {
    use base64::engine::{general_purpose::GeneralPurpose, DecodePaddingMode, GeneralPurposeConfig};
    let cleaned: String = value.chars().filter(|c| !c.is_whitespace()).collect();
    let padded = format!("{cleaned}{}", "=".repeat((4 - cleaned.len() % 4) % 4));
    let config = GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent);
    if cleaned.contains('-') || cleaned.contains('_') {
        // Python's URL-safe decoder skips anything outside its alphabet.
        let kept: String = padded.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '=')).collect();
        let kept = format!("{}{}", kept.trim_end_matches('='), "=".repeat((4 - kept.trim_end_matches('=').len() % 4) % 4));
        GeneralPurpose::new(&base64::alphabet::URL_SAFE, config).decode(kept).map_err(|e| e.to_string())
    } else {
        GeneralPurpose::new(&base64::alphabet::STANDARD, config).decode(padded).map_err(|e| e.to_string())
    }
}

fn readable(data: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(data).ok()?;
    let total = text.chars().count();
    if total == 0 {
        return None;
    }
    let good = text.chars().filter(|c| printable(*c) || matches!(c, '\r' | '\n' | '\t')).count();
    (good as f64 / total as f64 >= 0.9).then(|| text.to_string())
}

fn utc_stamp(seconds: f64) -> String {
    chrono::DateTime::from_timestamp(seconds as i64, 0)
        .map_or_else(String::new, |t| t.format("%Y-%m-%d %H:%M:%S UTC").to_string())
}

pub fn decode_jwt(token: &str, now: f64) -> Result<String, String> {
    let mut parts = token.split('.');
    let decode = |part: Option<&str>| -> Result<Value, String> {
        let raw = b64decode(part.unwrap_or_default())?;
        serde_json::from_slice(&raw).map_err(|e| e.to_string())
    };
    let header = decode(parts.next())?;
    let payload = decode(parts.next())?;
    let signature = parts.next().unwrap_or_default();
    let mut notes = Vec::new();
    let alg = header["alg"].as_str().map_or_else(|| py_str(&header["alg"]), str::to_string).to_lowercase();
    if alg == "none" {
        notes.push("⚠ alg=none: token is unsigned and trivially forgeable".to_string());
    } else if alg.starts_with("hs") {
        notes.push("HMAC-signed: weak shared secrets can be brute-forced offline".to_string());
    }
    for claim in ["iat", "nbf", "exp"] {
        if let Some(stamp) = payload[claim].as_f64() {
            notes.push(format!("{claim}: {}", utc_stamp(stamp)));
        }
    }
    match payload["exp"].as_f64() {
        Some(exp) => notes.push(if exp < now { "status: EXPIRED" } else { "status: valid period" }.to_string()),
        None if payload.get("exp").is_none() => notes.push("⚠ no exp claim: token never expires".to_string()),
        None => {}
    }
    notes.push(format!("signature: {} (not verified)", if signature.is_empty() { "MISSING" } else { "present" }));
    Ok(format!(
        "JWT header: {}\nJWT payload: {}\n{}",
        crate::pyjson::dumps(&header),
        crate::pyjson::dumps_indented(&payload, 1),
        notes.join("\n")
    ))
}

fn rot13(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'a'..='z' => (((c as u8 - b'a') + 13) % 26 + b'a') as char,
            'A'..='Z' => (((c as u8 - b'A') + 13) % 26 + b'A') as char,
            _ => c,
        })
        .collect()
}

/// Percent-decoding as Python's `unquote` does it: bad UTF-8 becomes U+FFFD.
fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() && bytes[i + 1..i + 3].iter().all(u8::is_ascii_hexdigit) {
            let digit = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
            out.push(digit(bytes[i + 1]) * 16 + digit(bytes[i + 2]));
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn decode_value(value: &str, mode: &str, now: f64) -> Result<String, String> {
    let value = value.trim();
    if mode == "identify" {
        return Ok(format!("hash type: {}", identify_hash(value)));
    }
    if mode == "rot13" {
        return Ok(format!("rot13: {}", rot13(value)));
    }
    if matches!(mode, "auto" | "jwt") && value.matches('.').count() == 2 && value.starts_with("eyJ") {
        return decode_jwt(value, now);
    }
    if mode == "jwt" {
        return Err("not a JWT (expected header.payload.signature starting with eyJ)".into());
    }
    if matches!(mode, "auto" | "url") && value.contains('%') {
        let decoded = unquote(value);
        if decoded != value || mode == "url" {
            return Ok(format!("url-decoded: {decoded}"));
        }
    }
    if matches!(mode, "auto" | "hex") {
        let candidate = value.strip_prefix("0x").unwrap_or(value).replace(' ', "").replace("\\x", "");
        let pairs = !candidate.is_empty() && candidate.len().is_multiple_of(2) && candidate.bytes().all(|b| b.is_ascii_hexdigit());
        if pairs {
            let raw: Vec<u8> = (0..candidate.len())
                .step_by(2)
                .filter_map(|i| u8::from_str_radix(&candidate[i..i + 2], 16).ok())
                .collect();
            if let Some(text) = readable(&raw) {
                return Ok(format!("hex-decoded: {text}"));
            }
            if mode == "auto" {
                let kind = identify_hash(&candidate);
                if kind != "unknown format" {
                    return Ok(format!("looks like a hash, not encoded data: {kind}"));
                }
            }
            if mode == "hex" {
                return Ok(format!("hex-decoded (binary): {}", hex_spaced(&raw[..raw.len().min(64)])));
            }
        }
    }
    if matches!(mode, "auto" | "base64") {
        let raw = b64decode(value).unwrap_or_default();
        if let Some(text) = readable(&raw) {
            return Ok(format!("base64-decoded: {text}"));
        }
        if !raw.is_empty() && mode == "base64" {
            return Ok(format!("base64-decoded (binary, {} bytes): {}", raw.len(), hex_spaced(&raw[..raw.len().min(48)])));
        }
    }
    if mode == "auto" {
        let kind = identify_hash(value);
        if kind != "unknown format" {
            return Ok(format!("hash type: {kind}"));
        }
    }
    Err(format!("could not decode as {mode}"))
}

const COMMON_PASSWORDS: &[&str] = &[
    "123456", "password", "123456789", "12345678", "12345", "qwerty", "abc123", "password1",
    "111111", "123123", "admin", "letmein", "welcome", "iloveyou", "monkey", "dragon",
    "football", "baseball", "sunshine", "princess", "qwerty123", "1q2w3e4r", "000000",
    "passw0rd", "master", "superman", "trustno1", "p@ssw0rd", "admin123", "root", "toor",
    "changeme", "default", "guest", "1234567890",
];
const SEQUENCES: [&str; 3] = ["abcdefghijklmnopqrstuvwxyz", "0123456789", "qwertyuiopasdfghjklzxcvbnm"];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PasswordReport {
    pub length: usize,
    pub entropy: f64,
    pub rating: &'static str,
    pub crack_time: String,
    pub issues: Vec<&'static str>,
}

/// 1234567 → "1,234,567".
fn thousands(value: f64) -> String {
    let digits = format!("{value:.0}");
    let (sign, digits) = digits.strip_prefix('-').map_or(("", digits.as_str()), |d| ("-", d));
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{sign}{out}")
}

pub fn password_report(password: &str) -> PasswordReport {
    static CLASSES: LazyLock<Vec<(Regex, f64)>> = LazyLock::new(|| {
        [(r"[a-z]", 26.0), (r"[A-Z]", 26.0), (r"\d", 10.0), (r"\s", 1.0), (r"[^\x00-\x7f]", 100.0)]
            .into_iter()
            .map(|(p, n)| (Regex::new(p).unwrap(), n))
            .collect()
    });
    static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(19|20)\d{2}").unwrap());
    static TRAILING_DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+$").unwrap());

    let length = password.chars().count();
    // Python's `\w` leaves out combining marks (a tanween counts as a symbol).
    let word = |c: char| c == '_' || (c.is_alphanumeric() && !unicode_normalization::char::is_combining_mark(c));
    let symbols = password.chars().any(|c| c == '_' || !(word(c) || c.is_whitespace()));
    let pool: f64 = CLASSES.iter().filter(|(re, _)| re.is_match(password)).map(|(_, n)| n).sum::<f64>()
        + if symbols { 33.0 } else { 0.0 };
    let mut entropy = if pool > 0.0 { length as f64 * pool.log2() } else { 0.0 };
    let mut issues = Vec::new();
    let lowered = password.to_lowercase();
    let common = |word: &str| COMMON_PASSWORDS.contains(&word);
    if common(&lowered) || common(&TRAILING_DIGITS.replace(&lowered, "")) {
        issues.push("appears in common-password lists");
        entropy = entropy.min(10.0);
    }
    if length < 12 {
        issues.push("shorter than 12 characters");
    }
    let chars: Vec<char> = password.chars().collect();
    if chars.windows(3).any(|w| w[0] == w[1] && w[1] == w[2]) {
        issues.push("repeated characters");
        entropy *= 0.8;
    }
    let sequence = SEQUENCES.iter().any(|seq| {
        (0..seq.len() - 3).any(|i| {
            let run = &seq[i..i + 4];
            lowered.contains(run) || lowered.contains(&run.chars().rev().collect::<String>())
        })
    });
    if sequence {
        issues.push("keyboard/alphabet sequence");
        entropy *= 0.8;
    }
    if YEAR.is_match(password) {
        issues.push("contains a year");
    }
    let seconds = 2f64.powf(entropy) / 2.0 / 1e10; // offline fast-hash attack at 10 billion guesses/s
    let year = 86400.0 * 365.0;
    let crack_time = if seconds < 1.0 {
        "instantly".to_string()
    } else if seconds < 3600.0 {
        format!("{:.0} minutes", seconds / 60.0)
    } else if seconds < year {
        format!("{:.0} days", seconds / 86400.0)
    } else if seconds < year * 1e6 {
        format!("{} years", thousands(seconds / year))
    } else {
        "centuries+".to_string()
    };
    let rating = match entropy {
        e if e < 28.0 => "very weak",
        e if e < 45.0 => "weak",
        e if e < 60.0 => "fair",
        e if e < 80.0 => "strong",
        _ => "very strong",
    };
    PasswordReport { length, entropy: (entropy * 10.0).round() / 10.0, rating, crack_time, issues }
}

/// How many breaches hold the password, asking Have I Been Pwned with only a hash prefix.
async fn hibp_count(password: &str) -> Result<u64, String> {
    use sha2::Digest;
    let digest = hex(&sha1::Sha1::digest(password.as_bytes())).to_uppercase();
    let (prefix, suffix) = digest.split_at(5);
    let resp = http(10)
        .get(format!("https://api.pwnedpasswords.com/range/{prefix}"))
        .header("Add-Padding", "true")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?;
    let body = resp.text().await.map_err(|e| e.to_string())?;
    Ok(body
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(candidate, _)| candidate.trim() == suffix)
        .map_or(0, |(_, count)| count.trim().parse().unwrap_or(0)))
}

async fn password_strength(args: Value) -> Result<String, String> {
    let password = arg_str(&args, "password");
    if password.is_empty() {
        return Err("password is required".into());
    }
    let report = password_report(&password);
    let mut lines = vec![
        format!("rating: {} · entropy ≈ {:.1} bits · length {}", report.rating, report.entropy, report.length),
        format!("offline crack time (10^10 guesses/s): {}", report.crack_time),
    ];
    if !report.issues.is_empty() {
        lines.push(format!("issues: {}", report.issues.join("; ")));
    }
    if arg_bool(&args, "check_breach", false) {
        lines.push(match hibp_count(&password).await {
            Ok(0) => "not found in known breaches (Have I Been Pwned, k-anonymity)".into(),
            Ok(count) => format!("⚠ found in {} breaches — never use it", thousands(count as f64)),
            Err(e) => format!("breach check failed: {e}"),
        });
    }
    lines.push("advice: use a password manager and a 4–6 word random passphrase or 16+ chars".into());
    Ok(lines.join("\n"))
}

// ------------------------------------------------------------- registration

pub fn register(registry: &mut Registry, jarvis_host: &str) {
    let permissions = registry.permissions.clone();
    let host = jarvis_host.to_string();
    registry.add(
        Tool::new("security_audit",
            "Audit this machine's security posture: firewall, network-facing services, risky open \
             ports, SSH hardening, brute-force/sudo failures, and Jarvis's own exposure. Returns a \
             0-100 score, threat level, and prioritised fixes.",
            json!({"type": "object", "properties": {}}),
            Risk::Read,
            move |_| {
                let (host, mode) = (host.clone(), permissions.mode());
                async move { Ok(format_posture(&collect_posture(&host, &mode).await)) }
            })
            .with_summary(|_| "فحص الوضع الأمني للجهاز".into())
            .tags(&["security"]),
    );
    registry.add(
        Tool::new("port_scan",
            "TCP connect scan with banner grab. ONLY for hosts the user owns or is authorised to \
             test. ports: 'top' (default), '22,80,443', or '1-1024'.",
            schema(json!({
                "target": {"type": "string", "description": "IP or hostname"},
                "ports": {"type": "string"},
            }), &["target"]),
            Risk::Read,
            port_scan)
            .with_assess(|a| Assessment::of(scan_risk(a)))
            .with_summary(|a| {
                let ports = match arg_str(a, "ports") { p if p.is_empty() => "top".to_string(), p => p };
                format!("فحص منافذ {} ({ports})", arg_str(a, "target"))
            })
            .tags(&["security"]),
    );
    registry.add(
        Tool::new("active_connections",
            "List established network connections with owning process and flag unusual remote \
             ports — useful to spot beaconing or data exfiltration.",
            json!({"type": "object", "properties": {"external_only": {"type": "boolean"}}}),
            Risk::Read,
            active_connections)
            .with_summary(|_| "عرض الاتصالات الشبكية النشطة".into())
            .tags(&["security"]),
    );
    registry.add(
        Tool::new("cve_lookup",
            "Vulnerability intelligence: CVSS, CWE, description from NVD, EPSS exploit probability, \
             and CISA KEV (actively exploited) status for a CVE id; or search recent CVEs by \
             product keyword.",
            json!({"type": "object", "properties": {
                "cve_id": {"type": "string", "description": "e.g. CVE-2024-3094"},
                "keyword": {"type": "string", "description": "e.g. openssh 9.6"},
            }}),
            Risk::Read,
            cve_lookup)
            .with_summary(|a| {
                let what = match arg_str(a, "cve_id") { id if id.is_empty() => arg_str(a, "keyword"), id => id };
                format!("استعلام ثغرات {what}")
            })
            .untrusted()
            .tags(&["security", "web"]),
    );
    registry.add(
        Tool::new("ip_lookup",
            "Investigate an IP or domain: scope, reverse DNS, resolution, and RDAP ownership \
             (network, country, registrar, registration/expiry dates).",
            schema(json!({"target": {"type": "string"}}), &["target"]),
            Risk::Read,
            ip_lookup)
            .with_summary(|a| format!("التحقق من {}", arg_str(a, "target")))
            .untrusted()
            .tags(&["security", "web"]),
    );
    registry.add(
        Tool::new("hash_data",
            "Compute md5/sha1/sha256/sha512/sha3_256/blake2b (or 'all') of text or a file, \
             optionally comparing to an expected digest to verify integrity.",
            json!({"type": "object", "properties": {
                "text": {"type": "string"},
                "path": {"type": "string"},
                "algorithm": {"type": "string"},
                "compare": {"type": "string", "description": "expected hex digest"},
            }}),
            Risk::Read,
            hash_data)
            .with_summary(|a| {
                let algorithm = match arg_str(a, "algorithm") { x if x.is_empty() => "sha256".to_string(), x => x };
                format!("حساب البصمة {algorithm}")
            })
            .tags(&["security"]),
    );
    registry.add(
        Tool::new("decode_data",
            "Decode/analyse suspicious strings: base64, hex, URL encoding, rot13, JWT \
             (header/claims/weaknesses, signature not verified), or identify a hash type.",
            schema(json!({
                "value": {"type": "string"},
                "mode": {"type": "string", "enum": ["auto", "base64", "hex", "url", "jwt", "rot13", "identify"]},
            }), &["value"]),
            Risk::Read,
            |a| async move {
                let value = arg_str(&a, "value");
                if value.is_empty() {
                    return Err("value is required".into());
                }
                let mode = match arg_str(&a, "mode").to_lowercase() { m if m.is_empty() => "auto".to_string(), m => m };
                decode_value(&value, &mode, crate::events::now())
            })
            .with_summary(|a| {
                let mode = match arg_str(a, "mode") { m if m.is_empty() => "auto".to_string(), m => m };
                format!("فك ترميز ({mode})")
            })
            .tags(&["security"]),
    );
    registry.add(
        Tool::new("password_strength",
            "Estimate password strength (entropy, crack time, weaknesses). With check_breach=true \
             it queries Have I Been Pwned using k-anonymity (only the first 5 chars of the SHA-1 \
             leave the machine).",
            schema(json!({
                "password": {"type": "string"},
                "check_breach": {"type": "boolean"},
            }), &["password"]),
            Risk::Read,
            password_strength)
            .with_summary(|_| "تقييم قوة كلمة المرور".into())
            .tags(&["security"]),
    );
}


#[cfg(test)]
mod tests {
    use super::*;

    fn cases() -> Value {
        serde_json::from_str(include_str!("../../tests/data/security_cases.json")).unwrap()
    }

    #[test]
    fn addresses_match_python() {
        // Python keeps the bracket here; the zone is dropped before the brackets now.
        assert_eq!(split_endpoint("[fd7a::1]%tailscale0:8443"), ("fd7a::1".to_string(), Some(8443)));
        let data = cases();
        for case in data["endpoints"].as_array().unwrap() {
            let (host, port) = split_endpoint(case[0].as_str().unwrap());
            assert_eq!(json!([host, port]), case[1], "{}", case[0]);
        }
        for case in data["classify"].as_array().unwrap() {
            assert_eq!(classify_address(case[0].as_str().unwrap()), case[1], "{}", case[0]);
        }
        for case in data["risk"].as_array().unwrap() {
            let risk = serde_json::to_value(scan_risk(&json!({"target": case[0]}))).unwrap();
            assert_eq!(risk, case[1], "{}", case[0]);
        }
        for case in data["levels"].as_array().unwrap() {
            assert_eq!(threat_level(case[0].as_u64().unwrap() as u32), case[1]);
        }
    }

    #[test]
    fn ss_and_sshd_parsing_match_python() {
        let data = cases();
        let listening = &data["listening"];
        assert_eq!(serde_json::to_value(parse_listening(listening[0].as_str().unwrap())).unwrap(), listening[1]);
        let connections = &data["connections"];
        assert_eq!(serde_json::to_value(parse_connections(connections[0].as_str().unwrap())).unwrap(), connections[1]);
        let sshd = &data["sshd"];
        let options = parse_sshd_config(sshd[0].as_str().unwrap());
        assert_eq!(serde_json::to_value(options).unwrap(), sshd[1]);
    }

    #[test]
    fn ports_match_python() {
        let data = cases();
        for case in data["ports"].as_array().unwrap() {
            let got = parse_ports(case[0].as_str().unwrap()).ok();
            assert_eq!(serde_json::to_value(got).unwrap(), case[1], "{}", case[0]);
        }
        assert_eq!(parse_ports("1-5000").is_err(), data["too_many"].as_bool().unwrap());
    }

    #[test]
    fn passwords_and_hashes_match_python() {
        let data = cases();
        for case in data["passwords"].as_array().unwrap() {
            let report = serde_json::to_value(password_report(case[0].as_str().unwrap())).unwrap();
            assert_eq!(report, case[1], "{}", case[0]);
        }
        for case in data["hashes"].as_array().unwrap() {
            assert_eq!(identify_hash(case[0].as_str().unwrap()), case[1]);
        }
        for case in data["cves"].as_array().unwrap() {
            assert_eq!(format_nvd_cve(&case[0]), case[1]);
        }
    }

    /// A JWT's JSON as written, its keys in any order, and the notes after it.
    fn jwt_parts(text: &str) -> (Value, Value, String) {
        let rest = text.strip_prefix("JWT header: ").unwrap();
        let (header, rest) = rest.split_once("\nJWT payload: ").unwrap();
        let end = rest.find("\n}").map_or(rest.find('\n').unwrap(), |i| i + 2);
        let (payload, notes) = rest.split_at(end);
        (serde_json::from_str(header).unwrap(), serde_json::from_str(payload).unwrap(), notes.to_string())
    }

    #[test]
    fn decoding_matches_python() {
        let data = cases();
        let now = data["now"].as_f64().unwrap();
        for case in data["decode"].as_array().unwrap() {
            let (value, mode) = (case["value"].as_str().unwrap(), case["mode"].as_str().unwrap());
            let got = decode_value(value, mode, now);
            if case["err"] == true {
                assert!(got.is_err(), "{value} {mode}: {got:?}");
                continue;
            }
            let (got, want) = (got.unwrap(), case["ok"].as_str().unwrap().to_string());
            if want.starts_with("JWT header") {
                assert_eq!(jwt_parts(&got), jwt_parts(&want), "{value}");
            } else {
                assert_eq!(got, want, "{value} {mode}");
            }
        }
    }

    #[tokio::test]
    async fn hashes_text_and_compares() {
        let out = hash_data(json!({"text": "hello world", "algorithm": "all", "compare": "5EB63BBBE01EEED093CB22BB8F5ACDC3"})).await.unwrap();
        assert!(out.starts_with("text (11 chars)\nmd5: 5eb63bbbe01eeed093cb22bb8f5acdc3\nsha1: 2aae6c35c94fcfb415dbe95f408b9ce91ee846ed"));
        assert!(out.contains("blake2b: 021ced8799296ceca557832ab941a50b4a11f83478cf141f51f933f653ab9fbc"));
        assert!(out.ends_with("compare: MATCH ✓"));
        assert!(hash_data(json!({"algorithm": "crc32"})).await.is_err());
    }

    #[tokio::test]
    async fn scans_an_open_local_port() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.write_all(b"SSH-2.0-OpenSSH_9.6\r\n").await;
            }
        });
        let found = tcp_connect_scan("127.0.0.1".parse().unwrap(), &[port]).await;
        assert_eq!(found, vec![(port, "SSH-2.0-OpenSSH_9.6".to_string())]);
    }
}
