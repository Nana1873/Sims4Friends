//! `sims4friends host`: run a session for up to eight friends.

use crate::app::{clean_name, default_name, room_code_warning, App};
use crate::autoload;
use crate::doctor_cmd;
use crate::files::HostFiles;
use crate::lobby::{self, OwnLine};
use crate::play::{self, GameWatch, LocalSave, PackWarnings};
use crate::starts::Starts;
use crate::ui::{self, say};
use anyhow::{anyhow, bail, Context, Result};
use sims4friends_doctor::savename;
use sims4friends_doctor::saves::{self, SaveInfo, SaveWatch};
use sims4friends_doctor::System;
use sims4friends_lang::{received, t, wire};
use sims4friends_net::addr::{self, Iface, IfaceKind};
use sims4friends_net::discovery::{self, Announce};
use sims4friends_net::host::{Host, HostConfig, HostEvent};
use sims4friends_net::ipc::{Bridge, ModEvent};
use sims4friends_net::text::clean_text;
use sims4friends_proto::version::cmp_versions;
use sims4friends_proto::{
    auth, FileKind, FileMeta, PeerChange, PeerEvent, PeerInfo, PlayerState, Role, SaveRef, Session, StatusState,
    DEFAULT_PORT, HOST_PEER, MAX_CLIENTS,
};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct HostArgs {
    pub name: Option<String>,
    /// Who knows this code gets in; without one the host is asked about everybody.
    pub code: Option<String>,
    pub port: Option<u16>,
    pub save: Option<String>,
    pub no_save: bool,
    pub bind: Vec<IpAddr>,
    pub no_discovery: bool,
    /// Lock the lobby by itself once this many clients are ready.
    pub auto_lock: Option<u8>,
    /// Start by itself once the lobby is locked.
    pub auto_start: bool,
    /// Do not start the game on "start"; tell the player instead.
    pub no_launch: bool,
}

/// What reaches the console loop. Game traffic never does: it is passed on
/// by the relay threads (see [`relay_from_network`] / [`relay_from_mod`]).
enum Ev {
    Host(HostEvent),
    Mod(ModEvent),
    /// The host's own game update finished (new version), failed (message) or was declined.
    Updated(UpdateResult),
    /// A fresh copy of the save is ready (or could not be made).
    Snapshot(Result<Snapshot, String>),
    /// A line typed on the console.
    Line(String),
    /// The console input ended; no line will come any more.
    InputClosed,
    /// A yes/no question for the console; the next line typed is the answer.
    Ask(String, Sender<bool>),
}

/// A lobby command typed on the host's console.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Lock,
    Unlock,
    Start,
    /// Start the game here once more.
    Again,
    Save,
    Show,
    /// Let the player with this number in, or not. Never without the number:
    /// who is first in line can change while the host is typing.
    Admit { yes: bool, id: Option<u64> },
    Help,
    Nothing,
    Unknown(String),
}

fn parse_command(line: &str) -> Command {
    let word = line.split_whitespace().next().unwrap_or("").to_lowercase();
    match word.as_str() {
        "" => Command::Nothing,
        // English, then German: both work whatever the language is.
        "lock" | "sperren" | "sperre" => Command::Lock,
        "unlock" | "entsperren" | "entsperre" => Command::Unlock,
        "start" | "starten" => Command::Start,
        "again" | "nochmal" => Command::Again,
        "save" | "speichern" => Command::Save,
        "lobby" | "list" | "liste" => Command::Show,
        "admit" | "zulassen" | "refuse" | "ablehnen" => Command::Admit {
            yes: matches!(word.as_str(), "admit" | "zulassen"),
            id: line.split_whitespace().nth(1).and_then(|n| n.parse().ok()),
        },
        "help" | "hilfe" | "?" => Command::Help,
        _ => Command::Unknown(clean_text(line, 40)),
    }
}

/// What a line typed while a yes/no question is open means.
#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Answer(bool),
    /// Nothing typed: ask again.
    Again,
    /// Not an answer: run it as a command; the question stays open.
    Command,
}

fn parse_reply(line: &str) -> Reply {
    match line.trim().to_lowercase().as_str() {
        "" => Reply::Again,
        "n" | "nein" | "no" => Reply::Answer(false),
        _ if ui::is_yes(line) => Reply::Answer(true),
        _ => Reply::Command,
    }
}

/// The commands, named in the language of the moment.
fn command_help() -> [String; 10] {
    [
        t!("Commands (type, then press Enter):"),
        t!("  lock        lock the lobby: nobody new joins, packs and save are fixed"),
        t!("  unlock      open the lobby again"),
        t!("  start       start The Sims 4 for everybody (the lobby must be locked)"),
        t!("  again       start The Sims 4 here once more if it is not running"),
        t!("  save        hand out the current state of the save to everybody again"),
        t!("  lobby       show the lobby again"),
        t!("  admit       let in whoever wants to join (with their number: admit 1)"),
        t!("  refuse      do not let them in"),
        t!("  help        this help"),
    ]
}

/// The host's own part of the lobby.
struct HostLobby {
    own: OwnLine,
    /// `start` was given since the lobby was locked.
    started: bool,
    /// `--auto-lock` is done: it fires once per run, and not at all after
    /// the host locked by hand.
    auto_locked: bool,
    /// The last start of the game on this machine.
    starts: Starts,
    game: GameWatch,
    /// What the player was told about the packs of the running game.
    told: PackWarnings,
    /// Everybody loads anew after somebody closed the game mid-round.
    reload: Option<Reload>,
    /// Somebody reached the world in this round: from then on a closed game
    /// is a quit in the middle of the round, not a game still coming up.
    in_world_seen: bool,
    /// The host's own game reached the world in this round.
    own_was_in_world: bool,
    /// `--auto-start` starts the first round only.
    auto_started: bool,
    /// While loading anew: whose game still runs, as last told.
    still_running: Vec<String>,
}

/// Loading anew (user, 16.12.): a player does not join a running game again
/// (his game would load the old state). When somebody closes the game in the
/// middle of the round, everybody closes it, the newest save goes out, the
/// round ends and the host starts it again. No button starts this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reload {
    /// Everybody quits the game (the host saves first).
    Quit,
    /// The save is read in again.
    Snapshot,
    /// The players fetch it; then the round ends.
    Fetch,
}

impl Reload {
    fn text(self) -> String {
        match self {
            Reload::Quit => t!("Loading anew: waiting until everybody has closed the game"),
            Reload::Snapshot => t!("Loading anew: reading in the save"),
            Reload::Fetch => t!("Loading anew: the players are fetching the save"),
        }
    }
}

/// Who closed the game, went back to the main menu or lost the connection in the middle of the round, in
/// English for the others; `None` while nobody did or nobody reached the world yet.
fn left_mid_round(hl: &HostLobby, lobby: &sims4friends_proto::Lobby, running: bool) -> Option<String> {
    if !hl.started || !hl.in_world_seen {
        return None;
    }
    let mut who: Vec<String> = Vec::new();
    if hl.own_was_in_world && (!running || hl.own.left_world) {
        who.push(wire!("The host"));
    }
    // A lost connection counts as well: whoever comes back has a world that
    // differs, so nobody gets back into the running round (user, 17.12.).
    who.extend(
        lobby
            .players
            .iter()
            .filter(|p| p.id != HOST_PEER && lobby::left_round(p))
            .map(|p| p.name.clone()),
    );
    (!who.is_empty()).then(|| who.join(", "))
}

/// The round is over: everybody closed the game and has the newest save. The
/// lobby stays locked; the host starts it again.
fn end_round(host: &Host, hl: &mut HostLobby) {
    set_reload(hl, host, None);
    host.end_round();
    hl.started = false;
    hl.own.started = false;
    hl.starts.new_round();
    hl.game.begin(false);
    hl.own.no_game = false;
    hl.own.game_closed = false;
    hl.own.left_world = false;
    hl.in_world_seen = false;
    hl.own_was_in_world = false;
    host.set_host_report(hl.own.report());
    ui::emit(ui::Event::RoundOver);
    say(t!("The game is closed for everybody and the newest save is handed out. Type “start” to go on."));
}

