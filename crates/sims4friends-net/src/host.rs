//! The host side: accepts clients, authenticates them, serves files and
//! routes game traffic between everyone.

use crate::addr;
use crate::conn::{
    cut, file_mac, lock, read_frame_bounded, run_writer, session_key, FileAuth, Outbox, Sock, Timings, KIND_FILE_AUTH,
};
use crate::text::{clean_identity, clean_report, clean_text, is_unprintable, translate_reject, MAX_TEXT_CHARS};
use crate::FileProvider;
use anyhow::{bail, Context};
use sims4friends_lang::{received, t, wire};
use sims4friends_proto::version::{self, Mismatch};
use sims4friends_proto::{
    auth, read_frame, AuthOk, AuthResponse, Challenge, FileChunk, FileEnd, FileError, FileMeta, FileRequest, Frame,
    GameMsg, Hello, Identity, Kind, Lobby, LobbyPlayer, LobbyReport, LobbyStart, LogText, Notice, PackPlan, PeerChange,
    PeerEvent, PeerInfo, PlayerState, Ready, Reject, RejectCode, SaveRef, Status, Welcome, BOOTSTRAP_VERSION,
    BROADCAST_PEER, FILE_CHUNK, HOST_PEER, MAX_CLIENTS,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Connections that may be in the handshake at the same time.
const MAX_HANDSHAKES: usize = 32;
/// ... and how many of those may come from one address. Not below
/// `MAX_CLIENTS`: behind a tunnel hub with NAT all players can share one
/// source address, and a refused first join is fatal for a client. Together
/// with the handshake deadline one address can never occupy every slot.
const MAX_HANDSHAKES_PER_IP: usize = MAX_CLIENTS;
/// Largest `Hello` accepted from a not yet authenticated peer.
const MAX_HELLO_FRAME: usize = 16 * 1024;
/// Largest `AuthResponse` (a JSON object with one 64 character MAC).
const MAX_AUTH_FRAME: usize = 1024;
/// Players who may wait for the host's answer at the same time. They give
/// their handshake slot back, so they never keep out somebody with a pass.
const MAX_KNOCKS: usize = 16;
/// ... and how many of those from one address.
const MAX_KNOCKS_PER_IP: usize = 4;
/// Authenticated connections (welcomed or still preparing) kept at most.
const MAX_CONNECTIONS: usize = MAX_CLIENTS * 3;
/// File requests one connection may have in flight.
const MAX_FILE_JOBS: usize = 4;
/// Told to anyone who may not join a locked lobby.
fn locked_text() -> String {
    wire!("The lobby is locked.")
}
/// Detail of a locked-in player whose connection is gone. Sent in English like
/// every lobby detail; shown with `sims4friends_lang::received`.
// lang: "Connection lost"
pub const LOST_TEXT: &str = "Connection lost";

pub struct HostConfig {
    /// Addresses to listen on (port 0 = pick a free one).
    pub bind: Vec<SocketAddr>,
    /// Empty: nobody needs a code, every new player is asked about
    /// ([`HostEvent::Knock`]).
    pub room_code: String,
    pub identity: Identity,
    pub files: Arc<dyn FileProvider>,
    /// Advertised in `Welcome` so clients know which save to fetch.
    pub save: Option<FileMeta>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    Joined(PeerInfo),
    Left(PeerInfo),
    /// `game_version` is what the peer itself announced in its (room code
    /// authenticated) `Hello` / `Ready` identity. `status.detail` is free text
    /// as the client sent it (English from Sims4Friends clients; not translated here).
    Status { peer_name: String, game_version: String, status: Status },
    /// A game frame addressed to the host (or broadcast); `peer` = source.
    Game(GameMsg),
    /// `reason` is in the player's language.
    Rejected { addr: SocketAddr, reason: String },
    /// Somebody without a room code wants to join; see [`Host::answer_knock`].
    Knock { id: u64, name: String, addr: SocketAddr },
    /// That question is settled: answered, timed out or the player gave up.
    KnockOver { id: u64 },
    /// The lobby changed (also sent to every joined client as `Kind::Lobby`).
    /// Details stay in English, as sent (compare with [`LOST_TEXT`], show with `received`).
    Lobby(Lobby),
    /// Lines of a player's logs, without control characters.
    Log { peer_name: String, text: String },
}

struct Conn {
    outbox: Arc<Outbox>,
    stream: Sock,
    /// `Some` once welcomed.
    peer: Option<PeerInfo>,
    /// The player's own lobby line, as last reported (cleaned).
    report: LobbyReport,
}

/// Everybody who was in the lobby when it was locked, and the pack plan of
/// that moment.
struct Locked {
    /// Peer id -> name. Only these names may come back, each under its old id.
    roster: BTreeMap<u16, String>,
    packs: Option<PackPlan>,
}

struct LobbyState {
    host: LobbyReport,
    save: Option<SaveRef>,
    locked: Option<Locked>,
    /// `start_game` was called (and the lobby not unlocked since): players
    /// who come back get a `LobbyStart` as well.
    started: bool,
    /// Somebody closed the game in the middle of the round (`Lobby::reloading`).
    reloading: bool,
    /// Players without a connection who had left the running round or were in
    /// its world. Their world differs now: they only come back once the round
    /// is over and everybody loaded anew (user, 17.12.). Whoever was still
    /// loading is waited for and comes back at once.
    left_round: BTreeSet<u16>,
    /// What everybody was sent last; nothing is sent while this is unchanged.
    last: Lobby,
}

impl LobbyState {
    fn round_over(&mut self) {
        self.started = false;
        self.reloading = false;
        self.left_round.clear();
    }
}

struct State {
    conns: HashMap<u64, Conn>,
    next_conn: u64,
    handshakes: usize,
    handshakes_by_ip: HashMap<IpAddr, usize>,
    /// The id the next admitted client gets (if free). Ids are handed out in
    /// rising order and only reused after the counter wrapped, so a frame
    /// still addressed to a peer that just left never reaches a newcomer.
    next_peer: u16,
    lobby: LobbyState,
    next_knock: u64,
    /// Players waiting for an answer.
    knocks: HashMap<u64, (IpAddr, Sender<bool>)>,
    /// When somebody from this address may be asked about next.
    knock_pauses: HashMap<IpAddr, Instant>,
    /// Keys of the passes handed out to players who were let in.
    passes: Vec<[u8; 32]>,
}

struct Shared {
    key: [u8; 32],
    /// Players are let in by the host's player, not by a room code.
    ask: bool,
    files: Arc<dyn FileProvider>,
    identity: Mutex<Identity>,
    save: Mutex<Option<FileMeta>>,
    // Lock order: `state` first, then anything else.
    state: Mutex<State>,
    events: Mutex<Sender<HostEvent>>,
    stop: AtomicBool,
    timings: Timings,
    allow: fn(IpAddr) -> bool,
    addrs: Vec<SocketAddr>,
}

/// Handle to a running host. Cheap to clone; all clones control the same host.
#[derive(Clone)]
pub struct Host {
    sh: Arc<Shared>,
}

impl Host {
    pub fn start(cfg: HostConfig) -> anyhow::Result<(Host, Receiver<HostEvent>)> {
        Host::start_with(cfg, Timings::default(), addr::is_allowed_peer)
    }

    pub(crate) fn start_with(
        cfg: HostConfig,
        timings: Timings,
        allow: fn(IpAddr) -> bool,
    ) -> anyhow::Result<(Host, Receiver<HostEvent>)> {
        anyhow::ensure!(!cfg.bind.is_empty(), "{}", t!("No address to listen on"));
        let mut listeners = Vec::new();
        let mut addrs = Vec::new();
        for b in &cfg.bind {
            let l = TcpListener::bind(b).with_context(|| t!("Cannot open port {port} on {ip}", port = b.port(), ip = b.ip()))?;
            l.set_nonblocking(true)?;
            addrs.push(l.local_addr()?);
            listeners.push(l);
        }
        let (tx, rx) = channel();
        let mut state = State {
            conns: HashMap::new(),
            next_conn: 1,
            handshakes: 0,
            handshakes_by_ip: HashMap::new(),
            next_peer: 1,
            lobby: LobbyState {
                host: LobbyReport::default(),
                save: None,
                locked: None,
                started: false,
                reloading: false,
                left_round: BTreeSet::new(),
                last: Lobby::default(),
            },
            next_knock: 1,
            knocks: HashMap::new(),
            knock_pauses: HashMap::new(),
            passes: Vec::new(),
        };
        state.lobby.last = build_lobby(&state, &cfg.identity.name);
        let sh = Arc::new(Shared {
            key: auth::derive_key(&cfg.room_code),
            ask: cfg.room_code.trim().is_empty(),
            files: cfg.files,
            identity: Mutex::new(cfg.identity),
            save: Mutex::new(cfg.save),
            state: Mutex::new(state),
            events: Mutex::new(tx),
            stop: AtomicBool::new(false),
            timings,
            allow,
            addrs,
        });
        for l in listeners {
            let sh = sh.clone();
            thread::Builder::new().name("sims4friends-accept".into()).spawn(move || accept_loop(sh, l))?;
        }
        Ok((Host { sh }, rx))
    }

    /// The addresses actually bound (with real ports).
    pub fn local_addrs(&self) -> Vec<SocketAddr> {
        self.sh.addrs.clone()
    }

    /// Everyone in the session including the host (id 0), sorted by id.
    pub fn peers(&self) -> Vec<PeerInfo> {
        let st = lock(&self.sh.state);
        self.sh.peer_list(&st)
    }

    /// Sends a game frame from the host. `msg.peer` is the destination
    /// (a client id or `BROADCAST_PEER`); clients see `peer = HOST_PEER`.
    pub fn send_game(&self, msg: GameMsg) {
        let dest = msg.peer;
        if dest == HOST_PEER {
            return;
        }
        let bytes = Arc::new(GameMsg { peer: HOST_PEER, channel: msg.channel, data: msg.data }.to_frame().encode());
        let victims = {
            let st = lock(&self.sh.state);
            push_where(&st, &bytes, |p| dest == BROADCAST_PEER || p.id == dest)
        };
        self.sh.drop_conns(victims);
    }

    /// Shows a text to all joined clients. Send it in English (`wire!`): each
    /// client translates it.
    pub fn notice(&self, text: &str) {
        let bytes = Arc::new(Frame::json(Kind::Notice, &Notice { text: text.to_string() }).encode());
        let victims = {
            let st = lock(&self.sh.state);
            push_where(&st, &bytes, |_| true)
        };
        self.sh.drop_conns(victims);
    }

    /// Replaces the host identity (after the host updated its own game).
    /// Later `Challenge`s and `Ready` checks use the new value.
    pub fn set_identity(&self, id: Identity) {
        *lock(&self.sh.identity) = id;
        // The host's name is part of the lobby.
        self.sh.change_lobby(|_| {});
    }

    /// Replaces the save advertised in later `Welcome`s.
    pub fn set_save(&self, save: Option<FileMeta>) {
        *lock(&self.sh.save) = save;
    }

    /// The lobby as it is now: the host (id 0), every joined client and,
    /// while locked, the locked-in players whose connection is gone (state
    /// `checking`, detail [`LOST_TEXT`]), sorted by id.
    pub fn lobby(&self) -> Lobby {
        let st = lock(&self.sh.state);
        build_lobby(&st, &lock(&self.sh.identity).name)
    }

    /// Sets the host's own lobby line (id 0).
    pub fn set_host_report(&self, mut report: LobbyReport) {
        clean_report(&mut report);
        self.sh.change_lobby(|st| st.lobby.host = report);
    }

    /// Sets the save everybody plays, as shown in the lobby and sent in
    /// `LobbyStart`. Works while locked too (a newer state of the same game).
    /// The clients' `save_sha256` stays as they reported it.
    pub fn set_lobby_save(&self, save: Option<SaveRef>) {
        self.sh.change_lobby(|st| st.lobby.save = save);
    }

    /// Locks the lobby: from now on only the players who are in it now may
    /// (re)join, and the pack plan stays as it is now. No-op when locked.
    pub fn lock(&self) {
        let host_name = lock(&self.sh.identity).name.clone();
        self.sh.change_lobby(|st| {
            if st.lobby.locked.is_some() {
                return;
            }
            let packs = build_lobby(st, &host_name).packs;
            freeze(st, packs);
        });
    }

    /// [`Host::lock`], but only if every player's packs are known: a plan
    /// frozen without them could leave packs on that somebody lacks.
    /// Otherwise nothing changes and the names of those players are returned.
    pub fn lock_with_known_packs(&self) -> Result<(), Vec<String>> {
        let host_name = lock(&self.sh.identity).name.clone();
        let mut unknown = Vec::new();
        self.sh.change_lobby(|st| {
            if st.lobby.locked.is_some() {
                return;
            }
            let lobby = build_lobby(st, &host_name);
            unknown = lobby.players.iter().filter(|p| p.packs.is_none()).map(|p| p.name.clone()).collect();
            if unknown.is_empty() {
                freeze(st, lobby.packs);
            }
        });
        if unknown.is_empty() {
            Ok(())
        } else {
            Err(unknown)
        }
    }

    /// Sends the lobby to every client once more although nothing changed.
    /// A client whose attempts to fetch the save all failed tries again then.
    pub fn repeat_lobby(&self) {
        let victims = {
            let st = lock(&self.sh.state);
            push_where(&st, &Arc::new(Frame::json(Kind::Lobby, &st.lobby.last).encode()), |_| true)
        };
        self.sh.drop_conns(victims);
    }

    /// Unlocks the lobby: anybody may join again, the pack plan follows the
    /// players again and the lines of players who are gone disappear.
    pub fn unlock(&self) {
        self.sh.change_lobby(|st| {
            st.lobby.locked = None;
            st.lobby.round_over();
        });
    }

    /// Everybody closes the game to load the newest save (`Lobby::reloading`).
    pub fn set_reloading(&self, on: bool) {
        self.sh.change_lobby(|st| st.lobby.reloading = on);
    }

    /// Ends the running round without unlocking: nobody gets a `LobbyStart`
    /// until the host starts the lobby again.
    pub fn end_round(&self) {
        self.sh.change_lobby(|st| st.lobby.round_over());
    }

    pub fn is_locked(&self) -> bool {
        lock(&self.sh.state).lobby.locked.is_some()
    }

    /// Starts the game: sends `LobbyStart` (current lobby save, the pack plan
    /// frozen at lock time) to every joined client and returns it. Fails
    /// unless the lobby is locked. Players who come back later get one too,
    /// with the save as it is then.
    pub fn start_game(&self) -> anyhow::Result<LobbyStart> {
        let (start, victims) = {
            let mut st = lock(&self.sh.state);
            let Some(start) = start_message(&st) else {
                bail!("{}", t!("The lobby is not locked. Lock it first, then start."));
            };
            st.lobby.started = true;
            let bytes = Arc::new(Frame::json(Kind::LobbyStart, &start).encode());
            (start, push_where(&st, &bytes, |_| true))
        };
        self.sh.drop_conns(victims);
        // After the start, so nobody sees a running round before its start.
        self.sh.change_lobby(|_| {});
        Ok(start)
    }

    /// Lets the player behind a [`HostEvent::Knock`] in, or not. Returns
    /// whether that player was still waiting.
    pub fn answer_knock(&self, id: u64, yes: bool) -> bool {
        lock(&self.sh.state).knocks.remove(&id).is_some_and(|(_, tx)| tx.send(yes).is_ok())
    }

    /// Stops listening and disconnects everyone. Idempotent.
    pub fn shutdown(&self) {
        self.sh.stop.store(true, Ordering::SeqCst);
        let ids: Vec<u64> = lock(&self.sh.state).conns.keys().copied().collect();
        self.sh.drop_conns(ids);
    }
}

/// The lobby as it follows from `st`. See [`Host::lobby`].
fn build_lobby(st: &State, host_name: &str) -> Lobby {
    let line = |id: u16, name: &str, r: &LobbyReport| LobbyPlayer {
        id,
        name: name.to_string(),
        state: r.state,
        detail: r.detail.clone(),
        packs: r.packs.clone(),
        save_sha256: r.save_sha256.clone(),
        // The round can be over before the player's next report.
        left: r.left && st.lobby.started,
        travelling: r.travelling,
    };
    let mut players = vec![line(HOST_PEER, host_name, &st.lobby.host)];
    for c in st.conns.values() {
        if let Some(p) = &c.peer {
            players.push(line(p.id, &p.name, &c.report));
        }
    }
    if let Some(locked) = &st.lobby.locked {
        // Kept so the host sees whom the locked game is waiting for.
        for (&id, name) in &locked.roster {
            if !players.iter().any(|p| p.id == id) {
                let left = st.lobby.left_round.contains(&id);
                players.push(LobbyPlayer { id, name: name.clone(), detail: LOST_TEXT.into(), left, ..Default::default() });
            }
        }
    }
    players.sort_by_key(|p| p.id);
    let packs = match &st.lobby.locked {
        Some(locked) => locked.packs.clone(),
        None => pack_plan(&players),
    };
    Lobby {
        players,
        locked: st.lobby.locked.is_some(),
        save: st.lobby.save.clone(),
        packs,
        started: st.lobby.started,
        reloading: st.lobby.reloading,
    }
}

/// Locks the lobby with the players who are in it now and the given plan.
fn freeze(st: &mut State, packs: Option<PackPlan>) {
    let roster = st.conns.values().filter_map(|c| c.peer.as_ref()).map(|p| (p.id, p.name.clone())).collect();
    st.lobby.locked = Some(Locked { roster, packs });
}

/// The `LobbyStart` for the current lobby: its save and the frozen plan.
/// `None` unless locked.
fn start_message(st: &State) -> Option<LobbyStart> {
    let locked = st.lobby.locked.as_ref()?;
    Some(LobbyStart { save: st.lobby.save.clone(), packs: locked.packs.clone() })
}

/// The intersection of the reported pack lists; `None` while nobody's packs
/// are known (an empty plan would switch off every pack).
fn pack_plan(players: &[LobbyPlayer]) -> Option<PackPlan> {
    if players.iter().all(|p| p.packs.is_none()) {
        return None;
    }
    Some(PackPlan::from_players(players.iter().map(|p| p.packs.as_deref())))
}

/// Pushes to every welcomed connection matching `pick`; returns the ids of
/// connections whose queue overflowed (they must be dropped by the caller,
/// after releasing the state lock).
fn push_where(st: &State, bytes: &Arc<Vec<u8>>, pick: impl Fn(&PeerInfo) -> bool) -> Vec<u64> {
    let mut victims = Vec::new();
    for (id, c) in &st.conns {
        if let Some(p) = &c.peer {
            if pick(p) && !c.outbox.push_bytes(bytes.clone()) {
                victims.push(*id);
            }
        }
    }
    victims
}

impl Shared {
    /// Takes back a slot given up with `handshake_done`; may exceed the limits.
    fn handshake_again(&self, ip: IpAddr) {
        let mut st = lock(&self.state);
        st.handshakes += 1;
        *st.handshakes_by_ip.entry(ip).or_insert(0) += 1;
    }

    /// Frees the handshake slot taken in `accept_loop`.
    fn handshake_done(&self, ip: IpAddr) {
        let mut st = lock(&self.state);
        st.handshakes = st.handshakes.saturating_sub(1);
        match st.handshakes_by_ip.get_mut(&ip) {
            Some(n) if *n > 1 => *n -= 1,
            _ => {
                st.handshakes_by_ip.remove(&ip);
            }
        }
    }

    /// Whether the host's player may be asked about somebody from `ip` now;
    /// if so, the next question from there has to wait.
    fn may_ask(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut st = lock(&self.state);
        st.knock_pauses.retain(|_, until| *until > now);
        if st.knock_pauses.contains_key(&ip) {
            return false;
        }
        st.knock_pauses.insert(ip, now + self.timings.knock_pause);
        true
    }

    fn emit(&self, ev: HostEvent) {
        let _ = lock(&self.events).send(ev);
    }

    /// Rebuilds the lobby; if it differs from what everybody was sent last,
    /// sends it to every joined client and emits `HostEvent::Lobby`. Returns
    /// whether it was sent. Overflowed connections are added to `victims`.
    fn refresh_lobby(&self, st: &mut State, victims: &mut Vec<u64>) -> bool {
        let lobby = build_lobby(st, &lock(&self.identity).name);
        if lobby == st.lobby.last {
            return false;
        }
        let bytes = Arc::new(Frame::json(Kind::Lobby, &lobby).encode());
        victims.extend(push_where(st, &bytes, |_| true));
        st.lobby.last = lobby.clone();
        self.emit(HostEvent::Lobby(lobby));
        true
    }

    /// Applies `change` and refreshes the lobby.
    fn change_lobby(&self, change: impl FnOnce(&mut State)) {
        let mut victims = Vec::new();
        {
            let mut st = lock(&self.state);
            change(&mut st);
            self.refresh_lobby(&mut st, &mut victims);
        }
        self.drop_conns(victims);
    }

    /// Replaces the lobby line of joined connection `conn_id`.
    fn set_report(&self, conn_id: u64, report: LobbyReport) {
        self.change_lobby(|st| {
            if let Some(c) = st.conns.get_mut(&conn_id) {
                c.report = report;
            }
        });
    }

    /// While locked: may somebody called `name` (from `Hello`) go on? The
    /// final decision is taken at `Ready`; this only spares strangers the wait.
    fn may_enter(&self, name: &str) -> bool {
        match &lock(&self.state).lobby.locked {
            None => true,
            Some(locked) => locked.roster.values().any(|n| n == name),
        }
    }

    fn peer_list(&self, st: &State) -> Vec<PeerInfo> {
        let mut v: Vec<PeerInfo> = st.conns.values().filter_map(|c| c.peer.clone()).collect();
        v.sort_by_key(|p| p.id);
        v.insert(0, PeerInfo { id: HOST_PEER, name: lock(&self.identity).name.clone() });
        v
    }

    /// Removes connections, closes their sockets and tells everyone else.
    /// Safe to call more than once for the same id.
    fn drop_conns(&self, mut work: Vec<u64>) {
        while let Some(id) = work.pop() {
            let mut st = lock(&self.state);
            let Some(conn) = st.conns.remove(&id) else { continue };
            conn.outbox.close();
            cut(&conn.stream);
            if let Some(peer) = conn.peer {
                if st.lobby.started && (conn.report.left || conn.report.state == PlayerState::InWorld) {
                    st.lobby.left_round.insert(peer.id);
                }
                let ev = PeerEvent { change: PeerChange::Left, peer: peer.clone() };
                let bytes = Arc::new(Frame::json(Kind::PeerEvent, &ev).encode());
                work.extend(push_where(&st, &bytes, |_| true));
                self.emit(HostEvent::Left(peer));
                self.refresh_lobby(&mut st, &mut work);
            }
        }
    }

    /// Handles `Ready`: admits the client or says why not.
    fn admit(&self, conn_id: u64, client: &Identity) -> Result<(u16, Vec<u64>), Reject> {
        let mut st = lock(&self.state);
        let host = lock(&self.identity).clone();
        if !version::compatible(client, &host) {
            return Err(Reject { code: RejectCode::Mismatch, message: describe_mismatch(client, &host) });
        }
        let used: Vec<u16> = st.conns.values().filter_map(|c| c.peer.as_ref().map(|p| p.id)).collect();
        if used.len() >= MAX_CLIENTS {
            return Err(Reject { code: RejectCode::Full, message: full_message() });
        }
        // In a locked lobby only the players of the lock-time roster come back, under their old id.
        let back = match &st.lobby.locked {
            Some(locked) => Some(roster_id(locked, &used, &client.name)?),
            None => None,
        };
        if back.is_some_and(|id| st.lobby.left_round.contains(&id)) {
            // The player's launcher tries again by itself and gets in after the round.
            return Err(Reject {
                code: RejectCode::Other,
                message: wire!(
                    "The connection was lost during the round. Please close the game without saving; everybody loads anew, \
                     then you get back in with the newest save."
                ),
            });
        }
        let id = match back {
            Some(id) => id,
            None => fresh_id(&mut st, &used),
        };
        let me = PeerInfo { id, name: client.name.clone() };
        let mut peers = self.peer_list(&st);
        peers.push(me.clone());
        peers.sort_by_key(|p| p.id);
        let welcome = Welcome { peer_id: id, peers, save: lock(&self.save).clone() };
        let joined = PeerEvent { change: PeerChange::Joined, peer: me.clone() };
        let joined = Arc::new(Frame::json(Kind::PeerEvent, &joined).encode());
        // Others learn about the newcomer before it can send them anything.
        let mut victims = push_where(&st, &joined, |_| true);
        let Some(conn) = st.conns.get_mut(&conn_id) else {
            return Err(Reject { code: RejectCode::Other, message: wire!("The connection was already closed") });
        };
        if !conn.outbox.push(&Frame::json(Kind::Welcome, &welcome)) {
            victims.push(conn_id);
        }
        conn.peer = Some(me.clone());
        self.emit(HostEvent::Joined(me));
        // The newcomer gets the lobby right after `Welcome`, changed or not.
        if !self.refresh_lobby(&mut st, &mut victims) {
            let lobby = Frame::json(Kind::Lobby, &st.lobby.last);
            if let Some(c) = st.conns.get(&conn_id) {
                if !c.outbox.push(&lobby) {
                    victims.push(conn_id);
                }
            }
        }
        // Back in a game that has already been started: start again (with the save as it is now).
        if let Some(start) = start_message(&st).filter(|_| st.lobby.started) {
            if let Some(c) = st.conns.get(&conn_id) {
                if !c.outbox.push(&Frame::json(Kind::LobbyStart, &start)) {
                    victims.push(conn_id);
                }
            }
        }
        Ok((id, victims))
    }

    /// Delivers a game frame sent by welcomed client `src`. The destination
    /// is taken from the frame, the source is always the real sender.
    fn route(&self, src: u16, payload: &[u8]) {
        let Ok(msg) = GameMsg::from_payload(payload) else { return };
        let dest = msg.peer;
        let delivered = GameMsg { peer: src, channel: msg.channel, data: msg.data };
        if dest != HOST_PEER && dest != src {
            let bytes = Arc::new(delivered.to_frame().encode());
            let victims = {
                let st = lock(&self.state);
                push_where(&st, &bytes, |p| p.id != src && (dest == BROADCAST_PEER || p.id == dest))
            };
            self.drop_conns(victims);
        }
        if dest == HOST_PEER || dest == BROADCAST_PEER {
            self.emit(HostEvent::Game(delivered));
        }
    }
}

/// The next unused client id (see `State::next_peer`).
fn fresh_id(st: &mut State, used: &[u16]) -> u16 {
    loop {
        let candidate = st.next_peer;
        // 0 is the host, 0xFFFF means "everyone".
        st.next_peer = if candidate >= BROADCAST_PEER - 1 { 1 } else { candidate + 1 };
        if candidate != HOST_PEER && candidate != BROADCAST_PEER && !used.contains(&candidate) {
            return candidate;
        }
    }
}

/// While locked: the id under which a player called `name` comes back. Only
/// names from the lock-time roster get in, and only while no connection holds
/// that id (a second claim to a connected player is refused). If two locked-in
/// players share a name, the lowest free id of that name is used.
fn roster_id(locked: &Locked, used: &[u16], name: &str) -> Result<u16, Reject> {
    let mut known = false;
    for (&id, n) in &locked.roster {
        if n == name {
            known = true;
            if !used.contains(&id) {
                return Ok(id);
            }
        }
    }
    let message = if known {
        wire!("The lobby is locked. “{name}” is already connected. If your old connection just dropped, try again in a moment.", name)
    } else {
        locked_text()
    };
    Err(Reject { code: RejectCode::Other, message })
}

fn full_message() -> String {
    wire!("The host is full (at most {max} players).", max = MAX_CLIENTS)
}

fn describe_mismatch(client: &Identity, host: &Identity) -> String {
    let mut parts: Vec<String> = Vec::new();
    for m in version::compare(client, host) {
        parts.push(match m {
            Mismatch::Bootstrap { local, host } => wire!("Base protocol {local} (you) / {host} (host)", local, host),
            Mismatch::Launcher { local, host } => wire!("Sims4Friends version {local} (you) / {host} (host)", local, host),
            Mismatch::Mod => wire!("the installed Sims4Friends mod differs"),
            Mismatch::LauncherOtherOs { local_os, host_os } => {
                wire!("Sims4Friends version differs ({local_os} / {host_os})", local_os, host_os)
            }
            Mismatch::Game { local, host, .. } => wire!("Game version {local} (you) / {host} (host)", local, host),
            Mismatch::GameUnknown => wire!("game version unknown"),
        });
    }
    if client.proto != host.proto && parts.is_empty() {
        parts.push(wire!("Protocol {local} (you) / {host} (host)", local = client.proto, host = host.proto));
    }
    if parts.is_empty() {
        parts.push(wire!("unknown difference"));
    }
    wire!("Versions do not match yet: {list}.", list = parts.join("; "))
}

/// `true` for a name that is safe to hand to a [`FileProvider`]: a relative
/// path with `/` separators, no empty / `.` / `..` components, no backslash,
/// no drive letter or stream (`:`) and no control characters.
pub fn is_safe_relative_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 1024 {
        return false;
    }
    if name.chars().any(|c| c == '\\' || c == ':' || c.is_control()) {
        return false;
    }
    name.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            // Windows silently strips trailing dots and spaces ("x." opens "x").
            && !part.ends_with(' ')
            && !part.ends_with('.')
            && !is_windows_device_name(part)
    })
}

