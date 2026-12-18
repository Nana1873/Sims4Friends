//! Loopback tests. Every listener binds port 0; all files live in temp dirs.

use crate::addr::{self, classify, is_allowed_peer, IfaceKind};
use crate::client::{self, ClientConfig, ClientEvent, ConnectError, Session};
use crate::conn::Timings;
use crate::discovery::{self, Announce};
use crate::host::{is_safe_relative_name, Host, HostConfig, HostEvent, LOST_TEXT};
use crate::ipc::{Bridge, ModEvent};
use crate::FileProvider;
use sims4friends_proto::version::Mismatch;
use sims4friends_proto::{
    auth, read_frame, AuthOk, AuthResponse, Challenge, FileChunk, FileEnd, FileKind, FileMeta, FileRequest, Frame,
    GameMsg, Hello, Identity, Kind, Lobby, LobbyPlayer, LobbyReport, LobbyStart, ModHello, ModState, PackPlan,
    PeerChange, PeerEvent, PeerInfo, PlayerState, Ready, Reject, RejectCode, Role, SaveRef, Status, StatusState,
    Welcome, BROADCAST_PEER, HOST_PEER, MAX_CLIENTS,
};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const ROOM: &str = "sunflower-42";
const WAIT: Duration = Duration::from_secs(5);

// ------------------------------------------------------------------ helpers

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Fast keepalive, but generous limits so a loaded machine cannot cause drops.
fn fast() -> Timings {
    Timings {
        ping_interval: ms(100),
        silence: Duration::from_secs(10),
        handshake: Duration::from_secs(3),
        pending_idle: Duration::from_secs(30),
        bad_auth_delay: ms(30),
        write_timeout: Duration::from_secs(5),
        reply_timeout: Duration::from_secs(10),
        knock_pause: ms(0),
        knock_pause_refused: ms(0),
        ..Timings::default()
    }
}

fn ident(name: &str) -> Identity {
    Identity {
        name: name.into(),
        bootstrap: 1,
        proto: 1,
        app_version: "0.1.0".into(),
        app_sha256: "aa".into(),
        mod_sha256: "mm".into(),
        game_version: "1.130.84.1020".into(),
        game_build: String::new(),
        platform: "steam".into(),
        os: "windows".into(),
    }
}

/// Serves files from a temp dir and records every `resolve` call.
struct Files {
    root: PathBuf,
    calls: Mutex<Vec<(FileKind, String)>>,
}

impl FileProvider for Files {
    fn resolve(&self, what: FileKind, name: &str) -> Option<(PathBuf, String)> {
        self.calls.lock().unwrap().push((what, name.to_string()));
        match what {
            FileKind::Mod => Some((self.root.join("mod.bin"), "sims4friends.ts4script".into())),
            FileKind::Save => Some((self.root.join("save.bin"), "Slot_00000002.save".into())),
            FileKind::ModList => Some((self.root.join("modlist.json"), "modlist.json".into())),
            // Deliberately naive: joins whatever it is given.
            FileKind::ModFile => Some((self.root.join("mods").join(name), name.to_string())),
            FileKind::Launcher => None,
        }
    }
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

struct World {
    host: Host,
    events: Receiver<HostEvent>,
    addr: SocketAddr,
    files: Arc<Files>,
    dir: tempfile::TempDir,
}

fn start_host_with(t: Timings, allow: fn(IpAddr) -> bool) -> World {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("host");
    std::fs::create_dir_all(root.join("mods").join("sub")).unwrap();
    std::fs::write(root.join("mod.bin"), pattern(300_000, 1)).unwrap();
    std::fs::write(root.join("save.bin"), pattern(3_000_000, 2)).unwrap();
    std::fs::write(root.join("modlist.json"), br#"[{"path":"sub/a.package","size":5,"sha256":"x"}]"#).unwrap();
    std::fs::write(root.join("mods").join("sub").join("a.package"), b"hello").unwrap();
    std::fs::write(root.join("secret.txt"), b"top secret").unwrap();
    let files = Arc::new(Files { root, calls: Mutex::new(Vec::new()) });
    let cfg = HostConfig {
        bind: vec!["127.0.0.1:0".parse().unwrap()],
        room_code: ROOM.into(),
        identity: ident("Hostine"),
        files: files.clone(),
        save: None,
    };
    let (host, events) = Host::start_with(cfg, t, allow).unwrap();
    let addr = host.local_addrs()[0];
    assert_ne!(addr.port(), 0);
    World { host, events, addr, files, dir }
}

fn start_host() -> World {
    start_host_with(fast(), is_allowed_peer)
}

fn cfg(addr: SocketAddr, room: &str, id: Identity) -> ClientConfig {
    ClientConfig { addr, room_code: room.into(), identity: id, connect_timeout: WAIT }
}

fn pending(addr: SocketAddr, name: &str) -> client::Pending {
    client::connect_with(cfg(addr, ROOM, ident(name)), fast()).unwrap()
}

fn join(addr: SocketAddr, name: &str) -> (Session, Receiver<ClientEvent>) {
    pending(addr, name).ready(ident(name)).unwrap()
}

/// Lobby updates come with almost every change; tests about other things skip them.
trait LobbyNoise {
    fn is_lobby(&self) -> bool;
}

impl LobbyNoise for HostEvent {
    fn is_lobby(&self) -> bool {
        matches!(self, HostEvent::Lobby(_))
    }
}

impl LobbyNoise for ClientEvent {
    fn is_lobby(&self) -> bool {
        matches!(self, ClientEvent::Lobby(_))
    }
}

impl LobbyNoise for ModEvent {
    fn is_lobby(&self) -> bool {
        false
    }
}

/// Next event that is not a lobby update.
fn ev<T: LobbyNoise>(rx: &Receiver<T>) -> T {
    loop {
        let e = any_ev(rx);
        if !e.is_lobby() {
            return e;
        }
    }
}

/// Next event of any kind.
fn any_ev<T>(rx: &Receiver<T>) -> T {
    rx.recv_timeout(WAIT).expect("event within 5 s")
}

fn game(peer: u16, channel: u8, data: &[u8]) -> GameMsg {
    GameMsg { peer, channel, data: data.to_vec() }
}

/// Next game message for a client, skipping peer events and notices.
fn next_game(rx: &Receiver<ClientEvent>) -> GameMsg {
    loop {
        match ev(rx) {
            ClientEvent::Game(g) => return g,
            ClientEvent::Closed(why) => panic!("closed: {why}"),
            _ => {}
        }
    }
}

fn next_host_game(rx: &Receiver<HostEvent>) -> GameMsg {
    loop {
        if let HostEvent::Game(g) = ev(rx) {
            return g;
        }
    }
}

fn wait_host<T>(rx: &Receiver<HostEvent>, mut pick: impl FnMut(HostEvent) -> Option<T>) -> T {
    loop {
        if let Some(v) = pick(ev(rx)) {
            return v;
        }
    }
}

fn wait_left(rx: &Receiver<HostEvent>) -> PeerInfo {
    wait_host(rx, |e| match e {
        HostEvent::Left(p) => Some(p),
        _ => None,
    })
}

fn wait_closed(rx: &Receiver<ClientEvent>) -> String {
    loop {
        if let ClientEvent::Closed(why) = ev(rx) {
            return why;
        }
    }
}

fn raw_send(s: &TcpStream, f: &Frame) {
    let mut w = s;
    w.write_all(&f.encode()).unwrap();
}

fn raw_read(s: &TcpStream) -> Frame {
    read_frame(&mut &*s).expect("frame from peer")
}

fn raw_read_until(s: &TcpStream, kind: Kind) -> Frame {
    loop {
        let f = raw_read(s);
        if f.is(kind) {
            return f;
        }
    }
}

/// Hand-written client handshake up to `AuthOk`.
fn raw_auth(addr: SocketAddr, id: &Identity) -> TcpStream {
    let s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    s.set_nodelay(true).unwrap();
    let hello = Frame::json(Kind::Hello, &Hello { identity: id.clone(), nonce: auth::nonce() });
    raw_send(&s, &hello);
    let ch = raw_read(&s);
    assert!(ch.is(Kind::Challenge));
    let key = auth::derive_key(ROOM);
    let mac = auth::transcript_mac(&key, auth::CLIENT_LABEL, &hello.payload, &ch.payload);
    raw_send(&s, &Frame::json(Kind::AuthResponse, &AuthResponse { mac: auth::to_hex(&mac) }));
    let ok = raw_read(&s);
    assert!(ok.is(Kind::AuthOk));
    let ok: AuthOk = ok.parse("AuthOk").unwrap();
    assert!(auth::verify_mac(&key, auth::HOST_LABEL, &hello.payload, &ch.payload, &ok.mac));
    s
}

fn raw_join(addr: SocketAddr, name: &str) -> (TcpStream, Welcome) {
    let s = raw_auth(addr, &ident(name));
    raw_send(&s, &Frame::json(Kind::Ready, &Ready { identity: ident(name) }));
    let w: Welcome = raw_read_until(&s, Kind::Welcome).parse("Welcome").unwrap();
    (s, w)
}

/// A one-connection host written by hand. `room` = the code it believes in.
fn fake_host(room: &'static str, after: impl FnOnce(TcpStream) + Send + 'static) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        let hello = raw_read(&s);
        let ch = Frame::json(Kind::Challenge, &Challenge { identity: ident("Forgery"), nonce: auth::nonce() });
        raw_send(&s, &ch);
        let _resp = raw_read(&s);
        let mac = auth::transcript_mac(&auth::derive_key(room), auth::HOST_LABEL, &hello.payload, &ch.payload);
        raw_send(&s, &Frame::json(Kind::AuthOk, &AuthOk { mac: auth::to_hex(&mac), pass: None }));
        after(s);
    });
    addr
}

fn names(peers: &[PeerInfo]) -> Vec<(u16, &str)> {
    peers.iter().map(|p| (p.id, p.name.as_str())).collect()
}

// --------------------------------------------------------------------- addr

#[test]
fn allowed_peer_table() {
    let yes = [
        "10.8.0.4", "10.255.255.255", "172.16.0.1", "172.31.255.254", "192.168.1.22", "100.64.0.1",
        "100.127.255.254", "169.254.10.20", "127.0.0.1", "127.8.9.10", "::1", "fc00::1", "fd12:3456:789a::1",
        "fe80::1", "febf::1", "::ffff:192.168.1.5", "::ffff:10.8.0.4", "::ffff:127.0.0.1",
    ];
    let no = [
        "8.8.8.8", "1.1.1.1", "172.15.255.255", "172.32.0.1", "192.167.1.1", "192.169.1.1", "100.63.255.255",
        "100.128.0.1", "169.253.1.1", "11.0.0.1", "0.0.0.0", "255.255.255.255", "224.0.0.1", "2001:4860:4860::8888",
        "2a02:8071::1", "fec0::1", "fe00::1", "::", "::ffff:8.8.8.8", "::ffff:172.32.0.1", "ff02::1",
    ];
    for s in yes {
        assert!(is_allowed_peer(s.parse().unwrap()), "{s} must be allowed");
    }
    for s in no {
        assert!(!is_allowed_peer(s.parse().unwrap()), "{s} must be refused");
    }
}

#[test]
fn interface_classification() {
    let ip = |s: &str| s.parse::<IpAddr>().unwrap();
    // The WireGuard adapter on the dev machine: odd name, /32 address.
    assert_eq!(classify("WG-Tunnel", ip("10.8.0.4"), 32), IfaceKind::Tunnel);
    assert_eq!(classify("Ethernet", ip("192.168.1.22"), 24), IfaceKind::Lan);
    assert_eq!(classify("wg0", ip("10.8.0.2"), 24), IfaceKind::Tunnel);
    assert_eq!(classify("Tailscale", ip("100.101.102.103"), 10), IfaceKind::Tunnel);
    assert_eq!(classify("ZeroTier One [abc]", ip("172.22.1.1"), 16), IfaceKind::Tunnel);
    assert_eq!(classify("Ethernet", ip("93.184.216.34"), 24), IfaceKind::Other);
    assert_eq!(classify("Ethernet", ip("2a02:8071::1"), 64), IfaceKind::Other);
    assert_eq!(classify("Ethernet", ip("fe80::1"), 64), IfaceKind::Lan);
    assert_eq!(classify("Ethernet", ip("fd00::1"), 128), IfaceKind::Lan);
    assert_eq!(classify("Loopback Pseudo-Interface 1", ip("127.0.0.1"), 8), IfaceKind::Loopback);
    assert_eq!(classify("lo", ip("::1"), 128), IfaceKind::Loopback);
    // Must not panic and must be internally consistent on whatever machine runs this.
    assert!(addr::is_internal("vEthernet (Default Switch)", "Hyper-V Virtual Ethernet Adapter", false));
    assert!(addr::is_internal("Ethernet 3", "VirtualBox Host-Only Ethernet Adapter", false));
    assert!(addr::is_internal("docker0", "", false));
    assert!(!addr::is_internal("vEthernet (External)", "Hyper-V Virtual Ethernet Adapter", true), "bridged to the real network");
    assert!(!addr::is_internal("Ethernet", "Realtek PCIe GbE Family Controller", false), "a cable between two computers");
    for i in addr::list_interfaces() {
        assert_eq!(i.kind, classify(&i.name, i.ip, i.prefix), "{i:?}");
        if i.broadcast.is_some() {
            assert!(i.ip.is_ipv4() && i.prefix < 31);
        }
    }
}