fn set_reload(hl: &mut HostLobby, host: &Host, step: Option<Reload>) {
    hl.reload = step;
    host.set_reloading(step.is_some());
    ui::emit(ui::Event::Reload(step.map(Reload::text).unwrap_or_default()));
}

/// Who still has the game running: everybody's game has to be off before the
/// save is read in again. Players whose connection is gone do not count.
fn games_running(lobby: &sims4friends_proto::Lobby) -> Vec<String> {
    lobby
        .players
        .iter()
        .filter(|p| p.id != HOST_PEER && matches!(p.state, PlayerState::InGame | PlayerState::InWorld))
        .map(|p| p.name.clone())
        .collect()
}

/// Who has not got the offered save yet (players whose connection is gone do not count).
fn save_missing(lobby: &sims4friends_proto::Lobby) -> Vec<String> {
    lobby
        .players
        .iter()
        .filter(|p| p.id != HOST_PEER && p.detail != sims4friends_net::host::LOST_TEXT)
        .filter(|p| !lobby::is_ready(p, lobby.save.as_ref()))
        .map(|p| p.name.clone())
        .collect()
}

/// The lobby's description of a save snapshot.
fn lobby_save(meta: &FileMeta, slot: &str, name: &str) -> SaveRef {
    SaveRef { slot: slot.to_string(), name: name.to_string(), size: meta.size, sha256: meta.sha256.clone() }
}

/// Locks the lobby: typed by the host, or by itself for `--auto-lock
/// <auto>`. Refused while somebody's packs are unknown (the plan would be
/// frozen without them); the automatic way then simply waits. Returns
/// whether the lobby is locked now.
fn lock_lobby(host: &Host, auto: Option<u8>) -> bool {
    if host.is_locked() {
        say(t!("The lobby is locked already."));
        return true;
    }
    if let Err(unknown) = host.lock_with_known_packs() {
        if auto.is_none() {
            ui::alert(t!(
                "The lobby was not locked: the packs of {names} are not known yet. Please type “lock” again in a moment.",
                names = unknown.join(", ")
            ));
        }
        return false;
    }
    if let Some(n) = auto {
        say(t!("{n} players are ready – the lobby is being locked (--auto-lock).", n));
    }
    say(t!("The lobby is locked: nobody new joins, packs and save are fixed. Type “start” to begin."));
    let l = host.lobby();
    let waiting: Vec<String> = l
        .players
        .iter()
        .filter(|p| p.id != HOST_PEER && !lobby::is_ready(p, l.save.as_ref()))
        .map(|p| format!("{} ({})", p.name, lobby::state_text(p.state)))
        .collect();
    if !waiting.is_empty() {
        say(t!("  Not ready yet: {names}", names = waiting.join(", ")));
    }
    true
}

fn start_round(app: &App, host: &Host, hl: &mut HostLobby, offer: &SaveOffer, no_launch: bool) {
    if hl.started {
        say(t!("The game was started already. (For a new start: “unlock”, “lock”, then “start”.)"));
        return;
    }
    let start = match host.start_game() {
        Ok(start) => start,
        Err(e) => {
            say(format!("{e:#}"));
            return;
        }
    };
    hl.started = true;
    hl.own.started = true;
    ui::emit(ui::Event::Started);
    host.set_host_report(hl.own.report());
    say(t!("Start! All players get the start signal now."));
    start_here(app, start.packs.as_ref(), hl, offer, no_launch);
}

fn start_here(app: &App, plan: Option<&sims4friends_proto::PackPlan>, hl: &mut HostLobby, offer: &SaveOffer, no_launch: bool) {
    let save = offer.info.as_ref().map(|i| LocalSave { path: i.path.clone(), slot: i.slot.clone() });
    let by_us = play::start_game(app, plan, &hl.own.packs, &mut hl.starts, save.as_ref(), no_launch);
    hl.game.begin(by_us);
}

/// Copies and hashes the offered save on a worker thread; `false` without a
/// save. With `settle` the file is first watched until it stands still.
fn spawn_snapshot<'scope>(
    scope: &'scope std::thread::Scope<'scope, '_>,
    offer: &mut SaveOffer,
    settle: Option<Duration>,
    tx: &Sender<Ev>,
) -> bool {
    let Some(job) = offer.begin() else { return false };
    // Copying and hashing a large save takes a while: not on the console thread.
    offer.busy = true;
    let tx = tx.clone();
    scope.spawn(move || {
        let _ = tx.send(Ev::Snapshot(job.run(settle, &mut pause).map_err(|e| format!("{e:#}"))));
    });
    true
}

/// Waits; returns early on Ctrl+C.
fn pause(time: Duration) {
    ui::sleep_unless_stopped(time);
}

enum UpdateResult {
    Done(String),
    Failed(String),
    Declined,
}

/// Finds the save to offer: an explicit slot (name or hex number), else the newest.
fn pick_save(app: &App, args: &HostArgs) -> Result<Option<SaveInfo>> {
    if args.no_save {
        return Ok(None);
    }
    let all = saves::list(&app.install);
    match &args.save {
        None => Ok(all.into_iter().next()),
        Some(wanted) => {
            let w = wanted.trim().to_lowercase();
            let w = w.strip_suffix(".save").unwrap_or(&w).to_string();
            let number = u32::from_str_radix(w.strip_prefix("slot_").unwrap_or(&w), 16).ok();
            let found = all.iter().find(|s| s.slot.to_lowercase() == w || Some(s.number) == number).cloned();
            found.map(Some).ok_or_else(|| {
                let known: Vec<String> = all.iter().take(10).map(|s| s.slot.clone()).collect();
                let known = if known.is_empty() { t!("none") } else { known.join(", ") };
                anyhow!(t!("The save “{wanted}” was not found. There are: {known}", wanted, known))
            })
        }
    }
}

/// Keeps a stable copy of the offered save, so its hash does not change under
/// a running transfer when the game writes the original.
struct SaveOffer {
    info: Option<SaveInfo>,
    /// Notices new states of the original. Its base is the state handed out.
    watch: Option<SaveWatch>,
    work: PathBuf,
    generation: u32,
    /// A snapshot is being made on a worker thread.
    busy: bool,
}

/// One copy to make; runs anywhere (it is slow: the whole save is read once).
struct SnapshotJob {
    source: PathBuf,
    slot: String,
    dir: PathBuf,
    generation: u32,
}

struct Snapshot {
    meta: FileMeta,
    /// The name the game shows for it; may be empty.
    name: String,
    copy: PathBuf,
    generation: u32,
}

impl SaveOffer {
    /// Notes that `offered` is the state handed out now. After a copy that
    /// failed this is the old one, so the new state is noticed again.
    fn watch_from(&mut self, offered: SaveRef) {
        let Some(info) = &self.info else { return };
        match &mut self.watch {
            Some(watch) => watch.set_base(offered),
            None => self.watch = Some(SaveWatch::new(&info.path, offered)),
        }
    }

    /// Prepares the next snapshot (cheap). `None` without a save to offer.
    fn begin(&mut self) -> Option<SnapshotJob> {
        let info = self.info.as_ref()?;
        self.generation += 1;
        Some(SnapshotJob {
            source: info.path.clone(),
            slot: info.slot.clone(),
            dir: self.work.join(format!("save-{}", self.generation)),
            generation: self.generation,
        })
    }

    /// Makes `snapshot` the save that is handed out; the one before is removed.
    fn publish(&self, snapshot: &Snapshot, files: &HostFiles) {
        files.set_save(Some(snapshot.copy.clone()));
        self.drop_older(snapshot);
    }

    fn drop_older(&self, snapshot: &Snapshot) {
        if snapshot.generation > 1 {
            let _ = std::fs::remove_dir_all(self.work.join(format!("save-{}", snapshot.generation - 1)));
        }
    }
}