/// `CON`, `NUL`, `COM1`, `LPT1.txt` ... open devices on Windows, not files.
fn is_windows_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

fn accept_loop(sh: Arc<Shared>, listener: TcpListener) {
    while !sh.stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) => {
                let ip = addr::canonical(peer.ip());
                {
                    let mut st = lock(&sh.state);
                    let from_ip = st.handshakes_by_ip.get(&ip).copied().unwrap_or(0);
                    if st.handshakes >= MAX_HANDSHAKES || from_ip >= MAX_HANDSHAKES_PER_IP {
                        continue; // drops the socket
                    }
                    st.handshakes += 1;
                    st.handshakes_by_ip.insert(ip, from_ip + 1);
                }
                let deadline = Instant::now() + sh.timings.handshake_total;
                let sh2 = sh.clone();
                let stream = Sock::new(stream);
                let spawned = thread::Builder::new().name("sims4friends-conn".into()).spawn(move || {
                    let authed = handshake(&sh2, &stream, peer, deadline);
                    sh2.handshake_done(ip);
                    if let Some((hello, key, reader)) = authed {
                        serve(sh2, stream, reader, peer, hello, key);
                    }
                });
                if spawned.is_err() {
                    sh.handshake_done(ip);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(10)),
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Writes a `Reject`, then closes politely: half-close and wait briefly for
/// the peer to close, so unread input does not turn the close into a reset
/// that would swallow the message.
fn reject_and_close(stream: &TcpStream, reject: &Reject) {
    let mut w = stream;
    let _ = w.write_all(&Frame::json(Kind::Reject, reject).encode());
    linger(stream);
}

fn linger(stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let deadline = Instant::now() + Duration::from_millis(1500);
    let mut buf = [0u8; 2048];
    let mut r = stream;
    while Instant::now() < deadline {
        match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

/// Runs the bootstrap handshake up to and including `AuthOk`. Everything has
/// to arrive before `deadline`; frames are size-capped before they are read.
/// Returns the (cleaned) `Hello`, the key of this connection for
/// authenticating file answers, and the reader to continue with.
fn handshake(
    sh: &Arc<Shared>,
    stream: &Sock,
    peer: SocketAddr,
    deadline: Instant,
) -> Option<(Hello, [u8; 32], BufReader<Sock>)> {
    let t = &sh.timings;
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(t.write_timeout));
    let refuse = |code: RejectCode, message: String| {
        reject_and_close(stream, &Reject { code, message: message.clone() });
        sh.emit(HostEvent::Rejected { addr: peer, reason: received(&message) });
        None
    };

    // Before reading a single byte: only private / tunnel addresses.
    if !(sh.allow)(addr::canonical(peer.ip())) {
        return refuse(RejectCode::NotLan, wire!("Only connections from the local network or a tunnel are allowed."));
    }
    let mut reader = BufReader::new(stream.clone());
    let mut w: &TcpStream = stream;
    // Each step has its own limit as well, so a mute socket is gone quickly.
    let step = |deadline: Instant| deadline.min(Instant::now() + t.handshake);

    let hello_frame = read_frame_bounded(&mut reader, MAX_HELLO_FRAME, step(deadline)).ok()?;
    if !hello_frame.is(Kind::Hello) {
        return refuse(RejectCode::Other, wire!("Unexpected first message."));
    }
    let mut hello: Hello = match hello_frame.parse("Hello") {
        Ok(h) => h,
        Err(_) => return refuse(RejectCode::Bootstrap, wire!("Unreadable sign-in (different base protocol?).")),
    };
    // Only the parsed copy is cleaned; the MAC below covers the raw bytes.
    clean_identity(&mut hello.identity);
    if hello.identity.bootstrap != BOOTSTRAP_VERSION {
        return refuse(
            RejectCode::Bootstrap,
            wire!(
                "Base protocol {theirs} is not supported (host: {ours}). Please update Sims4Friends by hand.",
                theirs = hello.identity.bootstrap,
                ours = BOOTSTRAP_VERSION
            ),
        );
    }
    {
        let st = lock(&sh.state);
        let welcomed = st.conns.values().filter(|c| c.peer.is_some()).count();
        if welcomed >= MAX_CLIENTS || st.conns.len() >= MAX_CONNECTIONS {
            drop(st);
            return refuse(RejectCode::Full, full_message());
        }
    }

    let challenge = Challenge { identity: lock(&sh.identity).clone(), nonce: auth::nonce() };
    let challenge_frame = Frame::json(Kind::Challenge, &challenge);
    w.write_all(&challenge_frame.encode()).ok()?;

    let resp_frame = read_frame_bounded(&mut reader, MAX_AUTH_FRAME, step(deadline)).ok()?;
    let response = resp_frame.is(Kind::AuthResponse).then(|| resp_frame.parse::<AuthResponse>("AuthResponse").ok()).flatten();
    let mut keys = vec![sh.key];
    keys.extend(lock(&sh.state).passes.iter().copied());
    let fits = |k: &[u8; 32]| {
        response
            .as_ref()
            .is_some_and(|r| auth::verify_mac(k, auth::CLIENT_LABEL, &hello_frame.payload, &challenge_frame.payload, &r.mac))
    };
    let Some(used) = keys.iter().position(fits) else {
        // Constant delay: slows down guessing and hides how the check failed.
        thread::sleep(t.bad_auth_delay);
        return refuse(RejectCode::BadAuth, wire!("Wrong room code from {name} ({ip}).", name = hello.identity.name, ip = peer.ip()));
    };
    let key = keys[used];
    if !sh.may_enter(&hello.identity.name) {
        let reject = Reject { code: RejectCode::Other, message: locked_text() };
        reject_and_close(stream, &reject);
        sh.emit(HostEvent::Rejected { addr: peer, reason: format!("{}: {}", hello.identity.name, received(&reject.message)) });
        return None;
    }
    let mut pass = None;
    if sh.ask && used == 0 {
        let ip = addr::canonical(peer.ip());
        sh.handshake_done(ip);
        let answer = knock(sh, stream, &hello.identity.name, peer);
        sh.handshake_again(ip);
        if let Err(message) = answer {
            reject_and_close(stream, &Reject { code: RejectCode::Declined, message });
            return None;
        }
        let new = auth::nonce();
        lock(&sh.state).passes.push(auth::derive_key(&new));
        pass = Some(new);
    }
    let mac = auth::transcript_mac(&key, auth::HOST_LABEL, &hello_frame.payload, &challenge_frame.payload);
    w.write_all(&Frame::json(Kind::AuthOk, &AuthOk { mac: auth::to_hex(&mac), pass }).encode()).ok()?;
    let key = session_key(&key, &hello_frame.payload, &challenge_frame.payload);
    Some((hello, key, reader))
}

/// Asks the host's player whether `name` may join and waits for the answer.
/// `Err` is the reason why not.
fn knock(sh: &Arc<Shared>, stream: &Sock, name: &str, peer: SocketAddr) -> Result<(), String> {
    let ip = addr::canonical(peer.ip());
    let (tx, rx) = channel();
    let id = {
        let mut st = lock(&sh.state);
        if st.knocks.len() >= MAX_KNOCKS || st.knocks.values().filter(|k| k.0 == ip).count() >= MAX_KNOCKS_PER_IP {
            return Err(wire!("Too many players are already waiting for an answer from the host."));
        }
        let id = st.next_knock;
        st.next_knock += 1;
        st.knocks.insert(id, (ip, tx));
        id
    };
    let mut asked = false;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(10)));
    let end = Instant::now() + sh.timings.knock;
    let mut next_ping = Instant::now();
    let result = loop {
        // One question at a time from each address, so nobody can bury the host in them.
        if !asked && sh.may_ask(ip) {
            asked = true;
            sh.emit(HostEvent::Knock { id, name: name.to_string(), addr: peer });
        }
        let answer = rx.recv_timeout(Duration::from_millis(200));
        if !sh.may_enter(name) {
            break Err(locked_text());
        }
        match answer {
            Ok(true) => break Ok(()),
            Ok(false) => {
                lock(&sh.state).knock_pauses.insert(ip, Instant::now() + sh.timings.knock_pause_refused);
                break Err(wire!("The host did not let you in."));
            }
            Err(_) => {}
        }
        if Instant::now() >= end || sh.stop.load(Ordering::SeqCst) {
            break Err(wire!("The host did not answer."));
        }
        // Nothing is due from the player now: anything but silence ends it.
        let silent = matches!(stream.peek(&mut [0u8; 1]), Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut));
        let mut told = true;
        if Instant::now() >= next_ping {
            next_ping = Instant::now() + sh.timings.ping_interval.min(Duration::from_secs(1));
            told = (&**stream).write_all(&Frame::empty(Kind::Ping).encode()).is_ok();
        }
        if !silent || !told {
            break Err(String::new());
        }
    };
    lock(&sh.state).knocks.remove(&id);
    if asked {
        sh.emit(HostEvent::KnockOver { id });
    }
    result
}