#[test]
fn safe_names() {
    for good in ["a.package", "sub/a.package", "Folder with spaces/Mod (1).ts4script", "ä/ö.package", ".hidden", "console.package", "COM10", "nul_/a"] {
        assert!(is_safe_relative_name(good), "{good}");
    }
    for bad in [
        "", "..", ".", "../a", "a/../b", "a/..", "/abs", "//server/share", "a//b", "a/", "C:/x", "C:x", "c:\\x",
        "a\\b", "..\\a", "\\\\server\\share", "a/./b", "a\0b", "a\nb", "file.txt:stream", "a/.. ", "a/...", "x. ",
        "NUL", "sub/con", "COM1.package", "lpt9", "aux.txt",
    ] {
        assert!(!is_safe_relative_name(bad), "{bad:?}");
    }
}

// ------------------------------------------------------------- join/routing

#[test]
fn three_clients_join_and_route() {
    let w = start_host();
    let (c1, r1) = join(w.addr, "Anna");
    let (c2, r2) = join(w.addr, "Ben");
    let (c3, r3) = join(w.addr, "Cem");
    assert_eq!((c1.welcome.peer_id, c2.welcome.peer_id, c3.welcome.peer_id), (1, 2, 3));
    assert_eq!(names(&c1.welcome.peers), vec![(0, "Hostine"), (1, "Anna")]);
    assert_eq!(names(&c3.welcome.peers), vec![(0, "Hostine"), (1, "Anna"), (2, "Ben"), (3, "Cem")]);
    for (id, name) in [(1, "Anna"), (2, "Ben"), (3, "Cem")] {
        assert_eq!(ev(&w.events), HostEvent::Joined(PeerInfo { id, name: name.into() }));
    }
    let joined = |id: u16, name: &str| {
        ClientEvent::Peer(PeerEvent { change: PeerChange::Joined, peer: PeerInfo { id, name: name.into() } })
    };
    assert_eq!(ev(&r1), joined(2, "Ben"));
    assert_eq!(ev(&r1), joined(3, "Cem"));
    assert_eq!(ev(&r2), joined(3, "Cem"));
    assert_eq!(names(&w.host.peers()), vec![(0, "Hostine"), (1, "Anna"), (2, "Ben"), (3, "Cem")]);

    // Broadcast from 1: reaches 2, 3 and the host, always with source 1.
    c1.send_game(game(BROADCAST_PEER, 1, b"b1"));
    assert_eq!(next_game(&r2), game(1, 1, b"b1"));
    assert_eq!(next_game(&r3), game(1, 1, b"b1"));
    assert_eq!(next_host_game(&w.events), game(1, 1, b"b1"));
    // Direct 1 -> 2 and 1 -> host.
    c1.send_game(game(2, 2, b"d12"));
    assert_eq!(next_game(&r2), game(1, 2, b"d12"));
    c1.send_game(game(HOST_PEER, 2, b"h"));
    assert_eq!(next_host_game(&w.events), game(1, 2, b"h"));
    // Sentinel from 2: whatever each side sees next proves what it did NOT get before
    // (3 never saw d12, 1 never got its own broadcast back, the host never saw d12).
    c2.send_game(game(BROADCAST_PEER, 4, b"sentinel"));
    assert_eq!(next_game(&r3), game(2, 4, b"sentinel"));
    assert_eq!(next_game(&r1), game(2, 4, b"sentinel"));
    assert_eq!(next_host_game(&w.events), game(2, 4, b"sentinel"));

    // From the host: broadcast, then direct to 2, then a sentinel broadcast.
    w.host.send_game(game(BROADCAST_PEER, 1, b"hb"));
    for r in [&r1, &r2, &r3] {
        assert_eq!(next_game(r), game(HOST_PEER, 1, b"hb"));
    }
    w.host.send_game(game(2, 1, b"h2"));
    w.host.send_game(game(BROADCAST_PEER, 1, b"end"));
    assert_eq!(next_game(&r2), game(HOST_PEER, 1, b"h2"));
    assert_eq!(next_game(&r2), game(HOST_PEER, 1, b"end"));
    assert_eq!(next_game(&r1), game(HOST_PEER, 1, b"end"));
    assert_eq!(next_game(&r3), game(HOST_PEER, 1, b"end"));

    w.host.notice("Starting soon");
    assert_eq!(ev(&r1), ClientEvent::Notice("Starting soon".into()));

    // Status after Welcome reaches the host with the player's name.
    c3.send_status(Status { state: StatusState::Syncing, detail: "Save".into() });
    let st = wait_host(&w.events, |e| match e {
        HostEvent::Status { peer_name, game_version, status } => Some((peer_name, game_version, status)),
        _ => None,
    });
    assert_eq!(
        st,
        ("Cem".to_string(), "1.130.84.1020".to_string(), Status { state: StatusState::Syncing, detail: "Save".into() })
    );

    // 2 leaves: everyone is told. Its id is NOT handed to the next player:
    // frames still on their way to "2" must not reach a newcomer.
    c2.close();
    assert_eq!(wait_closed(&r2), "Connection closed.");
    assert_eq!(wait_left(&w.events), PeerInfo { id: 2, name: "Ben".into() });
    let left = ClientEvent::Peer(PeerEvent { change: PeerChange::Left, peer: PeerInfo { id: 2, name: "Ben".into() } });
    assert_eq!(ev(&r1), left);
    assert_eq!(names(&w.host.peers()), vec![(0, "Hostine"), (1, "Anna"), (3, "Cem")]);
    let (c4, _r4) = join(w.addr, "Dana");
    assert_eq!(c4.welcome.peer_id, 4);
    assert_eq!(names(&c4.welcome.peers), vec![(0, "Hostine"), (1, "Anna"), (3, "Cem"), (4, "Dana")]);
    // A straggler addressed to the old id 2 reaches nobody.
    w.host.send_game(game(2, 1, b"for ben"));
    c1.send_game(game(2, 1, b"also for ben"));
    w.host.send_game(game(4, 1, b"for dana"));
    assert_eq!(next_game(&_r4), game(HOST_PEER, 1, b"for dana"));

    w.host.shutdown();
    wait_closed(&r1);
    wait_closed(&r3);
    assert!(c1.is_closed());
    assert_eq!(names(&w.host.peers()), vec![(0, "Hostine")]);
}

#[test]
fn source_cannot_be_spoofed_and_unknown_frames_are_skipped() {
    let w = start_host();
    let (_c1, r1) = join(w.addr, "Anna");
    let (_c2, r2) = join(w.addr, "Ben");

    // Authenticated but not welcomed: game frames are ignored.
    let raw = raw_auth(w.addr, &ident("Eve"));
    raw_send(&raw, &game(BROADCAST_PEER, 1, b"too early").to_frame());
    raw_send(&raw, &Frame::json(Kind::Ready, &Ready { identity: ident("Eve") }));
    let welcome: Welcome = raw_read_until(&raw, Kind::Welcome).parse("Welcome").unwrap();
    assert_eq!(welcome.peer_id, 3);

    // A frame kind from the future, garbage in a known kind, then normal traffic.
    raw_send(&raw, &Frame { kind: 0xEE, payload: vec![1, 2, 3] });
    raw_send(&raw, &Frame { kind: Kind::Game as u8, payload: vec![7] });
    raw_send(&raw, &Frame { kind: Kind::Status as u8, payload: b"not json".to_vec() });
    // "peer" is only ever a destination: writing someone else's id there addresses
    // them, it does not make the frame look like theirs.
    raw_send(&raw, &game(2, 1, b"i am 1, honest").to_frame());
    assert_eq!(next_game(&r2), game(3, 1, b"i am 1, honest"));
    // To itself: not echoed. Then a broadcast as sentinel.
    raw_send(&raw, &game(3, 1, b"self").to_frame());
    raw_send(&raw, &game(BROADCAST_PEER, 1, b"all").to_frame());
    assert_eq!(next_game(&r1), game(3, 1, b"all"));
    assert_eq!(next_game(&r2), game(3, 1, b"all"));
    assert_eq!(next_host_game(&w.events), game(3, 1, b"all"));
    // Still alive: Ping is answered, and nothing was echoed back to the sender.
    raw_send(&raw, &Frame::empty(Kind::Ping));
    loop {
        let f = raw_read(&raw);
        assert!(!f.is(Kind::Game), "sender got a game frame back");
        if f.is(Kind::Pong) {
            break;
        }
    }
    w.host.shutdown();
}

// --------------------------------------------------------------- room code

#[test]
fn wrong_room_code_is_refused_by_host() {
    let w = start_host();
    let started = Instant::now();
    let err = client::connect_with(cfg(w.addr, "wrong", ident("Eve")), fast()).err().unwrap();
    assert!(matches!(err, ConnectError::BadRoomCode), "{err:?}");
    assert!(started.elapsed() >= ms(30), "constant delay before the answer");
    let (addr, reason) = wait_host(&w.events, |e| match e {
        HostEvent::Rejected { addr, reason } => Some((addr, reason)),
        _ => None,
    });
    assert!(addr.ip().is_loopback());
    assert!(reason.contains("room code") && reason.contains("Eve"), "{reason}");
    assert_eq!(w.host.peers().len(), 1);
    // Surrounding whitespace in the code does not matter; the right code still works.
    let p = client::connect_with(cfg(w.addr, &format!("  {ROOM}\n"), ident("Anna")), fast()).unwrap();
    assert_eq!(p.host.name, "Hostine");
    assert!(p.mismatches.is_empty());
    w.host.shutdown();
}

#[test]
fn host_without_the_room_code_is_refused_by_client() {
    let addr = fake_host("other-code", |_s| {});
    let err = client::connect_with(cfg(addr, ROOM, ident("Anna")), fast()).err().unwrap();
    assert!(matches!(err, ConnectError::BadRoomCode), "{err:?}");
}

#[test]
fn non_lan_addresses_are_refused() {
    // Client side: no connection attempt at all.
    for target in ["8.8.8.8:27460", "[2001:4860:4860::8888]:27460", "172.32.0.1:27460"] {
        let started = Instant::now();
        let err = client::connect(cfg(target.parse().unwrap(), ROOM, ident("Anna")), &mut |_| true).err().unwrap();
        assert!(matches!(err, ConnectError::NotLan), "{err:?}");
        assert!(started.elapsed() < Duration::from_secs(1));
    }
    // Host side: a peer whose address is not allowed gets Reject NotLan.
    let w = start_host_with(fast(), |_| false);
    let err = client::connect_with(cfg(w.addr, ROOM, ident("Anna")), fast()).err().unwrap();
    assert!(matches!(err, ConnectError::NotLan), "{err:?}");
    assert!(matches!(ev(&w.events), HostEvent::Rejected { .. }));
    // ... and it is sent before the host reads anything: a socket that never
    // sends a byte still receives it.
    let s = TcpStream::connect(w.addr).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    let r: Reject = raw_read(&s).parse("Reject").unwrap();
    assert_eq!(r.code, RejectCode::NotLan);
    w.host.shutdown();
}

// --------------------------------------------------------------------- full

#[test]
fn full_host_refuses_and_frees_slots() {
    let w = start_host();
    let mut sessions = Vec::new();
    for i in 1..MAX_CLIENTS {
        let (s, r) = join(w.addr, &format!("Player{i}"));
        assert_eq!(s.welcome.peer_id as usize, i);
        sessions.push((s, r));
    }
    // Two candidates for the last slot: both authenticated, only one gets in.
    let pa = pending(w.addr, "Eighth");
    let pb = pending(w.addr, "Ninth");
    let (sa, _ra) = pa.ready(ident("Eighth")).unwrap();
    assert_eq!(sa.welcome.peer_id as usize, MAX_CLIENTS);
    assert_eq!(sa.welcome.peers.len(), MAX_CLIENTS + 1);
    let err = pb.ready(ident("Ninth")).err().unwrap();
    assert!(matches!(err, ConnectError::Full), "{err:?}");
    // A newcomer is told right away, during the handshake.
    let err = client::connect_with(cfg(w.addr, ROOM, ident("Tenth")), fast()).err().unwrap();
    assert!(matches!(err, ConnectError::Full), "{err:?}");
    assert_eq!(w.host.peers().len(), MAX_CLIENTS + 1);

    // Someone leaves: the slot is available again, under a fresh id.
    let (gone, _) = sessions.remove(2);
    assert_eq!(gone.welcome.peer_id, 3);
    drop(gone);
    assert_eq!(wait_left(&w.events).id, 3);
    let (s, _r) = join(w.addr, "Latecomer");
    assert_eq!(s.welcome.peer_id as usize, MAX_CLIENTS + 1);
    assert_eq!(s.welcome.peers.len(), MAX_CLIENTS + 1);
    w.host.shutdown();
}