impl SnapshotJob {
    /// Copies the save into the work folder and hashes the copy. With
    /// `settle` (the pause between two looks) it first waits until nobody
    /// writes the save any more: the game does so in several steps.
    fn run(self, settle: Option<Duration>, sleep: &mut dyn FnMut(Duration)) -> Result<Snapshot> {
        if let Some(interval) = settle {
            saves::wait_until_calm(&self.source, interval, sleep)?;
        }
        let made = self.copy_and_hash();
        if made.is_err() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
        let (copy, size, sha256) = made?;
        let meta = FileMeta { id: 0, what: FileKind::Save, name: format!("{}.save", self.slot), size, sha256 };
        let name = savename::display_name(&copy).unwrap_or_default();
        Ok(Snapshot { meta, name, copy, generation: self.generation })
    }

    fn copy_and_hash(&self) -> Result<(PathBuf, u64, String)> {
        std::fs::create_dir_all(&self.dir)
            .with_context(|| t!("Folder {path} could not be created", path = self.dir.display()))?;
        let copy = self.dir.join(format!("{}.save", self.slot));
        let size = while_unchanged(&self.source, || {
            std::fs::copy(&self.source, &copy)
                .with_context(|| t!("Save {path} could not be read", path = self.source.display()))
        })?;
        // Hash the copy, not the original: the game may write the original again.
        let sha256 = auth::sha256_reader(std::fs::File::open(&copy)?)
            .with_context(|| t!("{path} could not be read", path = copy.display()))?;
        Ok((copy, size, sha256))
    }
}

/// Runs `work` on the file at `path` and fails if its size or modification
/// time changed meanwhile: the game writes a save in several steps, and a
/// copy taken in between would be broken.
fn while_unchanged<T>(path: &Path, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let stamp = || std::fs::metadata(path).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
    let before = stamp();
    let out = work()?;
    if before.is_none() || stamp() != before {
        bail!(t!("The save {path} is being written right now. Please try again in a moment.", path = path.display()));
    }
    Ok(out)
}

/// What to do with a "the host must update its game" request.
#[derive(Debug, PartialEq, Eq)]
enum UpdateRequest {
    /// Not a version, not newer than ours, or not plausible: nothing to do.
    Ignore,
    /// This version was already asked for in this run (done, failed or declined).
    AlreadyHandled,
    Start,
}

/// Decides about an update request. `peer_version` is the game version from
/// the peer's own (room code authenticated) identity - never free text.
/// Each distinct version is acted on at most once per run.
fn judge_update_request(have: &str, peer_version: &str, handled: &HashSet<String>) -> UpdateRequest {
    let want = peer_version.trim();
    let parts: Vec<&str> = want.split('.').collect();
    let well_formed = (2..=6).contains(&parts.len())
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 6 && p.chars().all(|c| c.is_ascii_digit()));
    // A real Sims 4 build of the same generation (1.x): same first number as ours.
    let plausible = well_formed && have.split('.').next() == Some(parts[0]);
    if !plausible || cmp_versions(have, want) != Ordering::Less {
        return UpdateRequest::Ignore;
    }
    if handled.contains(want) {
        UpdateRequest::AlreadyHandled
    } else {
        UpdateRequest::Start
    }
}

/// Asks a yes/no question on the console (the console loop owns the input
/// and hands the next line back). Ctrl+C or closed input count as "no".
fn ask_on_console(tx: &Sender<Ev>, question: String) -> bool {
    let (answer_tx, answer_rx) = channel();
    if tx.send(Ev::Ask(question, answer_tx)).is_err() {
        return false;
    }
    loop {
        match answer_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(answer) => return answer,
            Err(RecvTimeoutError::Timeout) if !ui::stopped() => {}
            Err(_) => return false,
        }
    }
}

/// Network -> mod. Runs on its own thread and does no console or file work,
/// so game frames keep flowing whatever the console loop is busy with. Peer
/// changes are told to the mod here as well (in order with the frames around
/// them); every non-game event is then handed on for display.
fn relay_from_network(rx: Receiver<HostEvent>, host: &Host, bridge: &Bridge, save_slot: &str, tx: Sender<Ev>, stop: &AtomicBool) {
    let mut told: Option<Session> = None;
    let mut tell_mod = || {
        let session = session_for_mod(host, save_slot);
        if told.as_ref() != Some(&session) {
            bridge.set_session(session.clone());
            told = Some(session);
        }
    };
    while !stop.load(std::sync::atomic::Ordering::SeqCst) {
        let ev = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(ev) => ev,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match ev {
            HostEvent::Game(msg) => {
                bridge.deliver(msg);
                continue;
            }
            HostEvent::Joined(ref peer) => {
                tell_mod();
                bridge.peer_event(PeerEvent { change: PeerChange::Joined, peer: peer.clone() });
            }
            HostEvent::Left(ref peer) => {
                tell_mod();
                bridge.peer_event(PeerEvent { change: PeerChange::Left, peer: peer.clone() });
            }
            // Whom the game waits for follows the lobby.
            HostEvent::Lobby(_) => tell_mod(),
            _ => {}
        }
        if tx.send(Ev::Host(ev)).is_err() {
            break;
        }
    }
}

