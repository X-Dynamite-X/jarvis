//! The door every connection of Jarvis's own browser goes through.
//!
//! The browser is started with this small SOCKS5 proxy as its only way out, loopback
//! included, so every connection is checked here: the address you opened, a link clicked
//! later, a redirect, a frame, a script's fetch or WebSocket. The proxy resolves the name
//! itself and connects to the address it checked, so a name cannot change its answer in
//! between. The rules are those of `web_fetch`: cloud metadata addresses and Jarvis's own
//! dashboards never; this machine and the home network only where you agreed to open them.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::tools::web::{is_private, refusal};

const NOTES: usize = 20;

/// What may pass, and what was stopped.
#[derive(Default)]
pub struct Guard {
    approved: Mutex<HashSet<(String, u16)>>,
    refused: Mutex<Vec<String>>,
}

fn plain_host(host: &str) -> String {
    host.trim_start_matches('[').trim_end_matches(']').to_lowercase()
}

impl Guard {
    /// A private address you agreed to open (browser_open asked you first).
    pub fn approve(&self, host: &str, port: u16) {
        self.approved.lock().unwrap().insert((plain_host(host), port));
    }

    pub fn forget_approvals(&self) {
        self.approved.lock().unwrap().clear();
    }

    /// The connections refused since the last call, once each.
    pub fn take_refused(&self) -> Vec<String> {
        std::mem::take(&mut *self.refused.lock().unwrap())
    }

    /// Why a connection to `host:port`, found at `found`, may not be made.
    pub fn verdict(&self, host: &str, port: u16, found: &[SocketAddr]) -> Option<&'static str> {
        if found.is_empty() {
            return None; // nothing to connect to: the connection fails anyway
        }
        if let Some(reason) = refusal(port, found) {
            return Some(reason);
        }
        let private = found.iter().any(|a| is_private(&a.ip()));
        if private && !self.approved.lock().unwrap().contains(&(plain_host(host), port)) {
            return Some("عنوان داخل جهازك أو شبكتك، لم توافق على فتحه");
        }
        None
    }

    fn note(&self, line: String) {
        let mut refused = self.refused.lock().unwrap();
        if !refused.contains(&line) {
            refused.push(line);
        }
        let extra = refused.len().saturating_sub(NOTES);
        refused.drain(..extra);
    }
}

/// Listen on a free loopback port; the browser is told to use it for everything.
pub async fn serve(guard: Arc<Guard>) -> std::io::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let port = listener.local_addr()?.port();
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let guard = guard.clone();
            tokio::spawn(async move {
                let _ = relay(guard, stream).await;
            });
        }
    });
    Ok((port, task))
}

/// Where the browser wants to go, as SOCKS5 says it.
async fn destination(stream: &mut TcpStream) -> std::io::Result<Option<(String, u16)>> {
    let mut head = [0u8; 2];
    stream.read_exact(&mut head).await?;
    let mut methods = vec![0u8; head[1] as usize];
    stream.read_exact(&mut methods).await?;
    if head[0] != 5 || !methods.contains(&0) {
        stream.write_all(&[5, 0xff]).await?;
        return Ok(None);
    }
    stream.write_all(&[5, 0]).await?;
    let mut request = [0u8; 4];
    stream.read_exact(&mut request).await?;
    let host = match request[3] {
        1 => {
            let mut ip = [0u8; 4];
            stream.read_exact(&mut ip).await?;
            Ipv4Addr::from(ip).to_string()
        }
        4 => {
            let mut ip = [0u8; 16];
            stream.read_exact(&mut ip).await?;
            Ipv6Addr::from(ip).to_string()
        }
        3 => {
            let mut length = [0u8; 1];
            stream.read_exact(&mut length).await?;
            let mut name = vec![0u8; length[0] as usize];
            stream.read_exact(&mut name).await?;
            String::from_utf8_lossy(&name).into_owned()
        }
        _ => {
            stream.write_all(&reply(8)).await?;
            return Ok(None);
        }
    };
    let mut port = [0u8; 2];
    stream.read_exact(&mut port).await?;
    if request[1] != 1 {
        // Only CONNECT: no listening, no UDP.
        stream.write_all(&reply(7)).await?;
        return Ok(None);
    }
    Ok(Some((host, u16::from_be_bytes(port))))
}

fn reply(code: u8) -> [u8; 10] {
    [5, code, 0, 1, 0, 0, 0, 0, 0, 0]
}

async fn relay(guard: Arc<Guard>, mut stream: TcpStream) -> std::io::Result<()> {
    let Some((host, port)) = destination(&mut stream).await? else { return Ok(()) };
    let found: Vec<SocketAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::net::lookup_host((host.as_str(), port)).await.map(|i| i.collect()).unwrap_or_default(),
    };
    if let Some(reason) = guard.verdict(&host, port, &found) {
        guard.note(format!("{host}:{port} — {reason}"));
        stream.write_all(&reply(2)).await?;
        return Ok(());
    }
    // Connect to the very address that was checked.
    let mut outgoing = None;
    for address in &found {
        if let Ok(Ok(connected)) =
            tokio::time::timeout(std::time::Duration::from_secs(15), TcpStream::connect(address)).await
        {
            outgoing = Some(connected);
            break;
        }
    }
    let Some(mut outgoing) = outgoing else {
        stream.write_all(&reply(if found.is_empty() { 4 } else { 5 })).await?;
        return Ok(());
    };
    stream.write_all(&reply(0)).await?;
    tokio::io::copy_bidirectional(&mut stream, &mut outgoing).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ip: &str, port: u16) -> Vec<SocketAddr> {
        vec![SocketAddr::new(ip.parse().unwrap(), port)]
    }

    #[test]
    fn private_needs_your_ok_and_metadata_never() {
        let guard = Guard::default();
        assert!(guard.verdict("example.org", 443, &at("93.184.216.34", 443)).is_none());
        assert!(guard.verdict("router.lan", 80, &at("192.168.1.1", 80)).is_some());
        assert!(guard.verdict("localhost", 3000, &at("127.0.0.1", 3000)).is_some());
        guard.approve("[::1]", 3000);
        guard.approve("LOCALHOST", 3000);
        assert!(guard.verdict("localhost", 3000, &at("127.0.0.1", 3000)).is_none());
        assert!(guard.verdict("::1", 3000, &at("::1", 3000)).is_none());
        assert!(guard.verdict("localhost", 3001, &at("127.0.0.1", 3001)).is_some(), "only the port you opened");
        guard.approve("169.254.169.254", 80);
        assert!(guard.verdict("169.254.169.254", 80, &at("169.254.169.254", 80)).is_some(), "metadata, even if approved");
        // A public name that answers with a private address is private.
        assert!(guard.verdict("evil.example", 80, &at("10.0.0.5", 80)).is_some());
    }

    #[tokio::test]
    async fn the_proxy_refuses_and_tells() {
        let guard = Arc::new(Guard::default());
        let (port, task) = serve(guard.clone()).await.unwrap();
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut answer = [0u8; 2];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(answer, [5, 0]);
        // CONNECT 127.0.0.1:9 (nothing you approved).
        client.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, 0, 9]).await.unwrap();
        let mut answer = [0u8; 10];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(answer[1], 2, "not allowed");
        assert_eq!(guard.take_refused().len(), 1);
        assert!(guard.take_refused().is_empty(), "told once");
        task.abort();
    }
}