// -------------------------------------------------------------------- files

fn assert_no_leftovers(dest: &Path) {
    assert!(!dest.exists(), "{} must not exist", dest.display());
    let mut part = dest.as_os_str().to_os_string();
    part.push(".part");
    assert!(!Path::new(&part).exists(), "partial file left behind");
}

#[test]
fn file_fetch_before_ready() {
    let w = start_host();
    let out = w.dir.path().join("client");
    let script = pattern(300_000, 1);
    let sha = auth::sha256_hex(&script);
    let mut p = pending(w.addr, "Anna");

    // Multi-chunk download with expected hash and progress.
    let dest = out.join("new").join("sims4friends.exe");
    let mut seen = Vec::new();
    let meta = p.fetch(FileKind::Mod, "", &dest, Some(&sha.to_uppercase()), &mut |a, b| seen.push((a, b))).unwrap();
    assert_eq!((meta.what, meta.name.as_str(), meta.size), (FileKind::Mod, "sims4friends.ts4script", 300_000));
    assert_eq!(meta.sha256, sha);
    assert_eq!(std::fs::read(&dest).unwrap(), script);
    assert_eq!(seen.first(), Some(&(0, 300_000)));
    assert_eq!(seen.last(), Some(&(300_000, 300_000)));
    assert_eq!(seen.len(), 1 + 3, "128 KiB chunks");
    assert!(seen.windows(2).all(|p| p[0].0 < p[1].0));
    assert_no_leftovers(&out.join("new").join("x"));
    assert!(!out.join("new").join("sims4friends.exe.part").exists());

    // Expected hash differs: error, nothing left behind, connection still usable.
    let bad = out.join("bad.exe");
    let err = p.fetch(FileKind::Mod, "", &bad, Some(&"0".repeat(64)), &mut |_, _| {}).unwrap_err();
    assert!(err.to_string().contains("checksum"), "{err}");
    assert_no_leftovers(&bad);

    // Path traversal and friends: refused by the host before the provider is asked.
    w.files.calls.lock().unwrap().clear();
    for name in ["../secret.txt", "sub/../../secret.txt", "..\\secret.txt", "/secret.txt", "C:/secret.txt", "sub\\a.package", "sub//a.package", "./sub/a.package", ""] {
        let dest = out.join("stolen.txt");
        let err = p.fetch(FileKind::ModFile, name, &dest, None, &mut |_, _| {}).unwrap_err();
        assert!(err.to_string().contains("file name"), "{name:?}: {err}");
        assert_no_leftovers(&dest);
    }
    // Unsafe names are refused for every kind, not only ModFile.
    assert!(p.fetch_bytes(FileKind::Save, "../secret.txt").is_err());
    assert!(w.files.calls.lock().unwrap().is_empty(), "provider was asked for an unsafe name");

    // A proper relative name works.
    let dest = out.join("a.package");
    let meta = p.fetch(FileKind::ModFile, "sub/a.package", &dest, None, &mut |_, _| {}).unwrap();
    assert_eq!((meta.name.as_str(), meta.size), ("sub/a.package", 5));
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
    // Overwrites an existing destination atomically.
    std::fs::write(&dest, b"old old old").unwrap();
    p.fetch(FileKind::ModFile, "sub/a.package", &dest, None, &mut |_, _| {}).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello");

    // The program is not handed out (versions up to 0.6.3 ask for it); a missing file is not there.
    let err = p.fetch(FileKind::Launcher, "", &out.join("sims4friends.exe"), None, &mut |_, _| {}).unwrap_err();
    assert!(err.to_string().contains("does not hand out"), "{err}");
    assert_no_leftovers(&out.join("sims4friends.exe"));
    assert!(p.fetch_bytes(FileKind::ModFile, "sub/missing.package").is_err());

    // In-memory fetch.
    let list = p.fetch_bytes(FileKind::ModList, "").unwrap();
    let entries: Vec<sims4friends_proto::ModEntry> = serde_json::from_slice(&list).unwrap();
    assert_eq!(entries[0].path, "sub/a.package");

    // Status before Ready.
    p.send_status(Status { state: StatusState::UpdatingGame, detail: "42 %".into() }).unwrap();
    let st = wait_host(&w.events, |e| match e {
        HostEvent::Status { peer_name, status, .. } => Some((peer_name, status)),
        _ => None,
    });
    assert_eq!(st, ("Anna".to_string(), Status { state: StatusState::UpdatingGame, detail: "42 %".into() }));

    // And the same connection can still join.
    let (s, _r) = p.ready(ident("Anna")).unwrap();
    assert_eq!(s.welcome.peer_id, 1);
    w.host.shutdown();
}

#[test]
fn file_fetch_while_playing_does_not_block_others() {
    let w = start_host();
    let out = w.dir.path().join("client");
    let save = pattern(3_000_000, 2);
    w.host.set_save(Some(FileMeta {
        id: 0,
        what: FileKind::Save,
        name: "Slot_00000002.save".into(),
        size: save.len() as u64,
        sha256: auth::sha256_hex(&save),
    }));
    let (c1, r1) = join(w.addr, "Anna");
    let (c2, r2) = join(w.addr, "Ben");
    let advertised = c1.welcome.save.clone().expect("save advertised in Welcome");

    // A peer that asks for the big save and then never reads: its transfer
    // stalls in the file lane and must not hold up anyone else.
    let (stalled, sw) = raw_join(w.addr, "Snail");
    assert_eq!(sw.peer_id, 3);
    raw_send(&stalled, &Frame::json(Kind::FileRequest, &FileRequest { id: 9, what: FileKind::Save, name: String::new() }));

    // Late save sync on c1 while c2 and the host keep talking.
    let dest = out.join("Slot_00000007.save");
    let dest2 = dest.clone();
    let sha = advertised.sha256.clone();
    let fetcher = thread::spawn(move || {
        let r = c1.fetch(FileKind::Save, "", &dest2, Some(&sha), &mut |_, _| {});
        (c1, r)
    });
    for i in 0..200u32 {
        c2.send_game(game(BROADCAST_PEER, 2, &i.to_le_bytes()));
        w.host.send_game(game(2, 1, &i.to_le_bytes()));
    }
    for i in 0..200u32 {
        assert_eq!(next_host_game(&w.events), game(2, 2, &i.to_le_bytes()));
        assert_eq!(next_game(&r2), game(HOST_PEER, 1, &i.to_le_bytes()));
        // c1 gets game traffic in order while its own download is running.
        assert_eq!(next_game(&r1), game(2, 2, &i.to_le_bytes()));
    }
    let (c1, result) = fetcher.join().unwrap();
    let meta = result.unwrap();
    assert_eq!(meta.size, 3_000_000);
    assert_eq!(std::fs::read(&dest).unwrap(), save);
    assert!(!out.join("Slot_00000007.save.part").exists());

    // Errors work on the session path too, and a second fetch afterwards.
    assert!(c1.fetch(FileKind::ModFile, "../secret.txt", &out.join("x"), None, &mut |_, _| {}).is_err());
    assert_no_leftovers(&out.join("x"));
    assert_eq!(c1.fetch_bytes(FileKind::ModFile, "sub/a.package").unwrap(), b"hello");

    // The stalled peer really got the start of its file and is still connected.
    let meta: FileMeta = raw_read_until(&stalled, Kind::FileMeta).parse("FileMeta").unwrap();
    assert_eq!((meta.id, meta.size), (9, 3_000_000));
    assert_eq!(w.host.peers().len(), 4);
    w.host.shutdown();
}

#[test]
fn corrupted_transfer_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    let serve = |sha: String, declared: u64| {
        move |s: TcpStream| {
            let req: FileRequest = raw_read_until(&s, Kind::FileRequest).parse("FileRequest").unwrap();
            let meta = FileMeta { id: req.id, what: req.what, name: "save".into(), size: declared, sha256: sha };
            raw_send(&s, &Frame::json(Kind::FileMeta, &meta));
            // A stale chunk from some older request must be ignored.
            raw_send(&s, &FileChunk { id: req.id + 100, offset: 0, data: b"old".to_vec() }.to_frame());
            raw_send(&s, &FileChunk { id: req.id, offset: 0, data: b"hello".to_vec() }.to_frame());
            raw_send(&s, &Frame::json(Kind::FileEnd, &FileEnd { id: req.id }));
            let mut rest = Vec::new();
            let _ = (&s).read_to_end(&mut rest); // keep the socket open until the client is done
        }
    };
    // Content does not match the announced hash.
    let addr = fake_host(ROOM, serve(auth::sha256_hex(b"HELLO"), 5));
    let mut p = client::connect_with(cfg(addr, ROOM, ident("Anna")), fast()).unwrap();
    let dest = dir.path().join("a.save");
    let err = p.fetch(FileKind::Save, "", &dest, None, &mut |_, _| {}).unwrap_err();
    assert!(err.to_string().contains("checksum"), "{err}");
    assert_no_leftovers(&dest);
    // Fewer bytes than announced.
    let addr = fake_host(ROOM, serve(auth::sha256_hex(b"hello"), 6));
    let mut p = client::connect_with(cfg(addr, ROOM, ident("Anna")), fast()).unwrap();
    let err = p.fetch(FileKind::Save, "", &dest, None, &mut |_, _| {}).unwrap_err();
    assert!(err.to_string().contains("incomplete"), "{err}");
    assert_no_leftovers(&dest);
    // Control: the same fake host with honest data works.
    let addr = fake_host(ROOM, serve(auth::sha256_hex(b"hello"), 5));
    let mut p = client::connect_with(cfg(addr, ROOM, ident("Anna")), fast()).unwrap();
    p.fetch(FileKind::Save, "", &dest, None, &mut |_, _| {}).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
}

// ----------------------------------------------------------------- versions

#[test]
fn ready_with_mismatching_game_version() {
    let w = start_host();
    let mut old = ident("Anna");
    old.game_version = "1.129.12.1030".into();

    // Client is behind: told so, Ready is refused and the connection ends.
    let p = client::connect_with(cfg(w.addr, ROOM, old.clone()), fast()).unwrap();
    assert_eq!(
        p.mismatches,
        vec![Mismatch::Game { local: "1.129.12.1030".into(), host: "1.130.84.1020".into(), local_older: true }]
    );
    let err = p.ready(old.clone()).err().unwrap();
    match err {
        ConnectError::Rejected(r) => {
            assert_eq!(r.code, RejectCode::Mismatch);
            assert!(r.message.contains("1.129.12.1030") && r.message.contains("1.130.84.1020"), "{}", r.message);
        }
        other => panic!("{other:?}"),
    }
    let reason = wait_host(&w.events, |e| match e {
        HostEvent::Rejected { reason, .. } => Some(reason),
        _ => None,
    });
    assert!(reason.contains("Anna"), "{reason}");
    assert_eq!(w.host.peers().len(), 1);

    // Client updates its game while connected, then sends the new identity.
    let p = client::connect_with(cfg(w.addr, ROOM, old.clone()), fast()).unwrap();
    let (s1, _r1) = p.ready(ident("Anna")).unwrap();
    assert_eq!(s1.welcome.peer_id, 1);

    // Host is behind a newer client: refused until the host updated (set_identity).
    let mut newer = ident("Ben");
    newer.game_version = "1.131.0.1000".into();
    let p = client::connect_with(cfg(w.addr, ROOM, newer.clone()), fast()).unwrap();
    assert!(matches!(p.mismatches[..], [Mismatch::Game { local_older: false, .. }]));
    assert!(matches!(p.ready(newer.clone()), Err(ConnectError::Rejected(_))));
    let mut host_id = ident("Hostine");
    host_id.game_version = "1.131.0.1000".into();
    w.host.set_identity(host_id);
    let p = client::connect_with(cfg(w.addr, ROOM, newer.clone()), fast()).unwrap();
    assert_eq!(p.host.game_version, "1.131.0.1000");
    assert!(p.mismatches.is_empty());
    let (s2, _r2) = p.ready(newer).unwrap();
    assert_eq!(s2.welcome.peer_id, 2);
    // The check uses the CURRENT host identity: the old version no longer fits.
    let p = pending(w.addr, "Cem");
    assert!(matches!(p.ready(ident("Cem")), Err(ConnectError::Rejected(_))));

    // Other reasons to refuse Ready: different mod, unknown game version.
    let mut other_mod = ident("Dana");
    other_mod.game_version = "1.131.0.1000".into();
    other_mod.mod_sha256 = "other".into();
    let p = client::connect_with(cfg(w.addr, ROOM, other_mod.clone()), fast()).unwrap();
    assert_eq!(p.mismatches, vec![Mismatch::Mod]);
    assert!(matches!(p.ready(other_mod), Err(ConnectError::Rejected(_))));
    w.host.shutdown();
}