/// Mod -> network, the other direction of [`relay_from_network`].
fn relay_from_mod(rx: Receiver<ModEvent>, host: &Host, tx: Sender<Ev>, stop: &AtomicBool) {
    while !stop.load(std::sync::atomic::Ordering::SeqCst) {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(ModEvent::Game(msg)) => host.send_game(msg),
            Ok(other) => {
                if tx.send(Ev::Mod(other)).is_err() {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Whether the host answers the search in the LAN. Not when it listens on
/// loopback only: nobody else could join, and the search's wider socket would
/// only bring up the firewall prompt.
fn wants_discovery(args: &HostArgs, sandbox: bool) -> bool {
    let loopback_only = !args.bind.is_empty() && args.bind.iter().all(|ip| ip.is_loopback());
    !(args.no_discovery || sandbox || loopback_only)
}

fn bind_addresses(args: &HostArgs, port: u16, sandbox: bool) -> Result<Vec<SocketAddr>> {
    if sandbox && args.bind.is_empty() {
        // Tests never listen on real interfaces.
        return Ok(vec![SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), port)]);
    }
    if !args.bind.is_empty() {
        for ip in &args.bind {
            if !addr::is_allowed_peer(*ip) {
                bail!(t!("{ip} is not a private address (LAN or tunnel). Sims4Friends never listens on public addresses.", ip));
            }
        }
        return Ok(args.bind.iter().map(|ip| SocketAddr::new(*ip, port)).collect());
    }
    let mut out: Vec<SocketAddr> = addr::list_interfaces()
        .into_iter()
        .filter(|i| matches!(i.kind, IfaceKind::Lan | IfaceKind::Tunnel) && i.ip.is_ipv4())
        .map(|i| SocketAddr::new(i.ip, port))
        .collect();
    out.sort();
    out.dedup();
    if out.is_empty() {
        bail!(t!(
            "No LAN or tunnel address was found. Is the network or WireGuard connected? (You can set an address with --bind <IP>.)"
        ));
    }
    Ok(out)
}

/// The addresses to pass on, best first: the real network, then the rest,
/// then tunnels. Those only virtual machines on this computer can reach are
/// left out unless there are no others.
fn addresses_to_show(addrs: &[SocketAddr], ifaces: &[Iface]) -> Vec<(SocketAddr, IfaceKind, String)> {
    let mut out: Vec<(u8, SocketAddr, IfaceKind, String)> = addrs
        .iter()
        .map(|a| {
            let iface = ifaces.iter().find(|i| addr::canonical(i.ip) == addr::canonical(a.ip()));
            let kind = iface.map_or_else(|| addr::classify("", a.ip(), 24), |i| i.kind);
            let rank = match kind {
                _ if iface.is_some_and(|i| i.internal) => 4,
                IfaceKind::Lan if iface.is_some_and(|i| i.gateway) => 0,
                IfaceKind::Lan => 1,
                IfaceKind::Tunnel => 2,
                _ => 3,
            };
            (rank, *a, kind, iface.map_or("?".to_string(), |i| i.name.clone()))
        })
        .collect();
    out.sort_by_key(|(rank, a, ..)| (*rank, *a));
    if out.iter().any(|(rank, ..)| *rank < 3) {
        out.retain(|(rank, ..)| *rank < 4);
    }
    out.into_iter().map(|(_, a, kind, name)| (a, kind, name)).collect()
}

/// Tells the window where the others can join.
fn show_addresses(addrs: &[SocketAddr]) {
    let addresses = addresses_to_show(addrs, &addr::list_interfaces())
        .into_iter()
        .map(|(a, kind, _)| {
            let shown = if a.port() == DEFAULT_PORT { a.ip().to_string() } else { a.to_string() };
            // Not translated: the window tells the kinds apart by these words.
            (if kind == IfaceKind::Tunnel { "WireGuard" } else { "LAN" }.to_string(), shown)
        })
        .collect();
    ui::emit(ui::Event::Hosting { addresses });
}

fn print_addresses(addrs: &[SocketAddr], code: &str) {
    if ui::in_window() {
        return show_addresses(addrs);
    }
    say("");
    let code = if code.is_empty() {
        say(t!("Whoever wants to join is shown here and let in with “admit” and their number."));
        String::new()
    } else {
        say(t!("Room code: {code}", code));
        format!(" --code {code}")
    };
    say(t!("Addresses for your players:"));
    let mut first_lan = None;
    let mut first_tunnel = None;
    for (a, kind, name) in addresses_to_show(addrs, &addr::list_interfaces()) {
        let hint = match kind {
            IfaceKind::Tunnel => {
                first_tunnel.get_or_insert(a);
                t!("Tunnel ({name}) – friends over WireGuard/VPN need this address", name)
            }
            IfaceKind::Lan => {
                first_lan.get_or_insert(a);
                t!("LAN ({name}) – for players in the same network", name)
            }
            IfaceKind::Loopback => t!("this computer only"),
            IfaceKind::Other => t!("unknown"),
        };
        say(format!("  {a:<24} {hint}"));
    }
    let target = |a: SocketAddr| if a.port() == DEFAULT_PORT { a.ip().to_string() } else { a.to_string() };
    match (first_lan, first_tunnel) {
        (Some(lan), Some(tunnel)) => {
            say(t!("Join in the LAN:       sims4friends join {address}{code}", address = target(lan), code = &code));
            say(t!("Join over WireGuard:   sims4friends join {address}{code}", address = target(tunnel), code = &code));
        }
        (lan, tunnel) => {
            if let Some(a) = tunnel.or(lan).or(addrs.first().copied()) {
                say(t!("Join with:  sims4friends join {address}{code}", address = target(a), code = &code));
            }
        }
    }
    say("");
}

/// What the host's mod has to know: the players, the save, and (locked
/// lobby) whom the game waits for.
fn session_for_mod(host: &Host, save_slot: &str) -> Session {
    let lobby = host.lobby();
    Session {
        role: Role::Host,
        peer_id: 0,
        peers: host.peers(),
        save_slot: save_slot.to_string(),
        locked: lobby.locked,
        expected: lobby::expected(&lobby),
        resume: false,
        left: lobby.players.iter().filter(|p| p.id != HOST_PEER && lobby::left_round(p)).map(|p| p.id).collect(),
    }
}

fn names(peers: &[PeerInfo]) -> String {
    peers.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
}

pub fn run(app: &App, args: HostArgs) -> Result<i32> {
    let name = clean_name(args.name.as_deref().unwrap_or(&default_name()));
    let code = args.code.clone().map(|c| c.trim().to_string()).unwrap_or_default();
    let port = args.port.unwrap_or(DEFAULT_PORT);
    say(t!("Sims4Friends {version} – hosting a session as “{name}”", version = env!("CARGO_PKG_VERSION"), name = &name));
    if let Some(warning) = Some(&code).filter(|c| !c.is_empty()).and_then(|c| room_code_warning(c)) {
        ui::console_only(warning);
    }

    // 1. Bridge first: the mod config needs its real port.
    let (bridge, mod_rx, mod_cfg) = app.start_bridge()?;

    // 2. Diagnose and fix, install the mod.
    let ctx = app.doctor_ctx(Role::Host, Some(mod_cfg.clone()));
    doctor_cmd::preflight(app, &ctx);
    app.ensure_mod(&mod_cfg)?;

    let identity = app.identity(&name);
    if identity.game_version.is_empty() {
        bail!(t!(
            "The game version could not be read ({path}). Please give the game folder with --game-dir.",
            path = app.install.game_dir.display()
        ));
    }
    say(t!("Game version {version} ({store})", version = &identity.game_version, store = app.platform_text()));

    // 3. Files to hand out.
    let work = app.work_dir()?;
    let files = Arc::new(HostFiles::new(app.install.clone(), app.exe.clone(), work.clone()));
    let mut offer = SaveOffer { info: pick_save(app, &args)?, watch: None, work: work.clone(), generation: 0, busy: false };
    let mut save_name = String::new();
    // Pause between two looks at a save that may be being written.
    let settle = if app.sandbox() { Duration::from_millis(200) } else { saves::STABLE_INTERVAL };
    // The first copy is made before anyone can connect; later ones on a worker thread.
    let save_meta = match offer.begin() {
        Some(job) => {
            let snapshot = job.run(Some(settle), &mut pause)?;
            offer.publish(&snapshot, &files);
            save_name = snapshot.name;
            Some(snapshot.meta)
        }
        None => None,
    };
    let save_slot = offer.info.as_ref().map(|s| s.slot.clone()).unwrap_or_default();
    match (&offer.info, &save_meta) {
        (Some(info), Some(meta)) => say(if save_name.is_empty() {
            t!(
                "Save for the players: {slot} ({size}). Please load exactly this save in the game.",
                slot = &info.slot,
                size = ui::size_text(meta.size)
            )
        } else {
            t!(
                "Save for the players: {slot} “{name}” ({size}). Please load exactly this save in the game.",
                slot = &info.slot,
                name = &save_name,
                size = ui::size_text(meta.size)
            )
        }),
        _ if args.no_save => say(t!("No save is offered (--no-save).")),
        _ => say(t!("No save was found; the players get none.")),
    }
    {
        // Hash the Mods folder in the background so the list is ready when asked for.
        let files = files.clone();
        std::thread::Builder::new().name("sims4friends-modlist".into()).spawn(move || {
            files.refresh_modlist();
        })?;
    }

    let mut player_logs = crate::sharelog::Keeper::default();
    let mut hl = HostLobby {
        own: OwnLine {
            packs: play::own_packs(app),
            save_sha256: save_meta.as_ref().map(|m| m.sha256.clone()).unwrap_or_default(),
            ..Default::default()
        },
        started: false,
        auto_locked: false,
        starts: Starts::load(app.sandbox()),
        game: GameWatch::default(),
        told: PackWarnings::default(),
        reload: None,
        in_world_seen: false,
        own_was_in_world: false,
        auto_started: false,
        still_running: Vec::new(),
    };
    // A new session is a new round, whatever an earlier one started.
    hl.starts.new_round();
    let first_lobby_save = save_meta.as_ref().map(|m| lobby_save(m, &save_slot, &save_name));
    if let Some(offered) = first_lobby_save.clone() {
        offer.watch_from(offered);
    }

    // 4. Listen.
    let (host, host_rx) = Host::start(HostConfig {
        bind: bind_addresses(&args, port, app.sandbox())?,
        room_code: code.clone(),
        identity,
        files: files.clone(),
        save: save_meta,
    })?;
    let addrs = host.local_addrs();
    host.set_host_report(hl.own.report());
    host.set_lobby_save(first_lobby_save);
    bridge.set_session(session_for_mod(&host, &save_slot));

    let announced_version = Arc::new(Mutex::new(app.game_version()));
    let _responder = if !wants_discovery(&args, app.sandbox()) {
        None
    } else {
        let (host2, name2, version2) = (host.clone(), name.clone(), announced_version.clone());
        let tcp_port = addrs.first().map(|a| a.port()).unwrap_or(port);
        match discovery::spawn_responder(move || Announce {
            name: name2.clone(),
            port: tcp_port,
            game_version: version2.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            players: host2.peers().len().min(255) as u8,
        }) {
            Ok(r) => Some(r),
            Err(e) => {
                say(t!("Note: the automatic search in the LAN is not available ({error}). Joining by IP still works.", error = format!("{e:#}")));
                None
            }
        }
    };

    print_addresses(&addrs, &code);
    say(t!("Ready. Up to {count} players can join. Quit with Ctrl+C.", count = MAX_CLIENTS));
    ui::console_only(t!("When everybody is ready: type “lock”, then “start” – Sims4Friends then starts The Sims 4 for everybody."));
    ui::console_only(t!("“help” shows all commands."));

    // 5. Relay threads (game traffic) and the console loop (everything else).
    let (tx, rx) = channel::<Ev>();
    let relay_stop = AtomicBool::new(false);
    let mut updating = false;
    // Game versions an update was already asked for in this run.
    let mut update_handled: HashSet<String> = HashSet::new();
    std::thread::scope(|scope| {
        {
            let (tx, host, bridge, save_slot, stop) = (tx.clone(), &host, &bridge, save_slot.as_str(), &relay_stop);
            scope.spawn(move || relay_from_network(host_rx, host, bridge, save_slot, tx, stop));
        }
        {
            let (tx, host, stop) = (tx.clone(), &host, &relay_stop);
            scope.spawn(move || relay_from_mod(mod_rx, host, tx, stop));
        }
        {
            // Console input: lobby commands and answers to questions.
            let (tx, stop) = (tx.clone(), &relay_stop);
            scope.spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    match ui::next_line(Duration::from_millis(200)) {
                        ui::Line::Text(line) => {
                            if tx.send(Ev::Line(line)).is_err() {
                                break;
                            }
                        }
                        ui::Line::Nothing => {}
                        ui::Line::Closed => {
                            let _ = tx.send(Ev::InputClosed);
                            break;
                        }
                    }
                }
            });
        }
        let mut last_save_check = Instant::now();
        let mut last_game_check = Instant::now();
        // The open console question and where its answer goes.
        let mut question: Option<(String, Sender<bool>)> = None;
        let mut input_closed = false;
        // Players waiting to be let in: number, name.
        let mut knocks: Vec<(u64, String)> = Vec::new();
        let mut knock_notice: Option<Instant> = None;
        // `speichern` asked for the snapshot that is being made.
        let mut save_forced = false;
        while !ui::stopped() {
            let ev = match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(ev) => Some(ev),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            match ev {
                Some(Ev::Host(HostEvent::Knock { id, name, addr })) => {
                    if input_closed {
                        host.answer_knock(id, false);
                        say(t!("{name} ({address}) wants to join, but nobody here can answer.", name = &name, address = addr.ip()));
                    } else {
                        say(t!("{name} ({address}) wants to join.", name = &name, address = addr.ip()));
                        ui::console_only(t!("  Type “admit {id}” or “refuse {id}”.", id));
                        ui::emit(ui::Event::Knock { id, name: name.clone(), address: addr.ip().to_string() });
                        // Not more often, whoever keeps knocking.
                        if knock_notice.is_none_or(|t: Instant| t.elapsed() >= Duration::from_secs(20)) {
                            knock_notice = Some(Instant::now());
                            bridge.notice(&t!("{name} wants to join. You can admit them in the window of Sims4Friends.", name = &name));
                        }
                        knocks.push((id, name));
                    }
                }
                Some(Ev::Host(HostEvent::KnockOver { id })) => {
                    knocks.retain(|(n, _)| *n != id);
                    ui::emit(ui::Event::KnockOver(id));
                }
                // The mod was already told by the relay thread.
                Some(Ev::Host(HostEvent::Joined(peer))) => {
                    let peers = host.peers();
                    say(t!("+ {name} joined (player {id}). Now here: {names}", name = &peer.name, id = peer.id, names = names(&peers)));
                }
                Some(Ev::Host(HostEvent::Left(peer))) => {
                    let peers = host.peers();
                    say(t!("- {name} left the session. Still here: {names}", name = &peer.name, names = names(&peers)));
                }
                Some(Ev::Host(HostEvent::Status { peer_name, game_version, status })) => match status.state {
                    StatusState::HostMustUpdateGame => {
                        let want = game_version.trim().to_string();
                        let have = app.game_version();
                        match judge_update_request(&have, &want, &update_handled) {
                            UpdateRequest::Ignore => {
                                log::debug!("ignoring HostMustUpdateGame from {peer_name}: {want:?} vs {have}");
                                // Our files may already be newer than what we announced.
                                host.set_identity(app.identity(&name));
                            }
                            UpdateRequest::AlreadyHandled => {
                                log::debug!("HostMustUpdateGame from {peer_name} for {want}: already handled in this run")
                            }
                            UpdateRequest::Start if updating => {}
                            UpdateRequest::Start => {
                                updating = true;
                                update_handled.insert(want.clone());
                                say(t!(
                                    "! {peer_name} has the newer game version {want}, you have {have}. To play together your \
                                     game has to be updated; {peer_name} waits meanwhile.",
                                    peer_name = &peer_name,
                                    want = &want,
                                    have = &have
                                ));
                                let tx = tx.clone();
                                let host = &host;
                                scope.spawn(move || {
                                    // Starting the store (Steam verifies all game files) is the
                                    // player's decision whenever someone is there to ask.
                                    let go = if ui::in_window() {
                                        ui::confirm_game_update(&have, &want, app.platform_text())
                                    } else {
                                        !ui::stdin_is_terminal()
                                            || ask_on_console(
                                            &tx,
                                            t!(
                                                "  Start the update to version {want} through {store} now? (The game has to be closed for it.)",
                                                want = &want,
                                                store = app.platform_text()
                                            ),
                                        )
                                    };
                                    let result = if !go {
                                        UpdateResult::Declined
                                    } else {
                                        say(t!("  Starting the update now."));
                                        host.notice(&wire!("The host is updating their game to version {want}. Please wait.", want = &want));
                                        match app.update_game(&want) {
                                            Ok(version) => UpdateResult::Done(version),
                                            Err(e) => UpdateResult::Failed(format!("{e:#}")),
                                        }
                                    };
                                    let _ = tx.send(Ev::Updated(result));
                                });
                            }
                        }
                    }
                    StatusState::UpdatingGame => say(t!("  {peer_name} is updating their game and joins after that.", peer_name = &peer_name)),
                    StatusState::UpdatingLauncher => {
                        say(t!("  {peer_name} is fetching your Sims4Friends version and reconnects in a moment.", peer_name = &peer_name))
                    }
                    StatusState::Syncing => say(t!("  {peer_name} is loading save/mods.", peer_name = &peer_name)),
                    StatusState::Info => {
                        if !status.detail.trim().is_empty() {
                            say(format!("  {peer_name}: {}", received(status.detail.trim())))
                        }
                    }
                },
                Some(Ev::Host(HostEvent::Log { peer_name, text })) => player_logs.add(&peer_name, &text, app.sandbox()),
                // Game frames are relayed directly and never arrive here.
                Some(Ev::Host(HostEvent::Game(_))) | Some(Ev::Mod(ModEvent::Game(_))) => {}
                Some(Ev::Host(HostEvent::Rejected { addr, reason })) => {
                    say(t!("  Connection from {address} refused: {reason}", address = addr.ip(), reason = received(&reason)))
                }
                Some(Ev::Host(HostEvent::Lobby(l))) => {
                    for line in lobby::render(&l, HOST_PEER) {
                        ui::console_only(line);
                    }
                    ui::emit(ui::Event::Lobby { lobby: l, me: HOST_PEER });
                    if let Some(n) = args.auto_lock {
                        // What counts is the lobby now, not when this event was sent.
                        if !hl.auto_locked && !host.is_locked() && lobby::ready_clients(&host.lobby()) >= n as usize {
                            hl.auto_locked = lock_lobby(&host, Some(n));
                        }
                    }
                    if args.auto_start && !hl.auto_started && host.is_locked() && !hl.started {
                        hl.auto_started = true;
                        start_round(app, &host, &mut hl, &offer, args.no_launch);
                    }
                }
                Some(Ev::Mod(ModEvent::Connected(hello))) => {
                    say(t!("The mod in the game is connected (version {version}).", version = &hello.mod_version));
                    hl.own.mod_connected = true;
                    hl.starts.observe(true);
                    autoload::connected(&bridge);
                    host.set_host_report(hl.own.report());
                }
                Some(Ev::Mod(ModEvent::State(state))) => {
                    log::debug!("mod state: in world {}, slot {:?}, packs {:?}", state.in_world, state.slot_name, state.packs);
                    hl.own.in_world = state.in_world;
                    hl.own_was_in_world |= state.in_world && hl.started;
                    hl.own.left_world = state.left_world && hl.own_was_in_world;
                    hl.own.travelling = state.travelling;
                    autoload::reported(&state);
                    play::failed_mods(&mut hl.own.failed_mods, state.failed_mods);
                    if let Some(reported) = state.packs {
                        if let Some(text) = play::packs_reported(app, &mut hl.own.packs, &mut hl.starts, &reported, &mut hl.told) {
                            bridge.notice(&text);
                        }
                        let l = host.lobby();
                        let plan = l.packs.as_ref().filter(|_| l.locked);
                        if let Some(text) = play::warn_about_packs(app, plan, &reported, &mut hl.told) {
                            bridge.notice(&text);
                        }
                    }
                    host.set_host_report(hl.own.report());
                }
                Some(Ev::Mod(ModEvent::Disconnected)) => {
                    say(t!("The mod in the game is not connected any more (game closed?)."));
                    hl.own.mod_connected = false;
                    hl.own.in_world = false;
                    hl.own.travelling = false;
                    hl.told = PackWarnings::default();
                    host.set_host_report(hl.own.report());
                }
                Some(Ev::Line(line)) => {
                    let reply = if question.is_some() { parse_reply(&line) } else { Reply::Command };
                    match reply {
                        Reply::Answer(yes) => {
                            if let Some((_, answer)) = question.take() {
                                let _ = answer.send(yes);
                            }
                        }
                        Reply::Again => {}
                        Reply::Command => match parse_command(&line) {
                            Command::Lock => {
                                // From now on the host decides, not `--auto-lock`.
                                hl.auto_locked |= lock_lobby(&host, None);
                            }
                            Command::Unlock => {
                                if host.is_locked() {
                                    host.unlock();
                                    hl.auto_locked = true;
                                    hl.started = false;
                                    hl.own.started = false;
                                    hl.starts.new_round();
                                    hl.game.begin(false);
                                    hl.own.no_game = false;
                                    hl.own.game_closed = false;
                                    hl.own.left_world = false;
                                    hl.in_world_seen = false;
                                    hl.own_was_in_world = false;
                                    set_reload(&mut hl, &host, None);
                                    host.set_host_report(hl.own.report());
                                    say(t!("The lobby is open again: new players can join, the packs are matched anew."));
                                } else {
                                    say(t!("The lobby is not locked."));
                                }
                            }
                            Command::Start => start_round(app, &host, &mut hl, &offer, args.no_launch),
                            Command::Again if hl.own_was_in_world => say(t!(
                                "In the middle of the round a restart loads the old state. As soon as everybody has closed the game, \
                                 the newest save is handed out; then “start” goes on."
                            )),
                            Command::Again if hl.game.missing() => {
                                hl.starts.new_round();
                                start_here(app, host.lobby().packs.as_ref(), &mut hl, &offer, args.no_launch);
                                hl.own.no_game = false;
                                hl.own.game_closed = false;
                                hl.own.left_world = false;
                                host.set_host_report(hl.own.report());
                            }
                            Command::Again => say(t!("The game is running already or being started.")),
                            Command::Save => {
                                if offer.busy {
                                    say(t!("The save is being read in already."));
                                } else if spawn_snapshot(scope, &mut offer, Some(settle), &tx) {
                                    save_forced = true;
                                    say(t!("Reading in the save again …"));
                                } else {
                                    say(t!("No save is offered (--no-save or none found)."));
                                }
                            }
                            Command::Show => {
                                for line in lobby::render(&host.lobby(), HOST_PEER) {
                                    say(line);
                                }
                            }
                            Command::Admit { yes, id } => {
                                let chosen = knocks.iter().position(|(n, _)| id == Some(*n));
                                match chosen.map(|n| knocks.remove(n)) {
                                    Some((id, name)) if host.answer_knock(id, yes) => {
                                        say(if yes { t!("{name} was admitted.", name) } else { t!("{name} was turned away.", name) })
                                    }
                                    _ if knocks.is_empty() => say(t!("Nobody is waiting for an answer.")),
                                    _ => {
                                        say(t!("Please type it with the number, e.g. “admit 1”. Waiting:"));
                                        knocks.iter().for_each(|(id, name)| say(format!("  {id}  {name}")));
                                    }
                                }
                            }
                            Command::Help => command_help().iter().for_each(say),
                            Command::Nothing => {}
                            Command::Unknown(word) => {
                                say(t!("Unknown command “{word}”.", word));
                                command_help().iter().for_each(say);
                            }
                        },
                    }
                    if let Some((text, _)) = &question {
                        say(format!("{text} {}", t!("(y/n)")));
                    }
                }
                Some(Ev::InputClosed) => {
                    input_closed = true;
                    for (id, _) in knocks.drain(..) {
                        host.answer_knock(id, false);
                    }
                    if let Some((_, answer)) = question.take() {
                        let _ = answer.send(false);
                    }
                }
                Some(Ev::Ask(text, answer)) => {
                    if input_closed {
                        let _ = answer.send(false);
                    } else {
                        say(format!("{text} {}", t!("(y/n)")));
                        question = Some((text, answer));
                    }
                }
                Some(Ev::Updated(result)) => {
                    updating = false;
                    // Whatever happened, the files may have changed.
                    host.set_identity(app.identity(&name));
                    let again = t!(
                        "Sims4Friends starts no further update for this version in this run; after an update by hand \
                         (Steam or EA App) joining goes on by itself."
                    );
                    match result {
                        UpdateResult::Done(version) => {
                            *announced_version.lock().unwrap_or_else(|e| e.into_inner()) = version.clone();
                            say(t!("Your game is on version {version} now. Waiting players join automatically.", version = &version));
                            host.notice(&wire!("The host has game version {version} now.", version = &version));
                        }
                        UpdateResult::Failed(e) => say(t!("! The game update did not work: {error}\n  {again}", error = e, again)),
                        UpdateResult::Declined => say(t!("  No update was started. {again}", again)),
                    }
                }
                Some(Ev::Snapshot(result)) => {
                    offer.busy = false;
                    let forced = std::mem::take(&mut save_forced);
                    match result {
                        Ok(snapshot) => {
                            log::debug!("new save snapshot {}", snapshot.meta.sha256);
                            if hl.reload == Some(Reload::Snapshot) {
                                set_reload(&mut hl, &host, Some(Reload::Fetch));
                            }
                            let changed = snapshot.meta.sha256 != hl.own.save_sha256;
                            // The file first, then its description: whoever sees the
                            // new hash can fetch the matching file.
                            offer.publish(&snapshot, &files);
                            host.set_save(Some(snapshot.meta.clone()));
                            let offered = lobby_save(&snapshot.meta, &save_slot, &snapshot.name);
                            host.set_lobby_save(Some(offered.clone()));
                            offer.watch_from(offered);
                            if changed {
                                hl.own.save_sha256 = snapshot.meta.sha256.clone();
                                host.set_host_report(hl.own.report());
                                say(t!(
                                    "New state of the save {slot} ({size}) – the players fetch it automatically.",
                                    slot = &save_slot,
                                    size = ui::size_text(snapshot.meta.size)
                                ));
                            } else if forced {
                                // Whoever could not fetch it tries again.
                                host.repeat_lobby();
                                say(t!("The save is unchanged; there is nothing new to hand out."));
                            }
                        }
                        Err(e) => {
                            if hl.reload == Some(Reload::Snapshot) {
                                // Without a newer save the old one goes out again.
                                set_reload(&mut hl, &host, Some(Reload::Fetch));
                                say(t!("! The save could not be read in again ({error}); the last state stays.", error = &e));
                            }
                            if let Some(offered) = host.lobby().save {
                                offer.watch_from(offered);
                            }
                            if forced {
                                say(t!("! The save could not be read in again: {error}", error = &e));
                            } else {
                                log::debug!("save snapshot failed, will be tried again: {e}");
                            }
                        }
                    }
                }
                None => {}
            }
            if last_save_check.elapsed() >= Duration::from_secs(if app.sandbox() { 1 } else { 5 }) {
                last_save_check = Instant::now();
                // The watch has seen the file standing still already.
                if !offer.busy && offer.watch.as_mut().and_then(SaveWatch::poll).is_some() {
                    spawn_snapshot(scope, &mut offer, None, &tx);
                }
            }
            if last_game_check.elapsed() >= play::game_check_interval(app) {
                last_game_check = Instant::now();
                let running = hl.own.mod_connected || app.system.game_running();
                hl.starts.observe(running);
                hl.game.look(app, running);
                let closed = hl.game.missing() && hl.own_was_in_world;
                if std::mem::replace(&mut hl.own.no_game, hl.game.missing()) != hl.own.no_game
                    || std::mem::replace(&mut hl.own.game_closed, closed) != closed
                {
                    host.set_host_report(hl.own.report());
                }
                let lobby_now = host.lobby();
                hl.in_world_seen |= hl.started
                    && (hl.own.in_world || lobby_now.players.iter().any(|p| p.state == PlayerState::InWorld));
                if hl.reload == Some(Reload::Quit) {
                    let mut still = games_running(&lobby_now);
                    if running {
                        still.insert(0, t!("host"));
                    }
                    if still != hl.still_running && !still.is_empty() {
                        say(t!("Loading anew: the game is still running for {names}.", names = still.join(", ")));
                    }
                    hl.still_running = still;
                }
                match hl.reload {
                    None => {
                        if let Some(who) = left_mid_round(&hl, &lobby_now, running) {
                            set_reload(&mut hl, &host, Some(Reload::Quit));
                            host.notice(&wire!(
                                "{who} left the round. To load anew together, please close the game without saving; \
                                 then the newest state is handed out.",
                                who = &who
                            ));
                            let who = received(&who);
                            if running {
                                bridge.notice(&t!(
                                    "{who} left the round. To load anew together, please save and close the game.",
                                    who = &who
                                ));
                            }
                            say(t!(
                                "{who} left the round. Loading anew: please save in the game and close it. As soon as the game \
                                 is closed for everybody, the save is handed out again; then “start” goes on. \
                                 (Whoever cannot close their game: “unlock”, “lock”, “start”.)",
                                who = &who
                            ));
                        }
                    }
                    Some(Reload::Quit) if !running && games_running(&lobby_now).is_empty() && !offer.busy => {
                        if offer.info.is_none() {
                            end_round(&host, &mut hl);
                        } else if spawn_snapshot(scope, &mut offer, Some(settle), &tx) {
                            set_reload(&mut hl, &host, Some(Reload::Snapshot));
                            say(t!("Loading anew: the game is closed for everybody, reading in the save …"));
                        }
                    }
                    Some(Reload::Fetch) if save_missing(&lobby_now).is_empty() => end_round(&host, &mut hl),
                    _ => {}
                }
            }
        }
        // Leaving the scope waits for the workers; they watch these flags.
        ui::request_stop();
        relay_stop.store(true, std::sync::atomic::Ordering::SeqCst);
    });

    say(t!("Ending the session …"));
    host.notice(&wire!("The host ended the session."));
    std::thread::sleep(Duration::from_millis(150));
    host.shutdown();
    shutdown_bridge(bridge);
    app.remove_work_dir();
    say(t!("Ended."));
    Ok(0)
}

