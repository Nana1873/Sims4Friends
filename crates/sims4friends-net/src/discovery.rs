//! Finding hosts in the local network with UDP broadcast, and in tunnels by
//! asking every address next to our own.
//!
//! Query datagram: `DISCOVERY_MAGIC` followed by `?`.
//! Answer datagram: `DISCOVERY_MAGIC` followed by a JSON [`Announce`].
//! Broadcast does not cross WireGuard-style tunnels, so there each of the 254
//! addresses that share our first three numbers gets its own query.

use crate::addr::{self, IfaceKind};
use anyhow::Context;
use sims4friends_lang::t;
use serde::{Deserialize, Serialize};
use sims4friends_proto::{DISCOVERY_MAGIC, DISCOVERY_PORT};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Announce {
    /// Display name of the host player.
    pub name: String,
    /// TCP port the host listens on.
    pub port: u16,
    #[serde(default)]
    pub game_version: String,
    /// Players in the session including the host.
    #[serde(default)]
    pub players: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Where to connect: the answering IP with the announced TCP port.
    pub addr: SocketAddr,
    pub announce: Announce,
}

const QUERY_SUFFIX: &[u8] = b"?";

fn query_datagram() -> Vec<u8> {
    let mut d = DISCOVERY_MAGIC.to_vec();
    d.extend_from_slice(QUERY_SUFFIX);
    d
}

/// Answers discovery queries until dropped.
pub struct Responder {
    stop: Arc<AtomicBool>,
    port: u16,
    thread: Option<thread::JoinHandle<()>>,
}

impl Responder {
    /// The UDP port actually bound.
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts answering discovery queries on [`DISCOVERY_PORT`]. `announce` is
/// called for every query, so the answer is always current.
pub fn spawn_responder(announce: impl Fn() -> Announce + Send + 'static) -> anyhow::Result<Responder> {
    spawn_responder_on((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT).into(), announce)
}

pub(crate) fn spawn_responder_on(
    bind: SocketAddr,
    announce: impl Fn() -> Announce + Send + 'static,
) -> anyhow::Result<Responder> {
    let socket = UdpSocket::bind(bind)
        .with_context(|| t!("Cannot open UDP port {port} for the network search", port = bind.port()))?;
    socket.set_read_timeout(Some(Duration::from_millis(100)))?;
    let port = socket.local_addr()?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let query = query_datagram();
    let thread = thread::Builder::new().name("sims4friends-discovery".into()).spawn(move || {
        let mut buf = [0u8; 256];
        while !stop2.load(Ordering::SeqCst) {
            let (n, from) = match socket.recv_from(&mut buf) {
                Ok(x) => x,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
                Err(_) => {
                    // E.g. Windows reporting ICMP "port unreachable" for an
                    // earlier answer (10054). Harmless; do not spin.
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
            };
            // Only exact queries from private addresses get an answer, so the
            // responder cannot be used to reflect traffic to arbitrary hosts.
            if buf[..n] != query[..] || !addr::is_allowed_peer(from.ip()) {
                continue;
            }
            let mut answer = DISCOVERY_MAGIC.to_vec();
            if serde_json::to_writer(&mut answer, &announce()).is_ok() {
                let _ = socket.send_to(&answer, from);
            }
        }
    })?;
    Ok(Responder { stop, port, thread: Some(thread) })
}

/// The other addresses of the /24 around `ip`.
fn neighbours(ip: Ipv4Addr) -> impl Iterator<Item = Ipv4Addr> {
    let [a, b, c, own] = ip.octets();
    (1..255).filter(move |d| *d != own).map(move |d| Ipv4Addr::new(a, b, c, d))
}

/// Sends a query on every LAN and tunnel interface and collects the answers that
/// arrive within `timeout`.
pub fn probe(timeout: Duration) -> Vec<Found> {
    probe_on(DISCOVERY_PORT, timeout, &default_plan())
}

/// For each local bind address the destinations to query.
pub(crate) fn default_plan() -> Vec<(Ipv4Addr, Vec<Ipv4Addr>)> {
    let mut plan: Vec<(Ipv4Addr, Vec<Ipv4Addr>)> = Vec::new();
    for i in addr::list_interfaces() {
        let IpAddr::V4(ip) = i.ip else { continue };
        if !matches!(i.kind, IfaceKind::Lan | IfaceKind::Tunnel) {
            continue;
        }
        let mut targets = vec![Ipv4Addr::BROADCAST];
        targets.extend(i.broadcast);
        // A tunnel may be named anything; unlike the real network it has no gateway.
        if !i.internal && (i.kind == IfaceKind::Tunnel || !i.gateway) {
            targets.extend(neighbours(ip));
        }
        plan.push((ip, targets));
    }
    // A host on this very machine, and a fallback if no interface was usable.
    plan.push((Ipv4Addr::UNSPECIFIED, vec![Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST]));
    plan
}

pub(crate) fn probe_on(port: u16, timeout: Duration, plan: &[(Ipv4Addr, Vec<Ipv4Addr>)]) -> Vec<Found> {
    let query = query_datagram();
    let mut sockets = Vec::new();
    for (bind, targets) in plan {
        let Ok(s) = UdpSocket::bind((*bind, 0)) else { continue };
        let _ = s.set_broadcast(true);
        if s.set_nonblocking(true).is_err() {
            continue;
        }
        for t in targets {
            let _ = s.send_to(&query, (*t, port));
        }
        sockets.push(s);
    }
    let mut found: Vec<Found> = Vec::new();
    let deadline = Instant::now() + timeout;
    let mut buf = [0u8; 2048];
    while !sockets.is_empty() {
        let mut idle = true;
        for s in &sockets {
            // Errors: nothing there yet (WouldBlock) or, on Windows, 10054
            // after a query hit a closed port. Neither ends the search.
            let got = s.recv_from(&mut buf);
            idle &= got.as_ref().is_err_and(|e| e.kind() == ErrorKind::WouldBlock);
            let Ok((n, from)) = got else { continue };
            let data = &buf[..n];
            if !data.starts_with(DISCOVERY_MAGIC) || !addr::is_allowed_peer(from.ip()) {
                continue;
            }
            let Ok(mut announce) = serde_json::from_slice::<Announce>(&data[DISCOVERY_MAGIC.len()..]) else { continue };
            // Anyone in the LAN can answer; what they claim is shown to the player.
            announce.name = crate::text::clean_name(&announce.name);
            announce.game_version = announce.game_version.chars().filter(|c| c.is_ascii_digit() || *c == '.').take(32).collect();
            let at = SocketAddr::new(addr::canonical(from.ip()), announce.port);
            if !found.iter().any(|f| f.addr == at) {
                found.push(Found { addr: at, announce });
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        if idle {
            thread::sleep(Duration::from_millis(10));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tunnel_is_asked_address_by_address() {
        let all: Vec<_> = neighbours(Ipv4Addr::new(10, 0, 0, 4)).collect();
        assert_eq!(all.len(), 253);
        assert!(all.contains(&Ipv4Addr::new(10, 0, 0, 1)) && all.contains(&Ipv4Addr::new(10, 0, 0, 254)));
        assert!(!all.contains(&Ipv4Addr::new(10, 0, 0, 4)));
    }
}