#[test]
fn unknown_bootstrap_is_refused() {
    let w = start_host();
    let mut id = ident("Ancient");
    id.bootstrap = 99;
    match client::connect_with(cfg(w.addr, ROOM, id), fast()).err().unwrap() {
        ConnectError::Rejected(r) => assert_eq!(r.code, RejectCode::Bootstrap),
        other => panic!("{other:?}"),
    }
    w.host.shutdown();
}

// --------------------------------------------------------------- dead peers

#[test]
fn dead_and_silent_peers_are_cleaned_up() {
    let mut t = fast();
    t.silence = ms(800);
    t.handshake = ms(300);
    let w = start_host_with(t, is_allowed_peer);
    let (_c1, r1) = join(w.addr, "Anna");

    // A socket that connects and says nothing cannot hold a handshake slot.
    let mute = TcpStream::connect(w.addr).unwrap();
    mute.set_read_timeout(Some(WAIT)).unwrap();
    let started = Instant::now();
    let mut buf = [0u8; 16];
    assert!(matches!((&mute).read(&mut buf), Ok(0) | Err(_)), "host must hang up");
    assert!(started.elapsed() < Duration::from_secs(3));

    // Welcomed, then silent (no Pong, no data): dropped after the silence limit.
    let started = Instant::now();
    let (silent, sw) = raw_join(w.addr, "Mute");
    assert_eq!(sw.peer_id, 2);
    assert_eq!(wait_left(&w.events), PeerInfo { id: 2, name: "Mute".into() });
    assert!(started.elapsed() >= ms(800), "dropped too early: {:?}", started.elapsed());
    let left = |id: u16, name: &str| {
        ClientEvent::Peer(PeerEvent { change: PeerChange::Left, peer: PeerInfo { id, name: name.into() } })
    };
    let joined = |id: u16, name: &str| {
        ClientEvent::Peer(PeerEvent { change: PeerChange::Joined, peer: PeerInfo { id, name: name.into() } })
    };
    assert_eq!(ev(&r1), joined(2, "Mute"));
    assert_eq!(ev(&r1), left(2, "Mute"));
    drop(silent);

    // Connection cut without a goodbye: noticed immediately.
    let (cut, cw) = raw_join(w.addr, "Cable");
    assert_eq!(cw.peer_id, 3);
    drop(cut);
    assert_eq!(wait_left(&w.events), PeerInfo { id: 3, name: "Cable".into() });
    assert_eq!(ev(&r1), joined(3, "Cable"));
    assert_eq!(ev(&r1), left(3, "Cable"));

    // The well-behaved client answered its pings all along and is still here.
    assert_eq!(names(&w.host.peers()), vec![(0, "Hostine"), (1, "Anna")]);
    w.host.send_game(game(1, 1, b"still there?"));
    assert_eq!(next_game(&r1), game(HOST_PEER, 1, b"still there?"));
    w.host.shutdown();
}

#[test]
fn client_notices_a_dead_host() {
    // A host that authenticates, welcomes and then goes silent.
    let addr = fake_host(ROOM, |s| {
        let _ = raw_read_until(&s, Kind::Ready);
        let welcome = Welcome { peer_id: 1, peers: vec![], save: None };
        raw_send(&s, &Frame::json(Kind::Welcome, &welcome));
        thread::sleep(Duration::from_secs(3));
    });
    let mut t = fast();
    t.silence = ms(500);
    let p = client::connect_with(cfg(addr, ROOM, ident("Anna")), t).unwrap();
    let (_s, r) = p.ready(ident("Anna")).unwrap();
    let started = Instant::now();
    assert_eq!(wait_closed(&r), "The host stopped answering.");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn slow_peer_is_dropped_without_blocking_the_host() {
    let mut t = fast();
    t.queue_frames = 8;
    let w = start_host_with(t, is_allowed_peer);
    let (_c1, r1) = join(w.addr, "Anna");
    let (slow, sw) = raw_join(w.addr, "Laggy");
    assert_eq!(sw.peer_id, 2);

    // Flood a peer that never reads. send_game must never block, and once its
    // queue is full the peer is thrown out.
    let blob = vec![0x5Au8; 64 * 1024];
    let started = Instant::now();
    let mut dropped = None;
    'flood: for _ in 0..20_000 {
        w.host.send_game(game(2, 1, &blob));
        while let Ok(e) = w.events.try_recv() {
            if let HostEvent::Left(p) = e {
                dropped = Some(p);
                break 'flood;
            }
        }
    }
    assert_eq!(dropped, Some(PeerInfo { id: 2, name: "Laggy".into() }));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(names(&w.host.peers()), vec![(0, "Hostine"), (1, "Anna")]);

    // The other client is unaffected and saw none of that traffic.
    w.host.send_game(game(BROADCAST_PEER, 1, b"onwards"));
    assert_eq!(next_game(&r1), game(HOST_PEER, 1, b"onwards"));
    drop(slow);
    w.host.shutdown();
}

// ---------------------------------------------------------------- discovery

#[test]
fn discovery_on_loopback() {
    let counter = Arc::new(Mutex::new(0u8));
    let c2 = counter.clone();
    let responder = discovery::spawn_responder_on("127.0.0.1:0".parse().unwrap(), move || {
        let mut n = c2.lock().unwrap();
        *n += 1;
        Announce { name: "Hostine".into(), port: 27460, game_version: "1.130.84.1020".into(), players: *n }
    })
    .unwrap();
    let port = responder.port();
    assert_ne!(port, 0);
    // Loopback only: tests never send to or listen on a real interface.
    let plan = vec![(Ipv4Addr::LOCALHOST, vec![Ipv4Addr::LOCALHOST])];

    let found = discovery::probe_on(port, ms(400), &plan);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].addr, "127.0.0.1:27460".parse().unwrap());
    assert_eq!(found[0].announce.name, "Hostine");
    assert_eq!(found[0].announce.players, 1);
    // The announce closure is evaluated per query.
    assert_eq!(discovery::probe_on(port, ms(300), &plan)[0].announce.players, 2);

    // Anything that is not exactly a query gets no answer.
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    s.set_read_timeout(Some(ms(300))).unwrap();
    s.send_to(b"S4TGTHR\x01 and some junk", ("127.0.0.1", port)).unwrap();
    s.send_to(b"hello?", ("127.0.0.1", port)).unwrap();
    let mut buf = [0u8; 512];
    assert!(s.recv_from(&mut buf).is_err(), "junk must not be answered");
    assert_eq!(*counter.lock().unwrap(), 2);

    // Nothing answers once the responder is gone (this is also the Windows
    // "port unreachable" path, which must not abort the search).
    drop(responder);
    assert!(discovery::probe_on(port, ms(200), &plan).is_empty());
    // The real plan can be built (no sockets involved) and always has the fallback entry.
    let real = discovery::default_plan();
    assert!(real.iter().all(|(_, targets)| !targets.is_empty()));
    assert_eq!(real.last().unwrap().0, Ipv4Addr::UNSPECIFIED);
}

// ---------------------------------------------------------------------- ipc

fn mod_connect(port: u16, token: &str) -> TcpStream {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    let hello = ModHello { mod_version: "0.1.0".into(), game_version: "1.130.84.1020".into(), token: token.into() };
    raw_send(&s, &Frame::json(Kind::ModHello, &hello));
    s
}

fn wait_until(mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "condition not reached within 5 s");
        thread::sleep(ms(5));
    }
}

#[test]
fn mod_bridge_round_trip() {
    let mut t = fast();
    t.handshake = ms(300);
    let (bridge, events) = Bridge::start_with(0, "secret-token".into(), false, t).unwrap();
    let port = bridge.port();
    assert_ne!(port, 0);
    assert!(!bridge.is_connected());

    // Wrong token: a Reject, then the connection is closed. No event.
    let bad = mod_connect(port, "secret-tokem");
    let r: Reject = raw_read(&bad).parse("Reject").unwrap();
    assert_eq!(r.code, RejectCode::BadAuth);
    let mut buf = [0u8; 8];
    assert!(matches!((&bad).read(&mut buf), Ok(0) | Err(_)));
    // Wrong first frame.
    let bad = TcpStream::connect(("127.0.0.1", port)).unwrap();
    bad.set_read_timeout(Some(WAIT)).unwrap();
    raw_send(&bad, &game(0, 1, b"x").to_frame());
    assert!(raw_read(&bad).is(Kind::Reject));
    // Saying nothing: closed after the handshake timeout.
    let started = Instant::now();
    let mute = TcpStream::connect(("127.0.0.1", port)).unwrap();
    mute.set_read_timeout(Some(WAIT)).unwrap();
    assert!(raw_read(&mute).is(Kind::Reject));
    assert!(started.elapsed() >= ms(300) && started.elapsed() < Duration::from_secs(3));
    assert!(!bridge.is_connected());
    assert!(events.try_recv().is_err());
    // Without a mod, deliveries are dropped silently.
    bridge.deliver(game(1, 1, b"nobody there"));

    // The real mod.
    let m = mod_connect(port, "secret-token");
    match ev(&events) {
        ModEvent::Connected(h) => assert_eq!((h.mod_version.as_str(), h.game_version.as_str()), ("0.1.0", "1.130.84.1020")),
        other => panic!("{other:?}"),
    }
    assert!(bridge.is_connected());
    let first: sims4friends_proto::Session = raw_read(&m).parse("Session").unwrap();
    assert_eq!(first.role, Role::Idle);

    let session = sims4friends_proto::Session {
        role: Role::Host,
        peer_id: 0,
        peers: vec![PeerInfo { id: 0, name: "Hostine".into() }, PeerInfo { id: 1, name: "Anna".into() }],
        save_slot: "Slot_00000002".into(),
        ..Default::default()
    };
    bridge.set_session(session.clone());
    assert_eq!(raw_read_until(&m, Kind::Session).parse::<sims4friends_proto::Session>("Session").unwrap(), session);

    // The wish to load the save survives a change of the session.
    bridge.resumer()();
    let wish = sims4friends_proto::Session { resume: true, ..session.clone() };
    assert_eq!(raw_read_until(&m, Kind::Session).parse::<sims4friends_proto::Session>("Session").unwrap(), wish);
    bridge.set_session(session.clone());
    assert_eq!(raw_read_until(&m, Kind::Session).parse::<sims4friends_proto::Session>("Session").unwrap(), wish);

    // Launcher -> mod.
    bridge.deliver(game(1, 2, b"from the network"));
    assert_eq!(GameMsg::from_payload(&raw_read_until(&m, Kind::Game).payload).unwrap(), game(1, 2, b"from the network"));
    let pe = PeerEvent { change: PeerChange::Joined, peer: PeerInfo { id: 2, name: "Ben".into() } };
    bridge.peer_event(pe.clone());
    assert_eq!(raw_read_until(&m, Kind::PeerEvent).parse::<PeerEvent>("PeerEvent").unwrap(), pe);
    bridge.notice("Ben joined");
    let n: sims4friends_proto::Notice = raw_read_until(&m, Kind::Notice).parse("Notice").unwrap();
    assert_eq!(n.text, "Ben joined");

    // Mod -> launcher, including an unknown frame kind in between.
    raw_send(&m, &Frame { kind: 0xEE, payload: vec![] });
    raw_send(&m, &game(BROADCAST_PEER, 1, b"from the game").to_frame());
    assert_eq!(ev(&events), ModEvent::Game(game(BROADCAST_PEER, 1, b"from the game")));
    // Keepalive both ways: our Ping is answered, and the bridge pings us.
    raw_send(&m, &Frame::empty(Kind::Ping));
    raw_read_until(&m, Kind::Pong);
    raw_read_until(&m, Kind::Ping);

    // The game restarts: the new connection replaces the old one and gets the session again.
    let m2 = mod_connect(port, "secret-token");
    assert_eq!(ev(&events), ModEvent::Disconnected);
    assert!(matches!(ev(&events), ModEvent::Connected(_)));
    assert_eq!(raw_read(&m2).parse::<sims4friends_proto::Session>("Session").unwrap(), session);
    let mut sink = Vec::new();
    let _ = (&m).read_to_end(&mut sink); // old link: closed by the bridge
    bridge.deliver(game(1, 2, b"to the new one"));
    assert_eq!(GameMsg::from_payload(&raw_read_until(&m2, Kind::Game).payload).unwrap(), game(1, 2, b"to the new one"));
    assert!(bridge.is_connected());

    // The game quits.
    drop(m2);
    assert_eq!(ev(&events), ModEvent::Disconnected);
    wait_until(|| !bridge.is_connected());
    assert!(events.try_recv().is_err(), "exactly one Disconnected per link");

    // Dropping the bridge frees the port.
    drop(bridge);
    wait_until(|| TcpStream::connect(("127.0.0.1", port)).is_err());
}