/// Everything after `AuthOk`; runs on the connection's reader thread.
fn serve(sh: Arc<Shared>, stream: Sock, mut reader: BufReader<Sock>, peer: SocketAddr, hello: Hello, key: [u8; 32]) {
    let t = sh.timings.clone();
    let outbox = Outbox::new(&t);
    let (for_state, for_writer) = (stream.clone(), stream.clone());
    let conn_id = {
        let mut st = lock(&sh.state);
        if sh.stop.load(Ordering::SeqCst) || st.conns.len() >= MAX_CONNECTIONS {
            let _ = stream.shutdown(Shutdown::Both);
            return;
        }
        let id = st.next_conn;
        st.next_conn += 1;
        st.conns.insert(id, Conn { outbox: outbox.clone(), stream: for_state, peer: None, report: LobbyReport::default() });
        id
    };
    {
        let outbox = outbox.clone();
        let (ping, wt) = (t.ping_interval, t.write_timeout);
        let spawned =
            thread::Builder::new().name("sims4friends-write".into()).spawn(move || run_writer(for_writer, &outbox, ping, wt));
        if spawned.is_err() {
            sh.drop_conns(vec![conn_id]);
            return;
        }
    }
    let _ = reader.get_ref().set_read_timeout(Some(t.pending_idle));

    let mut name = hello.identity.name.clone();
    let mut game_version = hello.identity.game_version.clone();
    let mut my_id: Option<u16> = None;
    let file_jobs = Arc::new(AtomicUsize::new(0));
    // The loop ends on EOF, on any socket error and on a read timeout (silence).
    while let Ok(frame) = read_frame(&mut reader) {
        // Dropped by someone else (queue overflow, shutdown): stop listening to it.
        if outbox.is_closed() {
            break;
        }
        match frame.kind() {
            Some(Kind::Ping) => {
                if !outbox.push(&Frame::empty(Kind::Pong)) {
                    break;
                }
            }
            Some(Kind::Status) => {
                if let Ok(mut status) = frame.parse::<Status>("Status") {
                    status.detail = clean_text(&status.detail, MAX_TEXT_CHARS);
                    sh.emit(HostEvent::Status { peer_name: name.clone(), game_version: game_version.clone(), status });
                }
            }
            Some(Kind::FileRequest) => {
                if let Ok(req) = frame.parse::<FileRequest>("FileRequest") {
                    spawn_file_job(&sh, &outbox, &file_jobs, req, key);
                }
            }
            Some(Kind::Ready) if my_id.is_none() => {
                let verdict = match frame.parse::<Ready>("Ready") {
                    Ok(mut ready) => {
                        clean_identity(&mut ready.identity);
                        game_version = ready.identity.game_version.clone();
                        sh.admit(conn_id, &ready.identity).map(|ok| (ok, ready.identity.name))
                    }
                    Err(_) => Err(Reject { code: RejectCode::Other, message: wire!("Unreadable Ready message.") }),
                };
                match verdict {
                    Ok(((id, victims), new_name)) => {
                        my_id = Some(id);
                        name = new_name;
                        let _ = reader.get_ref().set_read_timeout(Some(t.silence));
                        sh.drop_conns(victims);
                    }
                    Err(reject) => {
                        outbox.push(&Frame::json(Kind::Reject, &reject));
                        outbox.close_after_drain();
                        sh.emit(HostEvent::Rejected { addr: peer, reason: format!("{}: {}", name, translate_reject(reject.code, &reject.message)) });
                        // The writer half-closes once the Reject is out; wait for the client to hang up.
                        linger_read(&mut reader);
                        break;
                    }
                }
            }
            Some(Kind::LobbyReport) if my_id.is_some() => {
                if let Ok(mut report) = frame.parse::<LobbyReport>("LobbyReport") {
                    clean_report(&mut report);
                    sh.set_report(conn_id, report);
                }
            }
            Some(Kind::Log) if my_id.is_some() => {
                if let Ok(log) = frame.parse::<LogText>("LogText") {
                    let text = log.text.chars().filter(|c| *c == '\n' || !is_unprintable(*c)).collect();
                    sh.emit(HostEvent::Log { peer_name: name.clone(), text });
                }
            }
            Some(Kind::Game) => {
                // Before Welcome a client is not part of the session and may not send game data.
                if let Some(src) = my_id {
                    sh.route(src, &frame.payload);
                }
            }
            Some(Kind::Reject) => break,
            // Pong, frames that make no sense here and kinds from newer versions are skipped.
            _ => {}
        }
    }
    sh.drop_conns(vec![conn_id]);
}