/// Tells the mod that the session is over before the bridge goes away.
pub fn shutdown_bridge(bridge: Bridge) {
    bridge.set_session(Session { role: Role::Idle, peer_id: 0, peers: Vec::new(), save_slot: String::new(), ..Default::default() });
    std::thread::sleep(Duration::from_millis(100));
    drop(bridge);
}

/// Moves everything from `rx` into the merged channel until either side closes.
pub fn forward<T: Send + 'static, E: Send + 'static>(
    rx: std::sync::mpsc::Receiver<T>,
    tx: Sender<E>,
    wrap: impl Fn(T) -> E + Send + 'static,
) {
    let _ = std::thread::Builder::new().name("sims4friends-events".into()).spawn(move || {
        for item in rx {
            if tx.send(wrap(item)).is_err() {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn a_host_on_loopback_only_does_not_answer_the_search() {
        let with = |bind: &[&str]| HostArgs { bind: bind.iter().map(|ip| ip.parse().unwrap()).collect(), ..HostArgs::default() };
        assert!(wants_discovery(&with(&[]), false));
        assert!(wants_discovery(&with(&["192.168.1.5"]), false));
        assert!(wants_discovery(&with(&["127.0.0.1", "192.168.1.5"]), false));
        assert!(!wants_discovery(&with(&["127.0.0.1"]), false));
        assert!(!wants_discovery(&with(&["127.0.0.1", "::1"]), false));
        assert!(!wants_discovery(&with(&[]), true));
        assert!(!wants_discovery(&HostArgs { no_discovery: true, ..HostArgs::default() }, false));
    }

    #[test]
    fn the_real_network_comes_first_and_virtual_ones_are_left_out() {
        let iface = |name: &str, ip: &str, kind, gateway, internal| Iface {
            name: name.into(),
            ip: ip.parse().unwrap(),
            kind,
            prefix: 24,
            broadcast: None,
            gateway,
            internal,
        };
        let ifaces = [
            iface("WG", "10.8.0.4", IfaceKind::Tunnel, false, false),
            iface("vEthernet (WSL)", "172.28.64.1", IfaceKind::Lan, false, true),
            iface("Ethernet 2", "192.168.10.5", IfaceKind::Lan, false, false),
            iface("Ethernet", "192.168.1.22", IfaceKind::Lan, true, false),
        ];
        let addrs = |ifaces: &[Iface]| ifaces.iter().map(|i| SocketAddr::new(i.ip, DEFAULT_PORT)).collect::<Vec<_>>();
        let shown = |ifaces: &[Iface]| {
            addresses_to_show(&addrs(ifaces), ifaces).into_iter().map(|(a, ..)| a.ip().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(shown(&ifaces), ["192.168.1.22", "192.168.10.5", "10.8.0.4"]);
        assert_eq!(shown(&ifaces[1..2]), ["172.28.64.1"], "better than none");
    }

    /// The wanted version comes from the peer's identity; implausible values
    /// and repeats never start the store.
    #[test]
    fn update_requests_are_checked_and_acted_on_once_per_version() {
        let mut handled = HashSet::new();
        let have = "1.129.10.1030";
        assert_eq!(judge_update_request(have, "1.130.84.1020", &handled), UpdateRequest::Start);
        for bogus in [
            "", "1", "abc", "1.130.x", "1.130.84.1020; rm", "1..2", "9999999.1.1.1", "1.2.3.4.5.6.7",
            // Not newer.
            "1.129.10.1030", "1.100.0.0",
            // Another product generation than the installed one: not a Sims 4 build number.
            "2.0.0.0", "999.999.0.0",
        ] {
            assert_eq!(judge_update_request(have, bogus, &handled), UpdateRequest::Ignore, "{bogus:?}");
        }
        handled.insert("1.130.84.1020".to_string());
        // The client repeats its request every few seconds, also after a failed or declined update.
        assert_eq!(judge_update_request(have, "1.130.84.1020", &handled), UpdateRequest::AlreadyHandled);
        assert_eq!(judge_update_request(have, " 1.130.84.1020 ", &handled), UpdateRequest::AlreadyHandled);
        // A different (still newer) version is a new decision.
        assert_eq!(judge_update_request(have, "1.131.0.0", &handled), UpdateRequest::Start);
    }

    #[test]
    fn a_save_written_during_the_copy_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("Slot_00000001.save");
        std::fs::write(&file, b"first half").unwrap();
        assert_eq!(while_unchanged(&file, || Ok(7)).unwrap(), 7);
        let err = while_unchanged(&file, || {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(&file)?.write_all(b", second half")?;
            Ok(())
        })
        .unwrap_err();
        assert!(format!("{err:#}").contains("is being written"), "{err:#}");
        assert!(while_unchanged(&tmp.path().join("missing.save"), || Ok(())).is_err());
    }

    #[test]
    fn only_yes_and_no_answer_a_question() {
        for line in ["j", " JA ", "y", "yes"] {
            assert_eq!(parse_reply(line), Reply::Answer(true), "{line:?}");
        }
        for line in ["n", "Nein", " no "] {
            assert_eq!(parse_reply(line), Reply::Answer(false), "{line:?}");
        }
        for line in ["", "  "] {
            assert_eq!(parse_reply(line), Reply::Again, "{line:?}");
        }
        for line in ["lock", "sperren", "start", "speichern", "maybe"] {
            assert_eq!(parse_reply(line), Reply::Command, "{line:?}");
        }
    }

    /// A player who has joined but not said which packs they have keeps the
    /// lobby open, for the typed command and for `--auto-lock`.
    #[test]
    fn the_lobby_is_not_locked_while_packs_are_unknown() {
        struct NoFiles;
        impl sims4friends_net::FileProvider for NoFiles {
            fn resolve(&self, _: FileKind, _: &str) -> Option<(PathBuf, String)> {
                None
            }
        }
        let identity = |name: &str| sims4friends_proto::Identity {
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
        };
        let (host, _events) = Host::start(HostConfig {
            bind: vec!["127.0.0.1:0".parse().unwrap()],
            room_code: "code".into(),
            identity: identity("Hosti"),
            files: Arc::new(NoFiles),
            save: None,
        })
        .unwrap();
        host.set_host_report(OwnLine::default().report());
        let pending = sims4friends_net::client::connect(sims4friends_net::client::ClientConfig {
            addr: host.local_addrs()[0],
            room_code: "code".into(),
            identity: identity("Anna"),
            connect_timeout: Duration::from_secs(5),
        }, &mut |_| true)
        .unwrap();
        let (anna, _anna_events) = pending.ready(identity("Anna")).unwrap();
        assert!(!lock_lobby(&host, None));
        assert!(!lock_lobby(&host, Some(1)));
        assert!(!host.is_locked());
        anna.report(OwnLine::default().report());
        let end = Instant::now() + Duration::from_secs(10);
        while !lock_lobby(&host, None) {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(host.is_locked());
        host.shutdown();
    }

    #[test]
    fn console_commands_in_english_and_german() {
        assert_eq!(parse_command("lock"), Command::Lock);
        assert_eq!(parse_command("unlock"), Command::Unlock);
        assert_eq!(parse_command("again"), Command::Again);
        assert_eq!(parse_command("save"), Command::Save);
        assert_eq!(parse_command("admit 3"), Command::Admit { yes: true, id: Some(3) });
        assert_eq!(parse_command("refuse 3"), Command::Admit { yes: false, id: Some(3) });
        assert_eq!(parse_command("ablehnen 4"), Command::Admit { yes: false, id: Some(4) });
        assert_eq!(parse_command("help"), Command::Help);
        assert_eq!(parse_command("sperren"), Command::Lock);
        assert_eq!(parse_command("  Sperren  "), Command::Lock);
        assert_eq!(parse_command("ENTSPERREN"), Command::Unlock);
        assert_eq!(parse_command("start"), Command::Start);
        assert_eq!(parse_command("speichern jetzt"), Command::Save);
        assert_eq!(parse_command("nochmal"), Command::Again);
        assert_eq!(parse_command("zulassen 2"), Command::Admit { yes: true, id: Some(2) });
        assert_eq!(parse_command("zulassen Finn"), Command::Admit { yes: true, id: None });
        assert_eq!(parse_command("lobby"), Command::Show);
        assert_eq!(parse_command("hilfe"), Command::Help);
        assert_eq!(parse_command("?"), Command::Help);
        assert_eq!(parse_command("   "), Command::Nothing);
        assert_eq!(parse_command("dance"), Command::Unknown("dance".into()));
        // Typed garbage is echoed as one short, clean line.
        let Command::Unknown(echo) = parse_command(&format!("x\u{1b}[2J{}", "y".repeat(500))) else { panic!() };
        assert!(!echo.chars().any(|c| c.is_control()) && echo.chars().count() <= 41, "{echo:?}");
    }

    #[test]
    fn save_snapshots_are_copied_and_hashed() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("Slot_0000000a.save");
        let data: Vec<u8> = (0..700_000u32).map(|n| (n * 31 % 251) as u8).collect();
        std::fs::write(&source, &data).unwrap();
        let info = SaveInfo {
            slot: "Slot_0000000a".into(),
            number: 10,
            path: source.clone(),
            size: data.len() as u64,
            modified: SystemTime::now(),
        };
        let mut offer = SaveOffer { info: Some(info), watch: None, work: tmp.path().join("work"), generation: 0, busy: false };
        let mut no_wait = |_| {};

        let first = offer.begin().unwrap().run(None, &mut no_wait).unwrap();
        assert_eq!((first.meta.size, first.meta.sha256.as_str()), (data.len() as u64, auth::sha256_hex(&data).as_str()));
        assert_eq!(first.meta.name, "Slot_0000000a.save");
        assert_eq!(std::fs::read(&first.copy).unwrap(), data);
        offer.drop_older(&first);
        let offered = lobby_save(&first.meta, "Slot_0000000a", &first.name);
        offer.watch_from(offered.clone());
        let changed = |offer: &mut SaveOffer| {
            let watch = offer.watch.as_mut().unwrap();
            watch.poll().or_else(|| watch.poll()).is_some()
        };
        assert!(!changed(&mut offer), "nothing changed since the snapshot");

        std::fs::write(&source, b"saved again").unwrap();
        assert!(changed(&mut offer));
        assert!(!changed(&mut offer), "reported once");
        offer.watch_from(offered);
        assert!(changed(&mut offer), "the copy failed: noticed again");
        let second = offer.begin().unwrap().run(None, &mut no_wait).unwrap();
        assert_eq!(second.meta.sha256, auth::sha256_hex(b"saved again"));
        offer.drop_older(&second);
        assert!(!first.copy.exists(), "the previous copy is removed");
        assert!(second.copy.is_file());

        // The game is between two writes: the copy waits for the rest.
        std::fs::write(&source, b"first half").unwrap();
        let mut looks = 0;
        let whole = offer
            .begin()
            .unwrap()
            .run(Some(Duration::from_secs(2)), &mut |_| {
                looks += 1;
                if looks == 1 {
                    std::fs::write(&source, b"first half, second half").unwrap();
                }
            })
            .unwrap();
        assert_eq!(whole.meta.sha256, auth::sha256_hex(b"first half, second half"));

        // A source that vanished leaves no half-made folder behind.
        std::fs::remove_file(&source).unwrap();
        let job = offer.begin();
        let dir = job.as_ref().unwrap().dir.clone();
        assert!(job.unwrap().run(None, &mut no_wait).is_err());
        assert!(!dir.exists());
    }
}