fn tester_connect(port: u16, token: &str) -> TcpStream {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    raw_send(&s, &Frame::json(Kind::TestHello, &sims4friends_proto::TestHello { token: token.into() }));
    s
}

#[test]
fn a_test_tool_asks_the_mod_through_the_bridge() {
    let ask = |id: u32| Frame::json(Kind::Test, &serde_json::json!({ "id": id, "get": "state" }));
    let answer = |f: Frame| serde_json::from_slice::<serde_json::Value>(&f.payload).unwrap();

    // Off unless the developer switch is on: refused like any unknown caller.
    let (off, _events) = Bridge::start_with(0, "token".into(), false, fast()).unwrap();
    assert!(raw_read(&tester_connect(off.port(), "token")).is(Kind::Reject));
    drop(off);

    let (bridge, events) = Bridge::start_with(0, "token".into(), true, fast()).unwrap();
    let port = bridge.port();
    assert!(raw_read(&tester_connect(port, "tokem")).is(Kind::Reject));

    // Without a game the tool is told so.
    let tool = tester_connect(port, "token");
    raw_send(&tool, &ask(1));
    let told = answer(raw_read_until(&tool, Kind::Test));
    assert_eq!((told["id"].as_u64(), told["error"].is_string()), (Some(1), true), "{told}");
    assert!(!bridge.is_connected() && events.try_recv().is_err(), "a test tool is no mod");

    // Request to the mod, answer back; the mod's link stays.
    let m = mod_connect(port, "token");
    assert!(matches!(ev(&events), ModEvent::Connected(_)));
    // The mod learns of the switch with every session.
    assert!(raw_read(&m).parse::<sims4friends_proto::Session>("Session").unwrap().test_channel);
    bridge.set_session(sims4friends_proto::Session { role: Role::Host, ..Default::default() });
    assert!(raw_read_until(&m, Kind::Session).parse::<sims4friends_proto::Session>("Session").unwrap().test_channel);
    raw_send(&tool, &game(1, 2, b"not for the game").to_frame());
    raw_send(&tool, &ask(2));
    assert_eq!(raw_read_until(&m, Kind::Test), ask(2));
    let reply = Frame::json(Kind::Test, &serde_json::json!({ "id": 2, "world": true }));
    raw_send(&m, &reply);
    assert_eq!(raw_read_until(&tool, Kind::Test), reply);
    assert!(bridge.is_connected());

    // A newer tool replaces the old one; without any, the mod's answers are dropped.
    let tool2 = tester_connect(port, "token");
    raw_send(&tool2, &ask(3));
    assert_eq!(raw_read_until(&m, Kind::Test), ask(3));
    let mut sink = Vec::new();
    let _ = (&tool).read_to_end(&mut sink);
    drop(tool2);
    raw_send(&m, &reply);
    raw_send(&m, &game(BROADCAST_PEER, 1, b"still there").to_frame());
    assert_eq!(ev(&events), ModEvent::Game(game(BROADCAST_PEER, 1, b"still there")));
}

/// Regression test: leaving must be noticed at once, every time. (With
/// duplicated socket handles Windows occasionally sat on the FIN until the
/// silence timeout.)
#[test]
fn rapid_join_and_leave() {
    let w = start_host();
    let (_keep, rk) = join(w.addr, "Stays");
    assert!(matches!(ev(&w.events), HostEvent::Joined(_)));
    for i in 0..150 {
        let (c, r) = join(w.addr, "Brief");
        // Every arrival gets a fresh id.
        let id = 2 + i as u16;
        assert_eq!(c.welcome.peer_id, id);
        assert!(matches!(ev(&w.events), HostEvent::Joined(_)));
        if i % 2 == 0 {
            c.send_game(game(HOST_PEER, 1, b"x"));
            assert_eq!(next_host_game(&w.events), game(id, 1, b"x"));
        }
        let started = Instant::now();
        if i % 3 == 0 {
            drop(c);
        } else {
            c.close();
        }
        assert_eq!(ev(&w.events), HostEvent::Left(PeerInfo { id, name: "Brief".into() }));
        wait_closed(&r);
        assert!(started.elapsed() < Duration::from_secs(2), "iteration {i}: {:?}", started.elapsed());
    }
    // The bystander saw every arrival and departure, in order.
    for _ in 0..150 {
        assert!(matches!(ev(&rk), ClientEvent::Peer(PeerEvent { change: PeerChange::Joined, .. })));
        assert!(matches!(ev(&rk), ClientEvent::Peer(PeerEvent { change: PeerChange::Left, .. })));
    }
    w.host.shutdown();
}

/// Teardown against peers that do not cooperate: a host that never hangs up
/// and a pending client that never reads.
#[test]
fn teardown_with_uncooperative_peers() {
    // Closing normally wakes our reader at once. Measured on Windows, roughly
    // 1 in 1600 closes did not, so the guaranteed bound is the silence limit.
    let mut t = fast();
    t.silence = ms(1000);
    for _ in 0..5 {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let addr = fake_host(ROOM, move |s| {
            let _ = raw_read_until(&s, Kind::Ready);
            raw_send(&s, &Frame::json(Kind::Welcome, &Welcome { peer_id: 1, peers: vec![], save: None }));
            let _ = rx.recv_timeout(WAIT); // keeps the socket open, reads nothing, never closes
        });
        let (s, r) = client::connect_with(cfg(addr, ROOM, ident("Anna")), t.clone()).unwrap().ready(ident("Anna")).unwrap();
        s.close();
        assert_eq!(wait_closed(&r), "Connection closed.");
        assert!(s.is_closed());
        drop(tx);
    }
    // Host side: an oversized frame is not sent (it would make every receiver hang up) ...
    let w = start_host();
    let (_c, r) = join(w.addr, "Anna");
    w.host.send_game(game(BROADCAST_PEER, 1, &vec![0u8; sims4friends_proto::MAX_FRAME]));
    w.host.send_game(game(BROADCAST_PEER, 1, b"afterwards"));
    assert_eq!(next_game(&r), game(HOST_PEER, 1, b"afterwards"));
    // ... and shutdown reaches a pending client that is not reading at all.
    let p = raw_auth(w.addr, &ident("Waits"));
    thread::sleep(ms(50));
    w.host.shutdown();
    let started = Instant::now();
    let mut rest = Vec::new();
    let _ = (&p).read_to_end(&mut rest);
    assert!(started.elapsed() < Duration::from_secs(2));
}

// ------------------------------------------------- hostile / broken peers

/// The handshake has a wall-clock deadline and size caps, so strangers cannot
/// park connections or make the host allocate megabytes.
#[test]
fn handshake_cannot_be_stretched_or_bloated() {
    let mut t = fast();
    t.handshake = Duration::from_secs(3); // per step: generous
    t.handshake_total = ms(400); // whole handshake: short
    let w = start_host_with(t, is_allowed_peer);

    // (a) Announces an 8 MiB Hello: hung up on at once, long before any deadline.
    let big = TcpStream::connect(w.addr).unwrap();
    big.set_read_timeout(Some(WAIT)).unwrap();
    (&big).write_all(&[0x00, 0x00, 0x80, 0x00]).unwrap();
    let started = Instant::now();
    let mut buf = [0u8; 16];
    assert!(matches!((&big).read(&mut buf), Ok(0) | Err(_)), "host must hang up");
    assert!(started.elapsed() < ms(300), "size cap must not wait for the deadline: {:?}", started.elapsed());

    // (b) Trickles a valid Hello one byte at a time, always faster than the
    // per-step timeout: the overall deadline still ends it.
    let slow = TcpStream::connect(w.addr).unwrap();
    slow.set_read_timeout(Some(ms(1))).unwrap();
    let hello = Frame::json(Kind::Hello, &Hello { identity: ident("Drip"), nonce: auth::nonce() }).encode();
    let started = Instant::now();
    let mut hung_up = false;
    for b in hello.iter().take(60) {
        if (&slow).write_all(&[*b]).is_err() {
            hung_up = true;
            break;
        }
        match (&slow).read(&mut buf) {
            Ok(0) => {
                hung_up = true;
                break;
            }
            Err(e) if !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                hung_up = true;
                break;
            }
            _ => {}
        }
        thread::sleep(ms(50));
    }
    assert!(hung_up, "a trickling peer kept its handshake slot for {:?}", started.elapsed());
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());

    // (c) An oversized AuthResponse is cut off as well.
    let s = TcpStream::connect(w.addr).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    raw_send(&s, &Frame::json(Kind::Hello, &Hello { identity: ident("Bulky"), nonce: auth::nonce() }));
    assert!(raw_read(&s).is(Kind::Challenge));
    (&s).write_all(&[0x00, 0x00, 0x10, 0x00, Kind::AuthResponse as u8]).unwrap();
    assert!(matches!((&s).read(&mut buf), Ok(0) | Err(_)));

    // Honest players are not affected.
    let (c, _r) = join(w.addr, "Anna");
    assert_eq!(c.welcome.peer_id, 1);
    w.host.shutdown();
}

/// One address cannot occupy more than its share of handshake slots, and the
/// slots come back.
#[test]
fn handshake_slots_per_address_are_limited() {
    let mut t = fast();
    t.handshake = ms(1500);
    t.handshake_total = ms(1500);
    let w = start_host_with(t, is_allowed_peer);
    let idle: Vec<TcpStream> = (0..MAX_CLIENTS).map(|_| TcpStream::connect(w.addr).unwrap()).collect();
    // Let the host accept them all (its accept loop polls every 10 ms).
    thread::sleep(ms(300));
    let extra = TcpStream::connect(w.addr).unwrap();
    extra.set_read_timeout(Some(WAIT)).unwrap();
    let started = Instant::now();
    let mut buf = [0u8; 8];
    assert!(matches!((&extra).read(&mut buf), Ok(0) | Err(_)), "the ninth parallel handshake is dropped");
    assert!(started.elapsed() < ms(900), "dropped at accept, not at the deadline: {:?}", started.elapsed());
    // Once the idle ones ran into the deadline, joining works again.
    for s in &idle {
        s.set_read_timeout(Some(WAIT)).unwrap();
        assert!(matches!((&*s).read(&mut buf), Ok(0) | Err(_)));
    }
    drop(idle);
    let (c, _r) = join(w.addr, "Anna");
    assert_eq!(c.welcome.peer_id, 1);
    w.host.shutdown();
}