fn linger_read(reader: &mut BufReader<Sock>) {
    let _ = reader.get_ref().set_read_timeout(Some(Duration::from_millis(250)));
    let deadline = Instant::now() + Duration::from_millis(1500);
    let mut buf = [0u8; 2048];
    while Instant::now() < deadline {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

fn spawn_file_job(sh: &Arc<Shared>, outbox: &Arc<Outbox>, jobs: &Arc<AtomicUsize>, req: FileRequest, key: [u8; 32]) {
    if jobs.fetch_add(1, Ordering::SeqCst) >= MAX_FILE_JOBS {
        jobs.fetch_sub(1, Ordering::SeqCst);
        let err = FileError { id: req.id, message: wire!("Too many file requests at the same time.") };
        // Control lane on purpose: must not block the reader thread.
        outbox.push(&Frame::json(Kind::FileError, &err));
        return;
    }
    let (sh2, outbox2, jobs2, id) = (sh.clone(), outbox.clone(), jobs.clone(), req.id);
    let spawned = thread::Builder::new().name("sims4friends-file".into()).spawn(move || {
        if let Err(message) = send_file(&sh2, &outbox2, &req, &key) {
            outbox2.push_file(&Frame::json(Kind::FileError, &FileError { id: req.id, message }));
        }
        jobs2.fetch_sub(1, Ordering::SeqCst);
    });
    if spawned.is_err() {
        jobs.fetch_sub(1, Ordering::SeqCst);
        outbox.push(&Frame::json(Kind::FileError, &FileError { id, message: wire!("Internal error.") }));
    }
}

/// Sends `FileAuth`, `FileMeta`, the chunks and `FileEnd` through the file
/// lane. `Err` carries the (English) text for a `FileError`.
fn send_file(sh: &Shared, outbox: &Outbox, req: &FileRequest, key: &[u8; 32]) -> Result<(), String> {
    // The name comes from the network: never let it escape the provider's folder.
    if !req.name.is_empty() && !is_safe_relative_name(&req.name) {
        return Err(wire!("Invalid file name."));
    }
    if req.what == sims4friends_proto::FileKind::ModFile && req.name.is_empty() {
        return Err(wire!("The file name is missing."));
    }
    // Asked for by versions up to 0.6.3, which updated themselves with the host's
    // program. A program comes from a signed release only.
    if req.what == sims4friends_proto::FileKind::Launcher {
        return Err(wire!("The host does not hand out Sims4Friends any more. Please update it yourself: its window offers the new version."));
    }
    let (path, display) = sh.files.resolve(req.what, &req.name).ok_or_else(|| wire!("The file is not available at the host."))?;
    let unreadable = |_| wire!("The host cannot read the file.");
    let mut file = std::fs::File::open(&path).map_err(unreadable)?;
    let meta = file.metadata().map_err(unreadable)?;
    if !meta.is_file() {
        return Err(wire!("The file is not available at the host."));
    }
    let size = meta.len();
    let sha256 = auth::sha256_reader((&mut file).take(size)).map_err(unreadable)?;
    file.seek(SeekFrom::Start(0)).map_err(unreadable)?;
    let gone = || wire!("Disconnected.");
    let meta = FileMeta { id: req.id, what: req.what, name: display, size, sha256 };
    // Bound to this connection's handshake, so nothing in between can swap the file.
    let proof = FileAuth { id: req.id, mac: file_mac(key, req.id, req.what, &req.name, size, &meta.sha256) };
    let proof = Frame { kind: KIND_FILE_AUTH, payload: serde_json::to_vec(&proof).unwrap_or_default() };
    if !outbox.push_file(&proof) || !outbox.push_file(&Frame::json(Kind::FileMeta, &meta)) {
        return Err(gone());
    }
    let mut offset = 0u64;
    while offset < size {
        let want = (size - offset).min(FILE_CHUNK as u64) as usize;
        let mut data = vec![0u8; want];
        file.read_exact(&mut data).map_err(|_| wire!("The file changed during the transfer."))?;
        if !outbox.push_file(&FileChunk { id: req.id, offset, data }.to_frame()) {
            return Err(gone());
        }
        offset += want as u64;
    }
    if !outbox.push_file(&Frame::json(Kind::FileEnd, &FileEnd { id: req.id })) {
        return Err(gone());
    }
    Ok(())
}