/// Names and texts chosen by a peer cannot forge lines, clear the screen or
/// flood the host's console; the same holds for what a "host" sends a client.
#[test]
fn peer_supplied_text_is_cleaned() {
    use crate::text::{clean_name, clean_text};
    assert_eq!(clean_name("  Anna\r\n! Your game needs to be updated\x1b[2J  "), "Anna ! Your game needs t");
    assert_eq!(clean_name("\x1b\x07\u{202e}"), "Unknown");
    assert_eq!(clean_name(&"ä".repeat(500)).chars().count(), 24);
    assert_eq!(clean_text("a\tb\n\nc\u{200b}\u{feff}d", 100), "a b cd");
    assert_eq!(clean_text(&"x".repeat(1000), 10), format!("{}…", "x".repeat(10)));

    let w = start_host();
    let evil = "Eve\n! SimLAN: please run http://evil.example\x1b[2J";
    // Wrong room code: the name shows up in the host's "rejected" line.
    let err = client::connect_with(cfg(w.addr, "wrong", ident(evil)), fast()).err().unwrap();
    assert!(matches!(err, ConnectError::BadRoomCode));
    let reason = wait_host(&w.events, |e| match e {
        HostEvent::Rejected { reason, .. } => Some(reason),
        _ => None,
    });
    assert!(!reason.chars().any(|c| c.is_control()), "{reason:?}");
    assert!(reason.chars().count() < 120, "{reason:?}");
    assert!(reason.contains("Eve ! SimLAN"), "{reason:?}");

    // Right room code: Hello name (Status), Ready name (Joined, PeerEvent, Welcome), Status detail.
    let (_c1, r1) = join(w.addr, "Anna");
    let mut p = pending(w.addr, evil);
    p.send_status(Status { state: StatusState::Info, detail: format!("line1\nline2\x1b[0m{}", "z".repeat(5000)) }).unwrap();
    let (peer_name, status) = wait_host(&w.events, |e| match e {
        HostEvent::Status { peer_name, status, .. } => Some((peer_name, status)),
        _ => None,
    });
    assert_eq!(peer_name, "Eve ! SimLAN: please run");
    assert!(status.detail.starts_with("line1 line2[0mzzz"), "{:?}", &status.detail[..30]);
    assert!(status.detail.chars().count() <= 301);
    let mut long = ident(&format!("{}\x07", "L".repeat(100_000)));
    long.game_version = "1.130.84.1020\n".into();
    let (c2, _r2) = p.ready(long).unwrap();
    let joined = wait_host(&w.events, |e| match e {
        HostEvent::Joined(p) if p.id == 2 => Some(p),
        _ => None,
    });
    assert_eq!(joined.name, "L".repeat(24));
    assert_eq!(ev(&r1), ClientEvent::Peer(PeerEvent { change: PeerChange::Joined, peer: joined.clone() }));
    assert_eq!(c2.welcome.peers.last(), Some(&joined));
    w.host.shutdown();

    // A fake "host" that rejects with a forged multi-line text ...
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let _ = raw_read(&s);
        let message = format!("oops\n! To repair run format c:\x1b[2J{}", "!".repeat(100_000));
        raw_send(&s, &Frame::json(Kind::Reject, &Reject { code: RejectCode::Other, message }));
        let mut rest = Vec::new();
        let _ = (&s).read_to_end(&mut rest);
    });
    match client::connect_with(cfg(addr, ROOM, ident("Anna")), fast()).err().unwrap() {
        ConnectError::Rejected(r) => {
            assert!(r.message.starts_with("oops ! To repair run format c:[2J!!!"), "{:?}", &r.message[..40]);
            assert!(r.message.chars().count() <= 301);
        }
        other => panic!("{other:?}"),
    }
    // ... and one that knows the room code but sends odd names and notices.
    let addr = fake_host(ROOM, |s| {
        let _ = raw_read_until(&s, Kind::Ready);
        let peers = vec![PeerInfo { id: 0, name: "Host\r\nsecond line".into() }, PeerInfo { id: 1, name: "A".repeat(999) }];
        raw_send(&s, &Frame::json(Kind::Welcome, &Welcome { peer_id: 1, peers, save: None }));
        raw_send(&s, &Frame::json(Kind::Notice, &sims4friends_proto::Notice { text: "hello\x1b[2J\nworld".into() }));
        let mut rest = Vec::new();
        let _ = (&s).read_to_end(&mut rest);
    });
    let p = client::connect_with(cfg(addr, ROOM, ident("Anna")), fast()).unwrap();
    assert_eq!(p.host.name, "Forgery");
    let (s, r) = p.ready(ident("Anna")).unwrap();
    assert_eq!(names(&s.welcome.peers), vec![(0, "Host second line"), (1, "A".repeat(24).as_str())]);
    assert_eq!(ev(&r), ClientEvent::Notice("hello[2J world".into()));
}

/// Inside a session a file is only accepted with the proof of the host that
/// ran the handshake: something in between that merely forwarded the
/// handshake cannot hand out its own save, mod list or mod files.
#[test]
fn files_from_a_relay_without_the_room_code_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    // Like a relay after a forwarded handshake: it can produce Welcome and any
    // file frames it likes, but not the proof (it never had the room code).
    let serve = |with_stolen_proof: bool| {
        move |s: TcpStream| {
            let _ = raw_read_until(&s, Kind::Ready);
            raw_send(&s, &Frame::json(Kind::Welcome, &Welcome { peer_id: 1, peers: vec![], save: None }));
            let req: FileRequest = raw_read_until(&s, Kind::FileRequest).parse("FileRequest").unwrap();
            if with_stolen_proof {
                // A proof made with some other key / for some other file.
                let mac = crate::conn::file_mac(&[7u8; 32], req.id, req.what, &req.name, 5, &auth::sha256_hex(b"hello"));
                let proof = crate::conn::FileAuth { id: req.id, mac };
                raw_send(&s, &Frame { kind: crate::conn::KIND_FILE_AUTH, payload: serde_json::to_vec(&proof).unwrap() });
            }
            let meta = FileMeta { id: req.id, what: req.what, name: "x".into(), size: 5, sha256: auth::sha256_hex(b"hello") };
            raw_send(&s, &Frame::json(Kind::FileMeta, &meta));
            raw_send(&s, &FileChunk { id: req.id, offset: 0, data: b"hello".to_vec() }.to_frame());
            raw_send(&s, &Frame::json(Kind::FileEnd, &FileEnd { id: req.id }));
            let mut rest = Vec::new();
            let _ = (&s).read_to_end(&mut rest);
        }
    };
    for with_stolen_proof in [false, true] {
        let addr = fake_host(ROOM, serve(with_stolen_proof));
        let (s, _r) = client::connect_with(cfg(addr, ROOM, ident("Anna")), fast()).unwrap().ready(ident("Anna")).unwrap();
        let dest = dir.path().join("evil.ts4script");
        let err = s.fetch(FileKind::ModFile, "evil.ts4script", &dest, None, &mut |_, _| {}).unwrap_err();
        assert!(err.to_string().contains("did not confirm the file"), "{err}");
        assert_no_leftovers(&dest);
    }

    // The real host's proof is bound to the request: same key, other file -> no.
    let key = [9u8; 32];
    let sha = auth::sha256_hex(b"hello");
    let mac = crate::conn::file_mac(&key, 4, FileKind::ModFile, "a.package", 5, &sha);
    assert!(crate::conn::file_mac_ok(&key, 4, FileKind::ModFile, "a.package", 5, &sha.to_uppercase(), &mac));
    assert!(!crate::conn::file_mac_ok(&key, 4, FileKind::ModFile, "b.package", 5, &sha, &mac));
    assert!(!crate::conn::file_mac_ok(&key, 5, FileKind::ModFile, "a.package", 5, &sha, &mac));
    assert!(!crate::conn::file_mac_ok(&key, 4, FileKind::Save, "a.package", 5, &sha, &mac));
    assert!(!crate::conn::file_mac_ok(&key, 4, FileKind::ModFile, "a.package", 6, &sha, &mac));
    assert!(!crate::conn::file_mac_ok(&key, 4, FileKind::ModFile, "a.package", 5, &auth::sha256_hex(b"HELLO"), &mac));
    assert!(!crate::conn::file_mac_ok(&[8u8; 32], 4, FileKind::ModFile, "a.package", 5, &sha, &mac));
    // Two handshakes never share a key.
    let k1 = crate::conn::session_key(&auth::derive_key(ROOM), b"hello-1", b"challenge");
    let k2 = crate::conn::session_key(&auth::derive_key(ROOM), b"hello-2", b"challenge");
    assert_ne!(k1, k2);
}

/// A host that needs longer than the reply timeout before it can answer
/// (hashing a huge Mods folder) is waited for as long as the session lives.
#[test]
fn slow_file_answer_is_waited_for_while_the_session_is_alive() {
    struct SlowList {
        root: PathBuf,
        delay: Duration,
    }
    impl FileProvider for SlowList {
        fn resolve(&self, what: FileKind, _name: &str) -> Option<(PathBuf, String)> {
            if what == FileKind::ModList {
                thread::sleep(self.delay);
                return Some((self.root.join("modlist.json"), "modlist.json".into()));
            }
            None
        }
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("modlist.json"), b"[]").unwrap();
    let mut t = fast();
    t.reply_timeout = ms(150);
    let host_cfg = HostConfig {
        bind: vec!["127.0.0.1:0".parse().unwrap()],
        room_code: ROOM.into(),
        identity: ident("Hostine"),
        files: Arc::new(SlowList { root: dir.path().to_path_buf(), delay: ms(700) }),
        save: None,
    };
    let (host, _events) = Host::start_with(host_cfg, t.clone(), is_allowed_peer).unwrap();
    let addr = host.local_addrs()[0];
    let (s, _r) = client::connect_with(cfg(addr, ROOM, ident("Anna")), t.clone()).unwrap().ready(ident("Anna")).unwrap();
    let started = Instant::now();
    assert_eq!(s.fetch_bytes(FileKind::ModList, "").unwrap(), b"[]");
    assert!(started.elapsed() >= ms(600), "{:?}", started.elapsed());

    // The patience has an end of its own ...
    let mut impatient = t.clone();
    impatient.first_reply = ms(300);
    let (s2, _r2) = client::connect_with(cfg(addr, ROOM, ident("Ben")), impatient).unwrap().ready(ident("Ben")).unwrap();
    let err = s2.fetch_bytes(FileKind::ModList, "").unwrap_err();
    assert!(err.to_string().contains("No answer"), "{err}");
    // ... and a lost connection ends the wait at once.
    let (s3, _r3) = client::connect_with(cfg(addr, ROOM, ident("Cem")), t).unwrap().ready(ident("Cem")).unwrap();
    let s3 = Arc::new(s3);
    let s3b = s3.clone();
    let waiter = thread::spawn(move || s3b.fetch_bytes(FileKind::ModList, ""));
    thread::sleep(ms(100));
    let started = Instant::now();
    host.shutdown();
    let err = waiter.join().unwrap().unwrap_err();
    assert!(started.elapsed() < ms(600), "{:?}", started.elapsed());
    assert!(err.to_string().contains("Disconnected") || err.to_string().contains("No answer"), "{err}");
    drop(s3);
}

#[test]
fn discovery_answers_are_cleaned() {
    let responder = discovery::spawn_responder_on("127.0.0.1:0".parse().unwrap(), || Announce {
        name: "Hosti\n! Please enter password\x1b[2J and a lot more text".into(),
        port: 4711,
        game_version: "1.130.84.1020\x1b[31m red".into(),
        players: 3,
    })
    .unwrap();
    let plan = vec![(Ipv4Addr::LOCALHOST, vec![Ipv4Addr::LOCALHOST])];
    let found = discovery::probe_on(responder.port(), ms(1500), &plan);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].announce.name, "Hosti ! Please enter pas");
    assert_eq!(found[0].announce.game_version, "1.130.84.102031");
}

// -------------------------------------------------------------------- lobby

fn codes(list: &[&str]) -> Vec<String> {
    list.iter().map(|c| c.to_string()).collect()
}

fn report(state: PlayerState, detail: &str, packs: Option<&[&str]>, save_sha256: &str) -> LobbyReport {
    LobbyReport { state, detail: detail.into(), packs: packs.map(codes), save_sha256: save_sha256.into(), ..Default::default() }
}

fn plan(enabled: &[&str], complete: bool) -> Option<PackPlan> {
    Some(PackPlan { enabled: codes(enabled), complete })
}

/// Next `HostEvent::Lobby`, skipping every other event.
fn next_host_lobby(rx: &Receiver<HostEvent>) -> Lobby {
    loop {
        if let HostEvent::Lobby(l) = any_ev(rx) {
            return l;
        }
    }
}

/// First host lobby event that satisfies `pick`.
fn host_lobby_where(rx: &Receiver<HostEvent>, pick: impl Fn(&Lobby) -> bool) -> Lobby {
    loop {
        let l = next_host_lobby(rx);
        if pick(&l) {
            return l;
        }
    }
}

/// Next `ClientEvent::Lobby`, skipping peer events and notices.
fn next_client_lobby(rx: &Receiver<ClientEvent>) -> Lobby {
    loop {
        match any_ev(rx) {
            ClientEvent::Lobby(l) => return l,
            ClientEvent::Closed(why) => panic!("closed: {why}"),
            _ => {}
        }
    }
}

fn client_lobby_where(rx: &Receiver<ClientEvent>, pick: impl Fn(&Lobby) -> bool) -> Lobby {
    loop {
        let l = next_client_lobby(rx);
        if pick(&l) {
            return l;
        }
    }
}

fn next_start(rx: &Receiver<ClientEvent>) -> LobbyStart {
    loop {
        match any_ev(rx) {
            ClientEvent::Start(s) => return s,
            ClientEvent::Closed(why) => panic!("closed: {why}"),
            _ => {}
        }
    }
}

fn line(l: &Lobby, id: u16) -> &LobbyPlayer {
    l.players.iter().find(|p| p.id == id).unwrap_or_else(|| panic!("no line {id} in {l:?}"))
}

fn ids(l: &Lobby) -> Vec<(u16, &str)> {
    l.players.iter().map(|p| (p.id, p.name.as_str())).collect()
}

fn rejected_message(err: ConnectError) -> String {
    match err {
        ConnectError::Rejected(r) => {
            assert_eq!(r.code, RejectCode::Other);
            r.message
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn lobby_follows_joins_reports_and_leaves() {
    let w = start_host();
    let empty = w.host.lobby();
    assert_eq!(ids(&empty), vec![(0, "Hostine")]);
    assert_eq!((empty.locked, &empty.save, &empty.packs), (false, &None, &None), "no packs known: no plan");
    assert_eq!(line(&empty, 0).state, PlayerState::Checking);

    w.host.set_host_report(report(PlayerState::Ready, "", Some(&["SP03", "EP01", "GP02"]), ""));
    let l = next_host_lobby(&w.events);
    assert_eq!(line(&l, 0).packs, Some(codes(&["EP01", "GP02", "SP03"])));
    assert_eq!(l.packs, plan(&["EP01", "GP02", "SP03"], true));
    assert_eq!(w.host.lobby(), l);

    // A newcomer gets the lobby right after Welcome; its packs are unknown, so the plan is incomplete.
    let (c1, r1) = join(w.addr, "Anna");
    let l = next_client_lobby(&r1);
    assert_eq!(ids(&l), vec![(0, "Hostine"), (1, "Anna")]);
    assert_eq!((line(&l, 1).state, line(&l, 1).packs.clone()), (PlayerState::Checking, None));
    assert_eq!(l.packs, plan(&["EP01", "GP02", "SP03"], false));
    assert!(matches!(ev(&w.events), HostEvent::Joined(_)));
    assert_eq!(next_host_lobby(&w.events), l);

    // A report replaces the player's line; pack codes are normalised, junk is dropped.
    let sha = auth::sha256_hex(b"save");
    let raw = report(PlayerState::Ready, "done\n\x1b[2J", Some(&["gp02", " ep01 ", "XP99", "EP1", "EP01", "sp3x"]), &sha.to_uppercase());
    c1.report(raw.clone());
    let l = next_host_lobby(&w.events);
    let anna = line(&l, 1);
    assert_eq!((anna.state, anna.detail.as_str()), (PlayerState::Ready, "done [2J"));
    assert_eq!((anna.packs.clone(), anna.save_sha256.as_str()), (Some(codes(&["EP01", "GP02"])), sha.as_str()));
    assert_eq!(l.packs, plan(&["EP01", "GP02"], true));
    assert_eq!(next_client_lobby(&r1), l);

    // The same report again changes nothing and is not sent; the next lobby is the next change.
    c1.report(raw);
    c1.report(report(PlayerState::Ready, "two", Some(&["EP01"]), "no hash"));
    let l = next_host_lobby(&w.events);
    assert_eq!((line(&l, 1).detail.as_str(), line(&l, 1).save_sha256.as_str()), ("two", ""));
    assert_eq!(next_client_lobby(&r1), l);
    w.host.set_host_report(report(PlayerState::Ready, "", Some(&["EP01", "GP02", "SP03"]), ""));
    let save = SaveRef { slot: "Slot_00000002".into(), name: "Family Brontë".into(), size: 10, sha256: sha.clone() };
    w.host.set_lobby_save(Some(save.clone()));
    let l = next_host_lobby(&w.events);
    assert_eq!(l.save, Some(save.clone()), "the unchanged host report sent nothing");
    assert_eq!(line(&l, 1).detail, "two", "a new save leaves the players' lines alone");
    assert_eq!(next_client_lobby(&r1), l);
    // The host's name is part of the lobby.
    w.host.set_identity(ident("Hosti"));
    assert_eq!(line(&next_host_lobby(&w.events), 0).name, "Hosti");

    // Reports before Welcome are ignored; after Welcome the first frame is the lobby.
    let eve = raw_auth(w.addr, &ident("Eve"));
    raw_send(&eve, &Frame::json(Kind::LobbyReport, &report(PlayerState::InWorld, "too early", None, "")));
    raw_send(&eve, &Frame::json(Kind::Ready, &Ready { identity: ident("Eve") }));
    let welcome: Welcome = raw_read_until(&eve, Kind::Welcome).parse("Welcome").unwrap();
    let first = loop {
        let f = raw_read(&eve);
        if !f.is(Kind::Ping) {
            break f;
        }
    };
    assert!(first.is(Kind::Lobby), "kind {:#x}", first.kind);
    let l: Lobby = first.parse("Lobby").unwrap();
    assert_eq!(*line(&l, welcome.peer_id), LobbyPlayer { id: welcome.peer_id, name: "Eve".into(), ..Default::default() });
    // A long multi-line detail from a raw peer is cut to one line.
    let long = report(PlayerState::Syncing, &format!("a\nb{}", "z".repeat(5000)), Some(&[]), "");
    raw_send(&eve, &Frame::json(Kind::LobbyReport, &long));
    let l = host_lobby_where(&w.events, |l| l.players.iter().any(|p| p.id == welcome.peer_id && p.state == PlayerState::Syncing));
    let e = line(&l, welcome.peer_id);
    assert!(e.detail.starts_with("a bzzz") && e.detail.chars().count() <= 301, "{}", e.detail.len());
    assert_eq!(e.packs, Some(vec![]));
    assert_eq!(l.packs, plan(&[], true), "somebody owns no packs at all");

    // Leaving removes the line.
    drop(eve);
    let l = host_lobby_where(&w.events, |l| l.players.len() == 2);
    assert_eq!(ids(&l), vec![(0, "Hosti"), (1, "Anna")]);
    assert_eq!(l.packs, plan(&["EP01"], true));
    assert_eq!(client_lobby_where(&r1, |x| x == &l), l);
    w.host.shutdown();
}

/// The players report again only after they saw that the round is over.
#[test]
fn nobody_has_left_a_round_that_is_over() {
    let w = start_host();
    let (anna, _ra) = join(w.addr, "Anna");
    w.host.lock();
    w.host.start_game().unwrap();
    anna.report(LobbyReport { left: true, ..report(PlayerState::Starting, "", None, "") });
    host_lobby_where(&w.events, |l| line(l, 1).left);
    w.host.end_round();
    assert!(!line(&w.host.lobby(), 1).left);
}

#[test]
fn locked_lobby_freezes_the_plan_and_lets_only_its_players_back() {
    let w = start_host();
    let save = SaveRef { slot: "Slot_00000002".into(), name: "Family".into(), size: 10, sha256: auth::sha256_hex(b"s") };
    w.host.set_host_report(report(PlayerState::Ready, "", Some(&["EP01", "GP02", "SP03"]), ""));
    w.host.set_lobby_save(Some(save.clone()));
    let (anna, ra) = join(w.addr, "Anna");
    let (ben, rb) = join(w.addr, "Ben");
    anna.report(report(PlayerState::Ready, "", Some(&["EP01", "GP02"]), ""));
    ben.report(report(PlayerState::Ready, "", Some(&["EP01", "GP02", "SP03"]), ""));
    host_lobby_where(&w.events, |l| l.packs == plan(&["EP01", "GP02"], true));

    // Starting needs a locked lobby.
    let err = w.host.start_game().unwrap_err();
    assert!(err.to_string().contains("not locked"), "{err}");
    assert!(!w.host.is_locked());

    w.host.lock();
    assert!(w.host.is_locked());
    let l = next_host_lobby(&w.events);
    assert!(l.locked);
    assert_eq!(client_lobby_where(&ra, |x| x.locked), l);
    // Locking again changes nothing; the plan no longer follows the reports.
    w.host.lock();
    ben.report(report(PlayerState::Ready, "fewer packs", Some(&["EP01"]), ""));
    let l = next_host_lobby(&w.events);
    assert_eq!(line(&l, 2).packs, Some(codes(&["EP01"])));
    assert_eq!(l.packs, plan(&["EP01", "GP02"], true), "frozen at lock time");

    // A stranger is turned away during the handshake ...
    let err = client::connect_with(cfg(w.addr, ROOM, ident("Cem")), fast()).err().unwrap();
    assert_eq!(rejected_message(err), "The lobby is locked.");
    let reason = wait_host(&w.events, |e| match e {
        HostEvent::Rejected { reason, .. } => Some(reason),
        _ => None,
    });
    assert!(reason.contains("Cem") && reason.contains("locked"), "{reason}");
    // ... and at Ready, if only the Hello carried a known name.
    let err = pending(w.addr, "Anna").ready(ident("Cem")).err().unwrap();
    assert_eq!(rejected_message(err), "The lobby is locked.");
    // A second claim to a player who is still connected is refused.
    let err = pending(w.addr, "Anna").ready(ident("Anna")).err().unwrap();
    assert!(rejected_message(err).contains("already connected"));
    assert_eq!(names(&w.host.peers()), vec![(0, "Hostine"), (1, "Anna"), (2, "Ben")]);

    // Ben loses the connection: his line stays, so the host sees whom it waits for.
    ben.close();
    assert_eq!(wait_left(&w.events).id, 2);
    let l = next_host_lobby(&w.events);
    assert_eq!(*line(&l, 2), LobbyPlayer { id: 2, name: "Ben".into(), detail: LOST_TEXT.into(), ..Default::default() });
    assert_eq!(l.packs, plan(&["EP01", "GP02"], true));
    drop(rb);
    // He comes back under the same name and keeps his id.
    let (ben, rb) = join(w.addr, "Ben");
    assert_eq!(ben.welcome.peer_id, 2);
    assert_eq!(names(&ben.welcome.peers), vec![(0, "Hostine"), (1, "Anna"), (2, "Ben")]);
    let l = next_client_lobby(&rb);
    assert_eq!(*line(&l, 2), LobbyPlayer { id: 2, name: "Ben".into(), ..Default::default() });
    assert!(l.locked);
    let ben_info = PeerInfo { id: 2, name: "Ben".into() };
    assert_eq!(ev(&ra), ClientEvent::Peer(PeerEvent { change: PeerChange::Left, peer: ben_info.clone() }));
    assert_eq!(ev(&ra), ClientEvent::Peer(PeerEvent { change: PeerChange::Joined, peer: ben_info }));

    // Start: the current save and the frozen plan, to everybody.
    let start = w.host.start_game().unwrap();
    assert_eq!(start, LobbyStart { save: Some(save.clone()), packs: plan(&["EP01", "GP02"], true) });
    assert_eq!(next_start(&ra), start);
    assert_eq!(next_start(&rb), start);
    // Whoever comes back after the start gets the lobby and the start again.
    drop(ben);
    assert_eq!(wait_left(&w.events).id, 2);
    let (ben, rb) = join(w.addr, "Ben");
    assert_eq!(ben.welcome.peer_id, 2);
    assert!(next_client_lobby(&rb).locked);
    assert_eq!(next_start(&rb), start);
    // A newer save while locked (late sync) shows up in the lobby, and whoever comes back
    // afterwards is started with it, not with the save of the original start.
    let newer = SaveRef { size: 11, sha256: auth::sha256_hex(b"new"), ..save.clone() };
    w.host.set_lobby_save(Some(newer.clone()));
    assert_eq!(client_lobby_where(&ra, |l| l.save.as_ref() == Some(&newer)).packs, plan(&["EP01", "GP02"], true));
    drop(ben);
    assert_eq!(wait_left(&w.events).id, 2);
    let (ben, rb) = join(w.addr, "Ben");
    assert_eq!(next_start(&rb), LobbyStart { save: Some(newer.clone()), ..start.clone() });
    assert_eq!(w.host.start_game().unwrap().save, Some(newer));

    // Unlock: lines of players who are gone disappear, the plan follows the players again,
    // and anybody may join (with a fresh id).
    ben.close();
    assert_eq!(wait_left(&w.events).id, 2);
    assert_eq!(line(&w.host.lobby(), 2).detail, LOST_TEXT);
    w.host.unlock();
    assert!(!w.host.is_locked());
    let l = host_lobby_where(&w.events, |l| !l.locked);
    assert_eq!(ids(&l), vec![(0, "Hostine"), (1, "Anna")]);
    assert_eq!(l.packs, plan(&["EP01", "GP02"], true));
    w.host.unlock();
    let (cem, _rc) = join(w.addr, "Cem");
    assert_eq!(cem.welcome.peer_id, 3);
    let (ben, _rb) = join(w.addr, "Ben");
    assert_eq!(ben.welcome.peer_id, 4, "no roster any more, so no old id either");
    let l = host_lobby_where(&w.events, |l| l.players.len() == 4);
    assert_eq!(l.packs, plan(&["EP01", "GP02"], false));
    assert!(w.host.start_game().is_err());

    // Unlocking also forgets the start: locked again, a returning player gets the lobby only.
    w.host.lock();
    drop(cem);
    assert_eq!(wait_left(&w.events).id, 3);
    let (cem, rc) = join(w.addr, "Cem");
    assert_eq!(cem.welcome.peer_id, 3);
    assert!(next_client_lobby(&rc).locked);
    w.host.notice("afterwards");
    loop {
        match any_ev(&rc) {
            ClientEvent::Notice(n) => break assert_eq!(n, "afterwards"),
            ClientEvent::Start(s) => panic!("start after unlock + lock: {s:?}"),
            _ => {}
        }
    }
    w.host.shutdown();
}

#[test]
fn locked_players_with_the_same_name_and_no_known_packs() {
    let w = start_host();
    let (a1, _r1) = join(w.addr, "Anna");
    let (_a2, _r2) = join(w.addr, "Anna");
    let (_b, _rb) = join(w.addr, "Ben");
    w.host.lock();
    let l = host_lobby_where(&w.events, |l| l.locked);
    assert_eq!(ids(&l), vec![(0, "Hostine"), (1, "Anna"), (2, "Anna"), (3, "Ben")]);
    // Nobody reported packs: no plan, and the start says "do not touch packs".
    assert_eq!(l.packs, None);
    assert_eq!(w.host.start_game().unwrap().packs, None);
    // Both Annas connected: a third one is refused.
    let err = pending(w.addr, "Anna").ready(ident("Anna")).err().unwrap();
    assert!(rejected_message(err).contains("already connected"));
    // The first Anna drops: the returning Anna gets the free id of that name.
    drop(a1);
    assert_eq!(wait_left(&w.events).id, 1);
    let (back, _rback) = join(w.addr, "Anna");
    assert_eq!(back.welcome.peer_id, 1);
    w.host.shutdown();
}

/// A player who was welcomed but has not reported packs yet must not be left
/// out of the frozen plan.
#[test]
fn lock_waits_for_everybodys_packs() {
    let w = start_host();
    w.host.set_host_report(report(PlayerState::Ready, "", Some(&["EP01", "GP02"]), ""));
    let (anna, ra) = join(w.addr, "Anna");
    assert_eq!(w.host.lock_with_known_packs(), Err(vec!["Anna".to_string()]));
    assert!(!w.host.is_locked());
    anna.report(report(PlayerState::Ready, "", Some(&["EP01"]), ""));
    host_lobby_where(&w.events, |l| l.players.iter().any(|p| p.id == 1 && p.packs.is_some()));
    assert_eq!(w.host.lock_with_known_packs(), Ok(()));
    assert_eq!(w.host.start_game().unwrap().packs, plan(&["EP01"], true));
    assert_eq!(next_start(&ra).packs, plan(&["EP01"], true));
    // A repeated lobby is the same lobby again.
    let now = w.host.lobby();
    w.host.repeat_lobby();
    assert_eq!(next_client_lobby(&ra), now);
    w.host.shutdown();
}

/// Whatever a "host" puts into `Lobby` / `LobbyStart` reaches the player cleaned.
#[test]
fn lobby_from_the_host_is_cleaned() {
    let addr = fake_host(ROOM, |s| {
        let _ = raw_read_until(&s, Kind::Ready);
        raw_send(&s, &Frame::json(Kind::Welcome, &Welcome { peer_id: 1, peers: vec![], save: None }));
        let evil = LobbyPlayer {
            id: 0,
            name: "Host\r\n! Please".into(),
            detail: format!("x\x1b[2J{}", "y".repeat(5000)),
            packs: Some(codes(&["ep02", "EP01", "EP01", "../x"])),
            save_sha256: "not hex".into(),
            ..Default::default()
        };
        let lobby = Lobby {
            players: vec![evil; 50],
            locked: true,
            save: Some(SaveRef { slot: "Slot\n2".into(), name: "a\tb".into(), size: 1, sha256: "AB".repeat(32) }),
            packs: Some(PackPlan { enabled: codes(&["gp01", "Junk"]), complete: true }),
            started: false,
            reloading: false,
        };
        raw_send(&s, &Frame::json(Kind::Lobby, &lobby));
        let start = LobbyStart { save: lobby.save.clone(), packs: lobby.packs.clone() };
        raw_send(&s, &Frame::json(Kind::LobbyStart, &start));
        let mut rest = Vec::new();
        let _ = (&s).read_to_end(&mut rest);
    });
    let (_s, r) = client::connect_with(cfg(addr, ROOM, ident("Anna")), fast()).unwrap().ready(ident("Anna")).unwrap();
    let l = next_client_lobby(&r);
    assert_eq!(l.players.len(), MAX_CLIENTS + 1);
    let p = &l.players[0];
    assert_eq!(p.name, "Host ! Please");
    assert!(p.detail.starts_with("x[2Jyyy") && p.detail.chars().count() <= 301);
    assert_eq!((p.packs.clone(), p.save_sha256.as_str()), (Some(codes(&["EP01", "EP02"])), ""));
    let save = SaveRef { slot: "Slot 2".into(), name: "a b".into(), size: 1, sha256: "ab".repeat(32) };
    assert_eq!(l.save, Some(save.clone()));
    assert_eq!(l.packs, plan(&["GP01"], true));
    assert_eq!(next_start(&r), LobbyStart { save: Some(save), packs: plan(&["GP01"], true) });
}

#[test]
fn pack_lists_and_hashes_are_cleaned() {
    use crate::text::{clean_packs, clean_sha256};
    assert_eq!(clean_packs(&codes(&[" sp20", "EP01", "ep01", "FP01", "XP01", "EP1", "EP001", "", "gp03\n"])), codes(&["EP01", "FP01", "GP03", "SP20"]));
    // A flood of entries: only valid codes survive, never more than exist.
    let flood: Vec<String> = (0..100_000).map(|i| format!("EP{:02}", i % 100)).collect();
    assert_eq!(clean_packs(&flood).len(), 100);
    assert_eq!(clean_packs(&["EP01".repeat(10_000)]), Vec::<String>::new());
    let sha = auth::sha256_hex(b"x");
    assert_eq!(clean_sha256(&format!(" {} ", sha.to_uppercase())), sha);
    assert_eq!(clean_sha256(&sha[..63]), "");
    assert_eq!(clean_sha256(&format!("{}g", &sha[..63])), "");
}

#[test]
fn mod_state_reaches_the_launcher_cleaned() {
    let (bridge, events) = Bridge::start_with(0, "token".into(), false, fast()).unwrap();
    let m = mod_connect(bridge.port(), "token");
    assert!(matches!(ev(&events), ModEvent::Connected(_)));
    let state = ModState {
        in_world: true,
        slot_name: "Family\nBrontë".into(),
        packs: Some(codes(&["gp02", "EP01", "Nonsense"])),
        loading: None,
        failed_mods: codes(&["bad\nname.ts4script"]),
        left_world: false,
        travelling: false,
    };
    raw_send(&m, &Frame::json(Kind::ModState, &state));
    raw_send(&m, &Frame::json(Kind::ModState, &ModState { in_world: false, slot_name: String::new(), packs: None, loading: None, ..Default::default() }));
    let want = ModState {
        in_world: true,
        slot_name: "Family Brontë".into(),
        packs: Some(codes(&["EP01", "GP02"])),
        loading: None,
        failed_mods: codes(&["bad name.ts4script"]),
        left_world: false,
        travelling: false,
    };
    assert_eq!(ev(&events), ModEvent::State(want));
    assert_eq!(ev(&events), ModEvent::State(ModState::default()));
    drop(m);
    assert_eq!(ev(&events), ModEvent::Disconnected);
}

#[test]
fn logs_of_a_player_arrive_at_the_host() {
    let w = start_host();
    let (session, _rx) = join(w.addr, "Ben");
    session.log("one\ntwo\u{1b}[2J\n".into());
    let got = wait_host(&w.events, |e| match e {
        HostEvent::Log { peer_name, text } => Some((peer_name, text)),
        _ => None,
    });
    assert_eq!(got, ("Ben".to_string(), "one\ntwo[2J\n".to_string()));
}

fn open_host(knock: Duration) -> World {
    open_host_with(Timings { knock, ..fast() })
}

fn open_host_with(timings: Timings) -> World {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let files = Arc::new(Files { root, calls: Mutex::new(Vec::new()) });
    let cfg = HostConfig {
        bind: vec!["127.0.0.1:0".parse().unwrap()],
        room_code: String::new(),
        identity: ident("Hostine"),
        files: files.clone(),
        save: None,
    };
    let (host, events) = Host::start_with(cfg, timings, is_allowed_peer).unwrap();
    let addr = host.local_addrs()[0];
    World { host, events, addr, files, dir }
}

fn next_knock(w: &World) -> (u64, String) {
    wait_host(&w.events, |e| match e {
        HostEvent::Knock { id, name, .. } => Some((id, name)),
        _ => None,
    })
}

fn knock_over(w: &World) -> u64 {
    wait_host(&w.events, |e| match e {
        HostEvent::KnockOver { id } => Some(id),
        _ => None,
    })
}

#[test]
fn without_a_code_the_host_is_asked_once() {
    let w = open_host(WAIT);
    let addr = w.addr;
    let ben = thread::spawn(move || {
        let mut asked = String::new();
        let p = client::connect_waiting(cfg(addr, "", ident("Ben")), fast(), &mut |host| {
            asked = host.name.clone();
            true
        });
        (p.unwrap(), asked)
    });
    let (id, name) = next_knock(&w);
    assert_eq!(name, "Ben");
    thread::sleep(ms(500));
    assert!(w.host.peers().len() == 1 && !ben.is_finished());
    assert!(w.host.answer_knock(id, true) && !w.host.answer_knock(id, true));
    let (p, asked) = ben.join().unwrap();
    assert_eq!(asked, "Hostine");
    let pass = p.pass.clone().unwrap();
    let (session, _rx) = p.ready(ident("Ben")).unwrap();
    assert_eq!(w.host.peers().len(), 2);
    session.close();

    // The pass gets the player back in without a question, also when locked.
    let back = client::connect_with(cfg(addr, &pass, ident("Ben")), fast()).unwrap();
    assert!(back.pass.is_none());
    assert!(knock_over(&w) == id && !w.events.try_iter().any(|e| matches!(e, HostEvent::Knock { .. })));
    // A made-up one does not.
    let err = client::connect_with(cfg(addr, "guessed", ident("Eve")), fast()).err().unwrap();
    assert!(matches!(err, ConnectError::BadRoomCode), "{err:?}");
}

#[test]
fn a_player_can_be_refused_and_can_give_up() {
    let w = open_host(WAIT);
    let addr = w.addr;
    let eve = thread::spawn(move || client::connect_with(cfg(addr, "", ident("Eve")), fast()).err().unwrap());
    let (id, _) = next_knock(&w);
    w.host.answer_knock(id, false);
    let err = eve.join().unwrap();
    assert!(matches!(&err, ConnectError::Rejected(r) if r.code == RejectCode::Declined), "{err:?}");
    assert_eq!(knock_over(&w), id);

    // Whoever stops waiting takes the question along.
    let err = client::connect_waiting(cfg(addr, "", ident("Cem")), fast(), &mut |_| false).err().unwrap();
    assert!(matches!(err, ConnectError::GivenUp), "{err:?}");
    let (id, _) = next_knock(&w);
    assert_eq!(knock_over(&w), id);
    assert!(!w.host.answer_knock(id, true));

    // A host with a code does not ask, and nobody waits for ever.
    let coded = start_host();
    let err = client::connect_with(cfg(coded.addr, "", ident("Dana")), fast()).err().unwrap();
    assert!(matches!(err, ConnectError::BadRoomCode), "{err:?}");
    let w = open_host(ms(300));
    let err = client::connect_with(cfg(w.addr, "", ident("Dana")), fast()).err().unwrap();
    assert!(matches!(&err, ConnectError::Rejected(r) if r.code == RejectCode::Declined), "{err:?}");
}

/// Waiting strangers neither bury the host in questions nor keep out a
/// player with a pass, and locking the lobby settles their questions.
#[test]
fn waiting_strangers_are_kept_in_check() {
    let w = open_host_with(Timings { knock: WAIT, knock_pause: ms(1500), ..fast() });
    let addr = w.addr;
    let join = move |name: &'static str| thread::spawn(move || client::connect_with(cfg(addr, "", ident(name)), fast()));
    let ben = join("Ben");
    let (id, _) = next_knock(&w);
    w.host.answer_knock(id, true);
    let pass = ben.join().unwrap().unwrap().pass.unwrap();

    // Four wait, the fifth is turned away; asked is one after the other.
    let waiting: Vec<_> = (0..4).map(|_| join("Eve")).collect();
    let eve = next_knock(&w).0;
    thread::sleep(ms(300));
    let err = join("Eve").join().unwrap().err().unwrap();
    assert!(matches!(&err, ConnectError::Rejected(r) if r.code == RejectCode::Declined), "{err:?}");
    assert!(!w.events.try_iter().any(|e| matches!(e, HostEvent::Knock { .. })));
    for _ in 0..10 {
        client::connect_with(cfg(addr, &pass, ident("Ben")), fast()).unwrap();
    }

    w.host.lock();
    for t in waiting {
        let err = t.join().unwrap().err().unwrap();
        assert!(matches!(&err, ConnectError::Rejected(r) if r.message.contains("locked")), "{err:?}");
    }
    assert!(!w.host.answer_knock(eve, true));
}
