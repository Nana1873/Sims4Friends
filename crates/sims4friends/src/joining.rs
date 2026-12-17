//! `sims4friends join`: connect to a host, fix what differs, play.

use crate::app::{clean_name, default_name, App, MOD_ARCHIVE};
use crate::autoload;
use crate::doctor_cmd;
use crate::files::mod_path_inside;
use crate::hosting::{forward, shutdown_bridge};
use crate::lobby::{self, OwnLine};
use crate::play::{self, GameWatch, PackWarnings};
use crate::starts::Starts;
use crate::ui::{self, say};
use anyhow::{anyhow, bail, Context, Result};
use sims4friends_doctor::util::{timestamp, with_suffix};
use sims4friends_doctor::{modinstall, modlist, saves, selfupdate, System};
use sims4friends_lang::{received, t, wire};
use sims4friends_net::client::{self, ClientConfig, ClientEvent, ConnectError, Pending};
use sims4friends_net::ipc::{Bridge, ModEvent};
use sims4friends_net::text::clean_text;
use sims4friends_proto::version::{self, Mismatch};
use sims4friends_proto::{
    auth, FileKind, FileMeta, Lobby, LobbyReport, LobbyStart, ModConfig, ModEntry, PackPlan, PeerChange, PeerInfo,
    RejectCode, Role, SaveRef, Session, Status, StatusState, DEFAULT_PORT,
};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct JoinArgs {
    pub addr: String,
    pub name: Option<String>,
    pub code: Option<String>,
    pub sync_mods: bool,
    /// Do not start the game on the host's start; tell the player instead.
    pub no_launch: bool,
}

/// Why an attempt to get into the session ended.
enum Stop {
    /// Give up, exit code 1.
    Fatal(String),
    /// Try again after a pause; the text tells the player why.
    Retry(String),
    /// The host has to update its game; keep asking every few seconds.
    WaitForHost,
    /// Ctrl+C.
    Quit,
}

enum Ev {
    Net(u64, ClientEvent),
    Mod(ModEvent),
    /// The host's save is in place (or not), for the session of that generation.
    Saved(u64, Result<Synced, String>),
    /// Whether the game has to wait for the mods that are being compared and
    /// copied (`--sync-mods`), for the session of that generation.
    Mods(u64, bool),
}

/// Lobby remark while the host's save is missing here (English, as sent).
// lang: "Save missing"
const SAVE_MISSING: &str = "Save missing";
/// Lobby remark while a newer save of the host could not be fetched.
// lang: "Save not up to date"
const SAVE_OUTDATED: &str = "Save not up to date";

/// The host's save as it is in place here.
#[derive(Debug, Clone)]
struct Synced {
    /// Slot name on this machine (chosen here, never taken from the network).
    slot: String,
    /// SHA-256 of what lies in `slot`.
    sha256: String,
    /// It was fetched while the game was running.
    under_running_game: bool,
}

/// How often the same save is fetched before giving up.
const SAVE_ATTEMPTS: u32 = 3;

/// Fetching the host's save on worker threads.
#[derive(Default)]
struct SaveSync {
    /// A fetch runs on a worker thread.
    running: bool,
    /// The save the host offers now.
    latest: Option<SaveRef>,
    /// Hash of the save last fetched or tried; the fields below belong to it.
    tried: String,
    failures: u32,
    /// Fetched, or given up on.
    settled: bool,
    /// Pause before the next attempt.
    not_before: Option<Instant>,
}

impl SaveSync {
    /// The host's current save if it still has to be fetched. `in_place` is
    /// the hash of the one that is here.
    fn wanted(&self, in_place: Option<&str>) -> Option<&SaveRef> {
        self.latest
            .as_ref()
            .filter(|w| !w.sha256.is_empty() && in_place != Some(w.sha256.as_str()) && !(self.settled && self.tried == w.sha256))
    }

    /// Starts an attempt to fetch `want`; `false` if it is not time yet.
    fn begin(&mut self, want: &SaveRef) -> bool {
        if self.running {
            return false;
        }
        if self.tried != want.sha256 {
            *self = SaveSync { latest: self.latest.take(), tried: want.sha256.clone(), ..SaveSync::default() };
        }
        if self.not_before.is_some_and(|t| Instant::now() < t) {
            return false;
        }
        self.running = true;
        true
    }

    /// The attempt ended. Returns whether it is repeated after `pause`.
    fn finished(&mut self, ok: bool, pause: Duration) -> bool {
        self.running = false;
        self.failures += u32::from(!ok);
        self.settled = ok || self.failures >= SAVE_ATTEMPTS;
        self.not_before = Some(Instant::now() + pause);
        !self.settled
    }

    /// The host offers the same save once more: try again if it is missing.
    fn offered_again(&mut self) {
        self.failures = 0;
        self.settled = false;
    }
}

/// The lobby's description of the save in a `Welcome`.
fn welcome_save(meta: &FileMeta) -> SaveRef {
    let slot = meta.name.strip_suffix(".save").unwrap_or(&meta.name).to_string();
    SaveRef { slot, name: String::new(), size: meta.size, sha256: meta.sha256.clone() }
}

/// Sends this player's lobby line unless it is what was sent last.
fn send_report(session: &client::Session, own: &OwnLine, last: &mut Option<LobbyReport>) {
    let report = own.report();
    if last.as_ref() != Some(&report) {
        session.report(report.clone());
        *last = Some(report);
    }
}

struct Joiner<'a> {
    app: &'a App,
    args: JoinArgs,
    name: String,
    /// The room code, or the pass the host gave us. Empty: the host is asked.
    code: String,
    /// `code` was given by the player.
    typed: bool,
    addr: SocketAddr,
    mod_cfg: ModConfig,
    /// `true` once a session was established in this run (errors are then retried).
    joined_before: bool,
    /// This launcher was just replaced to fit the host of this very session.
    just_updated: bool,
    told_host_to_update: bool,
    /// Set once the mod lists were compared successfully (not repeated on reconnect).
    mods_compared: Arc<std::sync::atomic::AtomicBool>,
    /// Saves already imported in this run: SHA-256 -> slot.
    imported: HashMap<String, String>,
    generation: u64,
    /// This player's lobby line.
    own: OwnLine,
    /// The host's save as it is in place here (current connection).
    save: Option<Synced>,
    /// SHA-256 of the save the player loads or was last told to load, as far as known.
    known_save: Option<String>,
    /// The game was started (or the player told to) for the current locked lobby.
    launched: bool,
    /// The start signal of this round, for starting the game once more.
    start: Option<LobbyStart>,
    /// The game reached the world since it was last started: when it is gone
    /// now, it was closed in the middle of the session.
    was_in_world: bool,
    /// Somebody closed the game mid-round: everybody closes it (`Lobby::reloading`).
    reloading: bool,
    /// The host's round runs (`Lobby::started`), as last seen.
    round_live: bool,
    /// The round ended after this game had been started: the next start
    /// waits until that game is fully closed.
    restart: bool,
    /// Told that the start waits for the game of the last round.
    start_held: bool,
    game: GameWatch,
    /// The last start of the game on this machine.
    starts: Starts,
    /// The pack plan while the lobby is locked.
    plan: Option<PackPlan>,
    /// What the player was told about the packs of the running game.
    told: PackWarnings,
    logs: crate::sharelog::Collector,
}

/// Like [`parse_addr`], but never looks up names (that can take seconds).
pub fn parse_ip(text: &str) -> Option<SocketAddr> {
    let t = text.trim();
    t.parse::<IpAddr>().ok().map(|ip| SocketAddr::new(ip, DEFAULT_PORT)).or_else(|| t.parse().ok())
}

/// Parses `ip`, `ip:port`, `[v6]:port` or a host name; the default port is added.
pub fn parse_addr(text: &str) -> Result<SocketAddr> {
    let t = text.trim();
    if let Ok(ip) = t.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, DEFAULT_PORT));
    }
    if let Ok(sa) = t.parse::<SocketAddr>() {
        return Ok(sa);
    }
    let with_port = if t.rsplit_once(':').map(|(_, p)| p.parse::<u16>().is_ok()).unwrap_or(false) {
        t.to_string()
    } else {
        format!("{t}:{DEFAULT_PORT}")
    };
    // Names (e.g. a PC name in the LAN) are resolved locally; public results are refused later.
    with_port
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .ok_or_else(|| anyhow!(t!("“{address}” is not a valid address. Expected is e.g. 192.168.1.20 or 10.8.0.4:27460.", address = t)))
}

fn mod_session(role: Role, peer_id: u16, peers: &[PeerInfo], save_slot: &str) -> Session {
    Session { role, peer_id, peers: peers.to_vec(), save_slot: save_slot.to_string(), ..Default::default() }
}

fn idle_session() -> Session {
    mod_session(Role::Idle, 0, &[], "")
}

/// Hands the pass of the running lobby to the launcher that replaces this one.
const ENV_PASS: &str = "SIMS4FRIENDS_PASS";
/// Its name up to version 0.4, whose launcher may have been replaced by this one.
const OLD_ENV_PASS: &str = "S4TOGETHER_PASS";

pub fn run(app: &App, args: JoinArgs) -> Result<i32> {
    let name = clean_name(args.name.as_deref().unwrap_or(&default_name()));
    let addr = parse_addr(&args.addr)?;
    if !sims4friends_net::addr::is_allowed_peer(addr.ip()) {
        bail!(t!(
            "{ip} is not a private address. Sims4Friends connects only in the LAN or through a tunnel like WireGuard \
             (there use the tunnel IP of the host, e.g. 10.x.x.x).",
            ip = addr.ip()
        ));
    }
    let code = match args.code.clone().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()) {
        Some(c) => c,
        // Left behind by the launcher that replaced itself with this one.
        None => std::env::var(ENV_PASS).or_else(|_| std::env::var(OLD_ENV_PASS)).ok().filter(|_| app.globals.updated_from.is_some()).unwrap_or_default(),
    };
    let typed = args.code.as_ref().is_some_and(|c| !c.trim().is_empty());
    say(t!("Sims4Friends {version} – joining as “{name}” at {address}", version = env!("CARGO_PKG_VERSION"), name = &name, address = addr));
    // In the window more sessions may follow; the update was for the first.
    static FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    let first = FIRST.swap(false, std::sync::atomic::Ordering::SeqCst);
    let just_updated = first && app.globals.updated_from.is_some();
    if let Some(old) = app.globals.updated_from.as_ref().filter(|_| just_updated) {
        say(t!("Sims4Friends was updated to the host's version and restarted."));
        log::debug!("updated from {old} to {}", app.app_sha256);
    }

    let (bridge, mod_rx, mod_cfg) = app.start_bridge()?;
    let ctx = app.doctor_ctx(Role::Client, Some(mod_cfg.clone()));
    doctor_cmd::preflight(app, &ctx);
    app.ensure_mod(&mod_cfg)?;

    let (tx, rx) = channel::<Ev>();
    forward(mod_rx, tx.clone(), Ev::Mod);

    let mut joiner = Joiner {
        app,
        args,
        name,
        code,
        typed,
        addr,
        mod_cfg,
        joined_before: false,
        just_updated,
        told_host_to_update: false,
        mods_compared: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        imported: HashMap::new(),
        generation: 0,
        own: OwnLine::default(),
        save: None,
        known_save: None,
        launched: false,
        start: None,
        was_in_world: false,
        reloading: false,
        round_live: false,
        restart: false,
        start_held: false,
        game: GameWatch::default(),
        starts: Starts::load(app.sandbox()),
        plan: None,
        told: PackWarnings::default(),
        logs: crate::sharelog::Collector::new(&app.install),
    };
    joiner.own.packs = play::own_packs(app);
    let mut bridge = Some(bridge);
    let mut failures = 0u32;
    let exit = loop {
        if ui::stopped() {
            break 0;
        }
        let result = joiner.attempt(&mut bridge, &tx, &rx);
        ui::emit(ui::Event::Disconnected);
        let pause = match result {
            Ok(()) => {
                failures = 0;
                say(t!("Connecting again in 2 seconds … (Quit with Ctrl+C)"));
                Duration::from_secs(2)
            }
            Err(Stop::Quit) => break 0,
            Err(Stop::Fatal(text)) => {
                ui::complain(t!("Error: {error}", error = text));
                break 1;
            }
            Err(Stop::WaitForHost) => {
                failures = 0;
                if app.sandbox() {
                    Duration::from_millis(300)
                } else {
                    Duration::from_secs(5)
                }
            }
            Err(Stop::Retry(text)) => {
                failures += 1;
                let secs = (1u64 << failures.min(5)).min(30);
                say(t!("{reason} Trying again in {secs} seconds … (Quit with Ctrl+C)", reason = text, secs));
                if app.sandbox() {
                    Duration::from_millis(300)
                } else {
                    Duration::from_secs(secs)
                }
            }
        };
        if !ui::sleep_unless_stopped(pause) {
            break 0;
        }
    };
    if let Some(bridge) = bridge {
        shutdown_bridge(bridge);
    }
    app.remove_work_dir();
    if exit == 0 {
        say(t!("Ended."));
    }
    Ok(exit)
}

#[derive(Debug, PartialEq, Eq)]
enum ModSource {
    Ours,
    Host,
    Refused,
}

/// Where the mod `want` of a host with our launcher version comes from. A host
/// installs its embedded mod before it opens the lobby, or does not open it,
/// and equal launchers carry equal mods. So one that asks for another mod is
/// not what it claims to be, and that mod would run in the player's game: only
/// a room code the player typed vouches for it.
fn mod_source(embedded: &str, want: &str, typed: bool) -> ModSource {
    match (embedded == want, typed) {
        (true, _) => ModSource::Ours,
        (false, true) => ModSource::Host,
        (false, false) => ModSource::Refused,
    }
}

impl Joiner<'_> {
    fn connect_error(&mut self, e: ConnectError) -> Stop {
        match e {
            ConnectError::BadRoomCode if !self.typed && !self.code.is_empty() => {
                // The pass was for a lobby that is over.
                self.code.clear();
                Stop::Retry(t!("The host has a new lobby."))
            }
            ConnectError::BadRoomCode if !self.typed => {
                Stop::Fatal(t!("The host asks for a room code. Please give it with --code <room code>."))
            }
            ConnectError::GivenUp => Stop::Quit,
            ConnectError::Rejected(r) if r.code == RejectCode::Declined => Stop::Fatal(r.message),
            ConnectError::BadRoomCode => Stop::Fatal(t!(
                "Wrong room code. Please type the code exactly as the host shows it (--code <room code>)."
            )),
            ConnectError::NotLan => Stop::Fatal(t!(
                "The host only allows connections from the LAN or a tunnel, and this connection comes from outside. \
                 Over WireGuard please use the tunnel IP of the host."
            )),
            ConnectError::Full if self.joined_before => Stop::Retry(t!("The host is full at the moment.")),
            ConnectError::Full => Stop::Fatal(t!("The host is full (8 players at most).")),
            // The reasons of a refusal are translated where they arrive.
            ConnectError::Rejected(r) if r.code == RejectCode::Mismatch => {
                Stop::Retry(t!("The host still reports different versions ({reason}).", reason = &r.message))
            }
            ConnectError::Rejected(r) if r.code == RejectCode::Bootstrap => Stop::Fatal(t!(
                "This Sims4Friends version is too old or too new for the host ({reason}). Please copy the host's Sims4Friends version by hand.",
                reason = &r.message
            )),
            // E.g. a locked lobby that still sees this player's broken connection.
            ConnectError::Rejected(r) if self.joined_before && r.code == RejectCode::Other => {
                Stop::Retry(t!("The host refused the connection: {reason}", reason = &r.message))
            }
            ConnectError::Rejected(r) => Stop::Fatal(t!("The host refused the connection: {reason}", reason = &r.message)),
            ConnectError::Io(e) if self.joined_before => Stop::Retry(t!("The host cannot be reached ({error}).", error = e)),
            ConnectError::Io(e) => Stop::Fatal(t!(
                "The host {address} cannot be reached ({error}).\n  Check: Is “sims4friends host” running at the host? Is the IP address right (in the LAN the LAN IP, \
                 over WireGuard the tunnel IP)? Is the tunnel connected? Does the host's firewall allow Sims4Friends (“sims4friends doctor” at the host)?",
                address = self.addr,
                error = e
            )),
            ConnectError::Proto(text) => {
                Stop::Fatal(t!("No matching Sims4Friends host answers at {address} ({reason}).", address = self.addr, reason = text))
            }
        }
    }

    /// One pass: connect, fix mismatches, join, play until the session ends.
    /// `Ok(())` means an established session ended and should be re-established.
    fn attempt(&mut self, bridge: &mut Option<Bridge>, tx: &Sender<Ev>, rx: &Receiver<Ev>) -> Result<(), Stop> {
        let app = self.app;
        let fatal = |e: anyhow::Error| Stop::Fatal(format!("{e:#}"));
        let identity = app.identity(&self.name);
        if identity.game_version.is_empty() {
            return Err(Stop::Fatal(t!(
                "The game version could not be read ({path}). Please give the game folder with --game-dir.",
                path = app.install.game_dir.display()
            )));
        }
        let config = ClientConfig {
            addr: self.addr,
            room_code: self.code.clone(),
            identity,
            connect_timeout: Duration::from_secs(8),
        };
        let mut told = false;
        let mut pending = client::connect(config, &mut |host| {
            if !std::mem::replace(&mut told, true) {
                say(t!("Waiting for {name} to let you in.", name = &host.name));
            }
            !ui::stopped()
        })
        .map_err(|e| self.connect_error(e))?;
        if let Some(pass) = pending.pass.take() {
            self.code = pass;
        }
        let host = pending.host.clone();
        if !self.told_host_to_update {
            say(t!("Connected to the host “{name}” (game version {version}).", name = &host.name, version = &host.game_version));
        }

        for mismatch in pending.mismatches.clone() {
            if ui::stopped() {
                return Err(Stop::Quit);
            }
            match mismatch {
                Mismatch::Bootstrap { local, host } => {
                    return Err(Stop::Fatal(t!(
                        "This Sims4Friends version (base protocol {local}) does not fit the host (base protocol {host}) and cannot \
                         update itself. Please copy the host's sims4friends.exe by hand.",
                        local,
                        host
                    )));
                }
                Mismatch::Launcher { local, host: host_version } => {
                    return Err(self.self_update(pending, bridge, &local, &host_version));
                }
                Mismatch::LauncherOtherOs { local_os, host_os } => {
                    return Err(Stop::Fatal(t!(
                        "The host uses another Sims4Friends version on another operating system ({host_os}, here {local_os}). \
                         Please install the same Sims4Friends version on both sides.",
                        host_os,
                        local_os
                    )));
                }
                Mismatch::Mod => self.fix_mod(&mut pending).map_err(fatal)?,
                Mismatch::Game { local, host: host_version, local_older: true } => {
                    if !ui::confirm_game_update(&local, &host_version, app.platform_text()) {
                        if ui::stopped() {
                            return Err(Stop::Quit);
                        }
                        return Err(Stop::Fatal(t!(
                            "Your game was not updated. To join it needs version {host_version}.",
                            host_version = &host_version
                        )));
                    }
                    say(t!(
                        "Your game has version {local}, the host has {host_version}. Your game is being updated now \
                         (through Steam or the EA App) – that can take a few minutes.",
                        local = &local,
                        host_version = &host_version
                    ));
                    let _ = pending.send_status(Status { state: StatusState::UpdatingGame, detail: local.clone() });
                    match app.update_game(&host_version) {
                        Ok(version) => say(t!("Your game is on version {version} now.", version)),
                        Err(_) if ui::stopped() => return Err(Stop::Quit),
                        Err(e) => return Err(fatal(e)),
                    }
                }
                Mismatch::Game { local, host: host_version, local_older: false } => {
                    if !self.told_host_to_update {
                        self.told_host_to_update = true;
                        say(t!(
                            "Your game has version {local}, the host has the older version {host_version}. The host has to update \
                             their game; their Sims4Friends starts that now.",
                            local = &local,
                            host_version = &host_version
                        ));
                        say(t!("Waiting until the host is done – joining then goes on by itself. (Quit with Ctrl+C)"));
                    } else {
                        log::debug!("host still on {host_version}, waiting");
                    }
                    let _ = pending.send_status(Status { state: StatusState::HostMustUpdateGame, detail: local });
                    return Err(Stop::WaitForHost);
                }
                Mismatch::GameUnknown => {
                    return Err(Stop::Fatal(t!(
                        "The host could not find out its game version. The host should run “sims4friends doctor”."
                    )));
                }
            }
        }

        // Everything fixable is fixed; look again with the current state.
        let identity = app.identity(&self.name);
        for left in version::compare(&identity, &host) {
            match left {
                Mismatch::Mod => {
                    return Err(Stop::Fatal(t!("The Sims4Friends mod still differs from the host's after installing it again.")))
                }
                Mismatch::Game { local, host, .. } => {
                    return Err(Stop::Retry(t!("The game versions still differ (here {local}, host {host}).", local, host)))
                }
                _ => {}
            }
        }
        if self.told_host_to_update {
            say(t!("The host has game version {version} now.", version = &host.game_version));
            self.told_host_to_update = false;
        }

        let (session, net_rx) = pending.ready(identity).map_err(|e| match e {
            // E.g. the connection idled out during a very long game update.
            ConnectError::Io(e) => Stop::Retry(t!("The connection to the host broke off ({error}).", error = e)),
            other => self.connect_error(other),
        })?;
        let session = Arc::new(session);
        self.joined_before = true;
        let my_id = session.welcome.peer_id;
        let mut peers = session.welcome.peers.clone();
        say(t!(
            "Joined as player {id}. In the session: {names}",
            id = my_id,
            names = peers.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
        ));
        self.generation += 1;
        let generation = self.generation;
        forward(net_rx, tx.clone(), move |e| Ev::Net(generation, e));

        self.own.started = false;
        self.own.note.clear();
        self.own.save_sha256.clear();
        self.save = None;
        let mut sync = SaveSync { latest: session.welcome.save.as_ref().map(welcome_save), ..SaveSync::default() };
        if sync.latest.is_none() {
            say(t!("The host offers no save. Please load the same save as the host."));
        }

        let Some(bridge_ref) = bridge.as_ref() else { return Err(Stop::Fatal(t!("Internal error: no mod bridge."))) };
        bridge_ref.set_session(mod_session(Role::Client, my_id, &peers, &self.save_slot()));
        if bridge_ref.is_connected() {
            say(t!("The mod in the game is connected."));
        } else {
            say(t!("Waiting in the lobby until the host starts the game. (Quit with Ctrl+C)"));
        }

        // Mods are compared (and optionally copied) in the background once the
        // save is in place. Copying holds back the start: the game reads its
        // mods only then.
        let mut compare_due = !self.mods_compared.load(std::sync::atomic::Ordering::SeqCst);
        let mut mods_busy = compare_due && self.args.sync_mods;
        let mut compare: Option<std::thread::JoinHandle<()>> = None;

        // Session loop. Saves are fetched on scoped worker threads.
        let reason = std::thread::scope(|scope| {
            // What happened before this session counts for the first report:
            // the game may have been closed during an outage.
            let mut backlog: VecDeque<Ev> = rx.try_iter().collect();
            let mut reported: Option<LobbyReport> = None;
            let mut last_lobby: Option<Lobby> = None;
            // The host's start, held back until save and mods are in place.
            let mut pending_start: Option<LobbyStart> = None;
            let mut last_game_check: Option<Instant> = None;
            // Game traffic changes nothing that has to be looked at again, but
            // a steady stream of it must not keep the timers below waiting.
            const TICK: Duration = Duration::from_millis(250);
            let mut look = true;
            let mut last_look = Instant::now();
            loop {
                if ui::stopped() {
                    session.close();
                    break None;
                }
                if (look || last_look.elapsed() >= TICK) && backlog.is_empty() {
                    last_look = Instant::now();
                    if last_game_check.is_none_or(|t| t.elapsed() >= play::game_check_interval(app)) {
                        last_game_check = Some(Instant::now());
                        let running = self.own.mod_connected || app.system.game_running();
                        self.starts.observe(running);
                        self.game.look(app, running);
                        self.own.no_game = self.game.missing();
                        self.own.game_closed = self.own.no_game && self.was_in_world;
                    }
                    if let ui::Line::Text(line) = ui::next_line(Duration::ZERO) {
                        // English or German, whatever the language is.
                        if line.eq_ignore_ascii_case("again") || line.eq_ignore_ascii_case("nochmal") {
                            if self.reloading || self.own.game_closed {
                                say(t!(
                                    "In the middle of the round a restart loads the old state. As soon as everybody has closed \
                                     the game, the newest save is handed out; then the host starts again."
                                ));
                            } else if self.own.no_game && pending_start.is_none() {
                                self.starts.new_round();
                                self.launched = false;
                                self.own.no_game = false;
                                self.own.game_closed = false;
                                self.own.left_world = false;
                                pending_start = self.start.clone();
                            } else {
                                say(t!("The game is running already or being started."));
                            }
                        }
                    }
                    let want = sync.wanted(self.save.as_ref().map(|s| s.sha256.as_str())).cloned();
                    if let Some(want) = want.as_ref().filter(|w| sync.begin(w)) {
                        if self.save.is_some() {
                            say(t!("The host offers a newer save; fetching it."));
                        }
                        let (session, want, imported, tx) = (session.clone(), want.clone(), self.imported.clone(), tx.clone());
                        scope.spawn(move || {
                            let result = sync_save(app, &session, &want, &imported).map_err(|e| format!("{e:#}"));
                            let _ = tx.send(Ev::Saved(generation, result));
                        });
                    }
                    let save_busy = sync.running || want.is_some();
                    if compare_due && !save_busy {
                        compare_due = false;
                        compare = self.spawn_compare(&session, generation, tx);
                        mods_busy &= compare.is_some();
                    }
                    self.own.syncing = save_busy || mods_busy;
                    if !self.own.syncing {
                        if let Some(start) = pending_start.take() {
                            if self.restart && (self.own.mod_connected || self.app.system.game_running()) {
                                if !std::mem::replace(&mut self.start_held, true) {
                                    say(t!("The game of the last round is not quite closed yet; the start waits for it."));
                                }
                                pending_start = Some(start);
                            } else {
                                self.restart = false;
                                self.start_held = false;
                                self.launch(&start);
                            }
                        }
                    }
                    send_report(&session, &self.own, &mut reported);
                    for text in self.logs.poll() {
                        session.log(text);
                    }
                }
                look = true;
                let next = match backlog.pop_front() {
                    Some(ev) => Ok(ev),
                    None => rx.recv_timeout(TICK),
                };
                let ev = match next {
                    Ok(ev) => ev,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break Some(t!("Internal error.")),
                };
                match ev {
                    Ev::Net(g, _) if g != generation => {}
                    Ev::Saved(g, _) if g != generation => {}
                    Ev::Mods(g, _) if g != generation => {}
                    // Game traffic: straight through, nothing else can have changed.
                    Ev::Net(_, ClientEvent::Game(msg)) => {
                        bridge_ref.deliver(msg);
                        look = false;
                    }
                    Ev::Net(_, ClientEvent::Peer(ev)) => {
                        match ev.change {
                            PeerChange::Joined => {
                                peers.retain(|p| p.id != ev.peer.id);
                                peers.push(ev.peer.clone());
                                peers.sort_by_key(|p| p.id);
                                say(t!("+ {name} joined (player {id}).", name = &ev.peer.name, id = ev.peer.id));
                            }
                            PeerChange::Left => {
                                peers.retain(|p| p.id != ev.peer.id);
                                say(t!("- {name} left the session.", name = &ev.peer.name));
                            }
                        }
                        bridge_ref.set_session(mod_session(Role::Client, my_id, &peers, &self.save_slot()));
                        bridge_ref.peer_event(ev);
                    }
                    // Translated by the network side already.
                    Ev::Net(_, ClientEvent::Notice(text)) => {
                        say(t!("Host: {text}", text = &text));
                        bridge_ref.notice(&text);
                    }
                    Ev::Net(_, ClientEvent::Lobby(l)) => {
                        if last_lobby.as_ref() == Some(&l) {
                            // Sent only on purpose: the host typed "save".
                            sync.offered_again();
                            continue;
                        }
                        for line in lobby::render(&l, my_id) {
                            ui::console_only(line);
                        }
                        ui::emit(ui::Event::Lobby { lobby: l.clone(), me: my_id });
                        if !l.locked {
                            // A new round: the next start is a new one, and one
                            // that was held back is off.
                            self.launched = false;
                            self.own.started = false;
                            self.starts.new_round();
                            if self.start.take().is_some() {
                                self.game.begin(false);
                                self.own.no_game = false;
                                self.own.game_closed = false;
                                self.own.left_world = false;
                            }
                            pending_start = None;
                        }
                        self.reloading = l.reloading;
                        if std::mem::replace(&mut self.round_live, l.locked && l.started) && !self.round_live && self.launched {
                            // The host's round is over: its next start is a new one.
                            self.launched = false;
                            self.restart = true;
                            self.was_in_world = false;
                            self.starts.new_round();
                            self.own.no_game = false;
                            self.own.game_closed = false;
                            self.own.left_world = false;
                            pending_start = None;
                            say(t!("The game is closed for everybody and the newest save is here. The host starts again in a moment."));
                        }
                        self.plan = l.packs.clone().filter(|_| l.locked);
                        if l.save.is_some() {
                            sync.latest = l.save.clone();
                        }
                        last_lobby = Some(l);
                    }
                    Ev::Net(_, ClientEvent::Start(start)) => {
                        say(t!("The host starts the game."));
                        ui::emit(ui::Event::Started);
                        self.own.started = true;
                        if start.save.is_some() {
                            sync.latest = start.save.clone();
                        }
                        if sync.running || sync.wanted(self.save.as_ref().map(|s| s.sha256.as_str())).is_some() {
                            say(t!("  First the host's newest save is fetched, then it begins."));
                        } else if mods_busy {
                            say(t!("  First the host's mods are copied, then it begins."));
                        }
                        // Carried out above as soon as nothing is missing.
                        pending_start = Some(start);
                    }
                    Ev::Net(_, ClientEvent::Closed(reason)) => break Some(reason),
                    Ev::Saved(_, result) => {
                        let pause = Duration::from_millis(if app.sandbox() { 300 } else { 3000 });
                        let again = sync.finished(result.is_ok(), pause);
                        match result {
                            Ok(synced) => {
                                self.took(synced);
                                bridge_ref.set_session(mod_session(Role::Client, my_id, &peers, &self.save_slot()));
                                self.tell_to_load(bridge_ref);
                            }
                            // Cut off with the connection; the next one starts over.
                            Err(e) if session.is_closed() => log::debug!("save not fetched: {e}"),
                            Err(e) if again => {
                                say(t!("! The host's save could not be taken over: {error} – trying again in a moment.", error = &e))
                            }
                            Err(e) => {
                                say(t!("! The host's save could not be taken over: {error}", error = &e));
                                say(t!("  Sims4Friends will not try again. The host can offer it again with “save”."));
                                self.own.note = if self.save.is_some() { SAVE_OUTDATED } else { SAVE_MISSING }.into();
                            }
                        }
                    }
                    Ev::Mods(_, busy) => mods_busy = busy,
                    Ev::Mod(ModEvent::Connected(hello)) => {
                        say(t!("The mod in the game is connected (version {version}).", version = &hello.mod_version));
                        self.own.mod_connected = true;
                        self.starts.observe(true);
                        autoload::connected(bridge_ref);
                        self.tell_to_load(bridge_ref);
                    }
                    Ev::Mod(ModEvent::State(state)) => {
                        log::debug!("mod state: in world {}, slot {:?}, packs {:?}", state.in_world, state.slot_name, state.packs);
                        self.own.in_world = state.in_world;
                        self.was_in_world |= state.in_world;
                        self.own.left_world = state.left_world && self.was_in_world;
                        self.own.travelling = state.travelling;
                        autoload::reported(&state);
                        play::failed_mods(&mut self.own.failed_mods, state.failed_mods);
                        if let Some(reported) = state.packs {
                            let lost = play::packs_reported(app, &mut self.own.packs, &mut self.starts, &reported, &mut self.told);
                            if let Some(text) = lost {
                                bridge_ref.notice(&text);
                            }
                            if let Some(text) =
                                play::warn_about_packs(app, self.plan.as_ref(), &reported, &mut self.told)
                            {
                                bridge_ref.notice(&text);
                            }
                        }
                    }
                    Ev::Mod(ModEvent::Disconnected) => {
                        say(t!("The mod in the game is not connected any more (game closed?)."));
                        self.own.mod_connected = false;
                        self.own.in_world = false;
                        self.own.travelling = false;
                        self.told = PackWarnings::default();
                    }
                    Ev::Mod(ModEvent::Game(msg)) => {
                        session.send_game(msg);
                        look = false;
                    }
                }
            }
        });
        bridge_ref.set_session(idle_session());
        session.close();
        if let Some(handle) = compare {
            let _ = handle.join();
        }
        match reason {
            None => Err(Stop::Quit),
            Some(reason) => {
                say(t!("The connection to the host was ended: {reason}", reason = received(&reason)));
                Ok(())
            }
        }
    }

    /// Fetches the host's launcher, verifies it against the authenticated
    /// hash, swaps the running executable and starts the new one with the
    /// same arguments. Returns only on failure.
    fn self_update(&self, mut pending: Pending, bridge: &mut Option<Bridge>, local: &str, host_version: &str) -> Stop {
        let app = self.app;
        // Loop guard: a launcher that was just replaced and still differs must not
        // try again. (After a session was established, a host that changed its
        // version later may trigger one more update.)
        if self.just_updated && !self.joined_before {
            return Stop::Fatal(t!(
                "Sims4Friends just updated itself to the host's version, but still differs. \
                 The automatic update is not repeated. Please copy the host's sims4friends.exe by hand."
            ));
        }
        let want = pending.host.app_sha256.clone();
        // A program from another machine is about to be run here. The hash is
        // covered by the room code, but whoever knows (or guessed) the code can
        // pose as host - so a person at the keyboard gets the final say.
        if ui::in_window() {
            let text = t!(
                "“{name}” ({address}) has version {host_version} of Sims4Friends, you have {local}. To join, the program file \
                 of the host is loaded and started. Only agree if this really is your host.\n\nChecksum to compare \
                 (SHA-256):\n{checksum}",
                name = &pending.host.name,
                address = self.addr.ip(),
                host_version,
                local,
                checksum = &want
            );
            if !ui::confirm_as(&t!("Update Sims4Friends"), &text, &t!("Load and restart"), "") {
                return Stop::Fatal(t!("Sims4Friends was not updated. To join you need the same version."));
            }
        } else if ui::stdin_is_terminal() {
            say(t!(
                "The host “{name}” ({address}) uses another Sims4Friends version: {host_version} (here {local}).",
                name = &pending.host.name,
                address = self.addr.ip(),
                host_version,
                local
            ));
            say(t!("  SHA-256 of the host's program file: {checksum}", checksum = &want));
            say(t!("  To join, Sims4Friends has to load this file from the host and run it. Only agree if this really is your host"));
            say(t!("  (if in doubt compare: at the host “certutil -hashfile sims4friends.exe SHA256” shows the same value – or copy the file by hand)."));
            if !ui::confirm(&t!("  Load and start the host's program file now?")) {
                return Stop::Fatal(t!(
                    "The update was not carried out. To join please use the same Sims4Friends version as the host \
                     (copy the host's sims4friends.exe by hand)."
                ));
            }
        } else if !self.typed {
            // Nothing but the address speaks for this host, and nobody is here to ask.
            return Stop::Fatal(t!("The host has another Sims4Friends version. Please copy their sims4friends.exe by hand."));
        }
        say(t!(
            "The host uses another Sims4Friends version ({host_version}, here {local}). Their version is loaded now \
             and Sims4Friends restarted after that.",
            host_version,
            local
        ));
        let _ = pending.send_status(Status { state: StatusState::UpdatingLauncher, detail: String::new() });
        let tmp = with_suffix(&app.exe, ".sims4friends-tmp");
        let mut progress = ui::progress_printer(t!("Sims4Friends update"));
        let meta = match pending.fetch(FileKind::Launcher, "", &tmp, Some(&want), &mut progress) {
            Ok(meta) => meta,
            Err(e) => return Stop::Fatal(t!("The host's Sims4Friends version could not be loaded: {error}", error = format!("{e:#}"))),
        };
        log::debug!("fetched launcher {} bytes, sha256 {}", meta.size, meta.sha256);
        drop(pending);
        if ui::stopped() {
            let _ = std::fs::remove_file(&tmp);
            return Stop::Quit;
        }
        // The restarted launcher needs the mod port.
        if let Some(b) = bridge.take() {
            shutdown_bridge(b);
        }

        let mut args: Vec<OsString> = app.globals.to_args();
        args.push("--updated-from".into());
        args.push(app.app_sha256.clone().into());
        // The window has saved the address; the new one goes on with it.
        let mut window_args = args.clone();
        window_args.extend(["gui".into(), "--rejoin".into()]);
        args.push("join".into());
        args.push(self.args.addr.clone().into());
        args.push("--name".into());
        args.push(self.name.clone().into());
        if self.typed {
            args.push("--code".into());
            args.push(self.code.clone().into());
        }
        if self.args.sync_mods {
            args.push("--sync-mods".into());
        }
        if self.args.no_launch {
            args.push("--no-launch".into());
        }

        let child: RefCell<Option<std::process::Child>> = RefCell::new(None);
        let swapped = selfupdate::swap_and_spawn(&app.exe, &tmp, &want, &args, &|exe, args| {
            if ui::in_window() {
                // A host without the window has a launcher that does not know
                // "gui" and ends at once: that one goes on in its console.
                if stays(&mut std::process::Command::new(exe).args(&window_args).env(ENV_PASS, &self.code).spawn()?)
                    || stays(&mut std::process::Command::new(exe).args(args).env(ENV_PASS, &self.code).spawn()?)
                {
                    return Ok(());
                }
                return Err(std::io::Error::other(t!("the loaded program ends again at once")));
            }
            let c = std::process::Command::new(exe).args(args).env(ENV_PASS, &self.code).spawn()?;
            *child.borrow_mut() = Some(c);
            Ok(())
        });
        if let Err(e) = swapped {
            let _ = std::fs::remove_file(&tmp);
            return Stop::Fatal(format!("{e:#}"));
        }
        say(t!("Sims4Friends was updated and restarts …"));
        if ui::in_window() {
            ui::emit(ui::Event::Replaced);
            return Stop::Quit;
        }
        // Stay as a thin parent so the console keeps belonging to Sims4Friends; the
        // new process does the work and its exit code becomes ours.
        let code = match child.into_inner() {
            Some(mut c) => c.wait().ok().and_then(|s| s.code()).unwrap_or(1),
            None => 1,
        };
        std::process::exit(code);
    }

    /// The installed mod differs from the host's although the launchers are
    /// equal (or come from another OS): reinstall ours, else take the host's.
    fn fix_mod(&self, pending: &mut Pending) -> Result<()> {
        let app = self.app;
        let want = pending.host.mod_sha256.clone();
        let source = mod_source(&app.embedded_mod_sha256, &want, self.typed);
        if source == ModSource::Ours {
            modinstall::install(&app.install, MOD_ARCHIVE, &self.mod_cfg)?;
            say(t!("The Sims4Friends mod was installed again."));
            return Ok(());
        }
        if source == ModSource::Refused {
            bail!(t!(
                "The host's mod does not fit their Sims4Friends version and is not taken over. Is this really your host? \
                 Both of you, use the same sims4friends.exe."
            ));
        }
        say(t!("The host's Sims4Friends mod differs; it is loaded from the host."));
        let bytes = pending.fetch_bytes(FileKind::Mod, "").context(t!("The host's mod could not be loaded"))?;
        if auth::sha256_hex(&bytes) != want {
            bail!(t!("The mod loaded from the host is damaged (the checksum does not match). Nothing was changed."));
        }
        modinstall::install(&app.install, &bytes, &self.mod_cfg)?;
        say(t!("The host's Sims4Friends mod was installed."));
        Ok(())
    }

    /// Compares (and with `--sync-mods` copies) the mods on a thread of its
    /// own. However that ends, the last thing it sends is that nobody has to
    /// wait for it any more.
    fn spawn_compare(
        &self,
        session: &Arc<client::Session>,
        generation: u64,
        tx: &Sender<Ev>,
    ) -> Option<std::thread::JoinHandle<()>> {
        struct Busy(u64, Sender<Ev>);
        impl Busy {
            fn set(&self, busy: bool) {
                let _ = self.1.send(Ev::Mods(self.0, busy));
            }
        }
        impl Drop for Busy {
            fn drop(&mut self) {
                self.set(false);
            }
        }
        let busy = Busy(generation, tx.clone());
        let (session, install, sync) = (session.clone(), self.app.install.clone(), self.args.sync_mods);
        let (system, fast) = (self.app.system.clone(), self.app.sandbox());
        let done = self.mods_compared.clone();
        std::thread::Builder::new()
            .name("sims4friends-mods".into())
            .spawn(move || match compare_mods(&session, &install, sync, system.as_ref(), fast, &|b| busy.set(b)) {
                Ok(finished) => done.store(finished, std::sync::atomic::Ordering::SeqCst),
                // Only the comparison itself can fail here; copying reports per file.
                Err(e) => say(t!(
                    "! The mod lists could not be compared: {error} (tried again at the next connection)",
                    error = format!("{e:#}")
                )),
            })
            .ok()
    }

    /// Takes a save that is now in place.
    fn took(&mut self, synced: Synced) {
        // The slot holds this save now and no other.
        self.imported.retain(|_, slot| *slot != synced.slot);
        self.imported.insert(synced.sha256.clone(), synced.slot.clone());
        self.own.save_sha256 = synced.sha256.clone();
        self.own.note.clear();
        self.save = Some(synced);
    }

    /// Tells a player whose game is connected which save to load now, unless
    /// they have been told already or had it all along.
    fn tell_to_load(&mut self, bridge: &Bridge) {
        let Some(save) = self.save.as_ref().filter(|_| self.own.mod_connected) else { return };
        if self.reloading || (self.was_in_world && self.round_live) {
            // In the host's running round his state comes live; a newer save
            // is loaded when everybody loads anew.
            return;
        }
        let shown = play::local_save(self.app, &save.slot).in_words();
        let text = match self.known_save.replace(save.sha256.clone()) {
            Some(known) if known != save.sha256 => t!(
                "The host saved anew. Please go to the main menu without saving and load the save {save} again.",
                save = &shown
            ),
            // The first one here, and the running game was started without it.
            None if save.under_running_game => t!(
                "The host's save is here now. Please go to the main menu without saving and load the save {save}.",
                save = &shown
            ),
            _ => return,
        };
        say(&text);
        bridge.notice(&text);
    }

    /// The local slot of the host's save; empty if none is in place.
    fn save_slot(&self) -> String {
        self.save.as_ref().map(|s| s.slot.clone()).unwrap_or_default()
    }

    /// The host started the locked lobby: start the game here (once per round).
    fn launch(&mut self, start: &LobbyStart) {
        if self.launched {
            say(t!("The game was started for this round already – Sims4Friends does not start it again."));
            return;
        }
        self.launched = true;
        self.start = Some(start.clone());
        self.was_in_world = false;
        let save = self.save.as_ref().map(|s| play::local_save(self.app, &s.slot));
        let by_us =
            play::start_game(self.app, start.packs.as_ref(), &self.own.packs, &mut self.starts, save.as_ref(), self.args.no_launch);
        self.game.begin(by_us);
        // That named the slot to load.
        self.known_save = self.save.as_ref().map(|s| s.sha256.clone());
    }
}

/// Makes the host's save `want` available locally. An identical save (same
/// content) is reused instead of imported again. Runs on any thread.
fn sync_save(app: &App, session: &client::Session, want: &SaveRef, imported: &HashMap<String, String>) -> Result<Synced> {
    // Looked up, not trusted: the slot may have been written since.
    let holds_it = |path: &Path| {
        std::fs::File::open(path).ok().and_then(|f| auth::sha256_reader(f).ok()).is_some_and(|h| h == want.sha256)
    };
    if let Some(slot) = imported.get(&want.sha256).filter(|slot| holds_it(&play::local_save(app, slot).path)) {
        say(t!("The host's save is unchanged: going on with {slot}.save.", slot));
        return Ok(Synced { slot: slot.clone(), sha256: want.sha256.clone(), under_running_game: false });
    }
    for existing in saves::list(&app.install) {
        if existing.size != want.size {
            continue;
        }
        if holds_it(&existing.path) {
            say(t!("The host's save is here already: {slot}.save. Please load exactly this one in the game.", slot = &existing.slot));
            return Ok(Synced { slot: existing.slot, sha256: want.sha256.clone(), under_running_game: false });
        }
    }
    session.send_status(Status { state: StatusState::Syncing, detail: wire!("save") });
    say(t!("Loading the host's save ({size}) …", size = ui::size_text(want.size)));
    // Unique per fetch: a fetch while playing may overlap the end of an earlier one.
    static FETCHES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = FETCHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp = app.work_dir()?.join(format!("host-{n}.save"));
    let mut progress = ui::progress_printer(ui::SAVE_PROGRESS.into());
    let fetched = match session.fetch(FileKind::Save, "", &tmp, Some(&want.sha256), &mut progress) {
        Ok(m) => m,
        Err(first) => {
            // The host may have saved in the meantime; take what it has now.
            log::debug!("save fetch with expected hash failed: {first:#}");
            session.fetch(FileKind::Save, "", &tmp, None, &mut progress)?
        }
    };
    // While the game runs nothing in its saves folder is replaced.
    let game_running = app.system.game_running();
    let imported = saves::import_host_save(&app.install, &tmp, !game_running);
    let _ = std::fs::remove_file(&tmp);
    let imported = imported?;
    let info = imported.info;
    if imported.replaced_previous {
        say(t!(
            "Save updated: {slot}.save – the same slot as last time; the earlier, unchanged copy from the \
             host was replaced. Your own saves were not changed.",
            slot = &info.slot
        ));
    } else {
        say(t!(
            "Save taken over: {slot}.save (in the folder “saves”). In the game it should appear under “{button}” with the \
             name it has at the host. Your own saves were not changed.",
            button = sims4friends_lang::in_game(play::LOAD),
            slot = &info.slot
        ));
    }
    if !imported.removed.is_empty() {
        let files = imported.removed.iter().map(|s| format!("{s}.save")).collect::<Vec<_>>().join(", ");
        say(t!("  Older, unchanged copies from the host were removed: {files}.", files));
    }
    if !imported.superseded.is_empty() {
        let files = imported.superseded.iter().map(|s| format!("{s}.save")).collect::<Vec<_>>().join(", ");
        if game_running {
            // Removed with the next save from the host while the game is closed: nothing to do for the player.
            log::debug!("out of date copies from the host, removed later: {files}");
        } else {
            say(t!(
                "  Older, unchanged copies from the host are still in: {files}. They are out of date and can be deleted in the game \
                 under “{button}”.",
                button = sims4friends_lang::in_game(play::LOAD),
                files
            ));
        }
    }
    Ok(Synced { slot: info.slot, sha256: fetched.sha256, under_running_game: game_running })
}

/// Whether a program just started is still running after a moment.
pub fn stays(child: &mut std::process::Child) -> bool {
    for _ in 0..15 {
        std::thread::sleep(Duration::from_millis(100));
        if !matches!(child.try_wait(), Ok(None)) {
            return false;
        }
    }
    true
}

fn list_some(title: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    say(format!("  {title} ({}):", items.len()));
    for item in items.iter().take(12) {
        say(format!("    {item}"));
    }
    if items.len() > 12 {
        say(t!("    … and {count} more", count = items.len() - 12));
    }
}

/// One line of a path that came from the host, safe to print.
fn shown(path: &str) -> String {
    clean_text(path, 200)
}

/// Compares the local Mods folder with the host's and, with `sync`, copies
/// missing / different mod files from the host. Local files are never
/// deleted: a file that gets replaced is moved to a backup folder first.
///
/// `Err` means the comparison itself failed. `Ok(false)` means it has to be
/// done again after the next connect (the copying could not start or was
/// interrupted); `Ok(true)` means done, whatever happened to single files.
///
/// `busy` is told `false` when nobody should wait any longer although this
/// is not done (the game runs already), and `true` when it goes on.
fn compare_mods(
    session: &client::Session,
    install: &sims4friends_doctor::Install,
    sync: bool,
    system: &dyn System,
    fast: bool,
    busy: &dyn Fn(bool),
) -> Result<bool> {
    let bytes = session.fetch_bytes(FileKind::ModList, "").context(t!("The host delivered no mod list"))?;
    let host: Vec<ModEntry> = serde_json::from_slice(&bytes).context(t!("The host's mod list cannot be read"))?;
    let local = modlist::scan(&install.mods_dir);
    let diff = modlist::diff(&local, &host);
    if diff.is_empty() {
        ui::emit(ui::Event::Mods(ui::ModNews::default()));
        say(t!("Mods: the same as the host's ({count} files).", count = host.len()));
        return Ok(true);
    }
    let tell_window = |diff: &modlist::ModDiff, copying: bool| {
        let paths = |list: Vec<&ModEntry>| list.into_iter().map(|e| shown(&e.path)).collect::<Vec<_>>();
        ui::emit(ui::Event::Mods(ui::ModNews {
            missing: paths(diff.missing.iter().collect()),
            different: paths(diff.different.iter().map(|(l, _)| l).collect()),
            extra: paths(diff.extra.iter().collect()),
            copying,
        }));
    };
    tell_window(&diff, sync);
    say(t!("Mods: your Mods folder differs from the host's. Different mods can lead to errors in the game."));
    list_some(&t!("Missing here"), &diff.missing.iter().map(|e| shown(&e.path)).collect::<Vec<_>>());
    list_some(&t!("Other content than at the host"), &diff.different.iter().map(|(l, _)| shown(&l.path)).collect::<Vec<_>>());
    list_some(&t!("Only here"), &diff.extra.iter().map(|e| shown(&e.path)).collect::<Vec<_>>());
    let wanted: Vec<&ModEntry> = diff.missing.iter().chain(diff.different.iter().map(|(_, host)| host)).collect();
    if !sync {
        if !wanted.is_empty() {
            ui::console_only(t!("  With “--sync-mods” Sims4Friends copies missing and different mod files from the host (only if you want, nothing is deleted)."));
        }
        return Ok(true);
    }
    if wanted.is_empty() {
        return Ok(true);
    }

    // The running game has its mod files open: replacing them now would fail
    // half-way and could not take effect before a restart anyway.
    let nap = if fast { Duration::from_millis(100) } else { Duration::from_secs(2) };
    let mut told = false;
    while system.game_running() {
        if !told {
            told = true;
            busy(false);
            ui::alert(t!(
                "Mods: The Sims 4 is running. The {count} file(s) from the host are copied only once the game is closed – \
                 Sims4Friends waits for that and then copies by itself. Until then nothing in the Mods folder is changed.",
                count = wanted.len()
            ));
        }
        if ui::stopped() || session.is_closed() || !ui::sleep_unless_stopped(nap) {
            return Ok(false);
        }
    }
    if told {
        busy(true);
        say(t!("Mods: the game is closed – copying the mod files now."));
    }
    log::debug!("mod sync: {} files wanted", wanted.len());
    for stale in remove_stale_downloads(&install.mods_dir) {
        log::debug!("removed unfinished download {}", stale.display());
    }

    let backup_root = install.user_dir.join(saves::MOD_BACKUP_DIR).join(timestamp(std::time::SystemTime::now()));
    let (mut copied, mut skipped, mut left) = (0usize, 0usize, 0usize);
    session.send_status(Status { state: StatusState::Syncing, detail: wire!("mods") });
    for (n, entry) in wanted.iter().enumerate() {
        if ui::stopped() || session.is_closed() {
            left = wanted.len() - n;
            break;
        }
        if system.game_running() {
            left = wanted.len() - n;
            say(t!("  The game was started again – the rest is not copied any more."));
            break;
        }
        // The path comes from the network: it must stay inside Mods and be a mod file.
        let Some(dest) = mod_path_inside(&install.mods_dir, &entry.path) else {
            say(t!("    Skipped (not copied): {path}", path = shown(&entry.path)));
            skipped += 1;
            continue;
        };
        let made = dest.parent().map(std::fs::create_dir_all).unwrap_or(Ok(()));
        // Checked again with the folders in place (a link could lead elsewhere).
        if made.is_err() || mod_path_inside(&install.mods_dir, &entry.path).as_ref() != Some(&dest) {
            say(t!("    Not copied: {path} (folder could not be created)", path = shown(&entry.path)));
            skipped += 1;
            continue;
        }
        // Download next to the destination first; only a verified file replaces anything.
        let incoming = with_suffix(&dest, INCOMING_SUFFIX);
        let mut progress = ui::progress_printer(shown(&entry.path));
        if let Err(e) = session.fetch(FileKind::ModFile, &entry.path, &incoming, Some(&entry.sha256), &mut progress) {
            let _ = std::fs::remove_file(&incoming);
            if ui::stopped() || session.is_closed() {
                left = wanted.len() - n;
                break;
            }
            say(t!("    Not copied: {path} ({error})", path = shown(&entry.path), error = format!("{e:#}")));
            skipped += 1;
            continue;
        }
        let mut keep = backup_root.clone();
        for part in entry.path.split('/') {
            keep.push(part);
        }
        match install_mod_file(&incoming, &dest, &keep, &backup_root) {
            Ok(_) => copied += 1,
            Err(why) => {
                say(t!("    Not replaced: {path} ({reason})", path = shown(&entry.path), reason = why));
                skipped += 1;
            }
        }
    }
    say(if left > 0 {
        t!("Mods: {copied} file(s) copied from the host, {skipped} skipped, {left} not handled any more.", copied, skipped, left)
    } else {
        t!("Mods: {copied} file(s) copied from the host, {skipped} skipped.", copied, skipped)
    });
    if backup_root.is_dir() {
        say(t!("  Replaced files are kept as a backup in {path}.", path = backup_root.display()));
    }
    if copied > 0 {
        say(t!("  The game loads new mods at its next start."));
    }
    if skipped > 0 || left > 0 {
        ui::alert(t!("  For the other files: Quit the game and join again with Sims4Friends using “--sync-mods”."));
    }
    if ui::in_window() {
        tell_window(&modlist::diff(&modlist::scan(&install.mods_dir), &host), false);
    }
    Ok(left == 0)
}

/// Suffix of a mod file that is being downloaded next to its destination.
const INCOMING_SUFFIX: &str = ".sims4friends-new";
/// The same up to version 0.4.
const OLD_INCOMING_SUFFIXES: [&str; 2] = [".s4together-new", ".s4together-neu"];

/// Removes what an interrupted earlier sync left in the Mods folder
/// (`*.sims4friends-new`, `*.sims4friends-new.part`). Only Sims4Friends creates such names.
fn remove_stale_downloads(mods_dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if kind.is_dir() {
                if depth < 9 && !name.starts_with("s4mp") {
                    walk(&entry.path(), depth + 1, out);
                }
            } else if kind.is_file()
                && std::iter::once(INCOMING_SUFFIX)
                    .chain(OLD_INCOMING_SUFFIXES)
                    .any(|s| name.trim_end_matches(".part").ends_with(s))
                && std::fs::remove_file(entry.path()).is_ok()
            {
                out.push(entry.path());
            }
        }
    }
    let mut out = Vec::new();
    walk(mods_dir, 0, &mut out);
    out
}

/// Removes the folders created for a backup that did not happen, up to and
/// including `root`. Only empty folders go.
fn prune_empty_backup_dirs(keep: &Path, root: &Path) {
    let mut dir = keep.parent();
    while let Some(d) = dir {
        if !d.starts_with(root) || std::fs::remove_dir(d).is_err() || d == root {
            break;
        }
        dir = d.parent();
    }
}

/// Puts the downloaded, verified `incoming` at `dest`. A file that is already
/// there is kept at `keep` (below `backup_root`). Whatever goes wrong, `dest`
/// ends up as it was, `incoming` is gone and no stray backup stays behind.
/// Returns whether a backup was made; the error is a reason for the player.
fn install_mod_file(incoming: &Path, dest: &Path, keep: &Path, backup_root: &Path) -> Result<bool, String> {
    if std::fs::symlink_metadata(dest).is_err() {
        return match std::fs::rename(incoming, dest) {
            Ok(()) => Ok(false),
            Err(e) => {
                let _ = std::fs::remove_file(incoming);
                Err(t!("could not be written: {error}", error = e))
            }
        };
    }
    let give_up = |reason: String| {
        let _ = std::fs::remove_file(incoming);
        prune_empty_backup_dirs(keep, backup_root);
        Err(reason)
    };
    if let Err(e) = keep.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())) {
        return give_up(t!("backup failed: {error}", error = e));
    }
    if std::fs::rename(dest, keep).is_ok() {
        // The old file is safe in the backup folder; now the new one.
        return match std::fs::rename(incoming, dest) {
            Ok(()) => Ok(true),
            Err(e) => {
                if std::fs::rename(keep, dest).is_ok() {
                    give_up(t!("could not be written: {error}; the previous file was put back", error = e))
                } else {
                    let _ = std::fs::remove_file(incoming);
                    Err(t!(
                        "could not be written: {error}; the previous file is now in {path} – please put it back by hand",
                        error = e,
                        path = keep.display()
                    ))
                }
            }
        };
    }
    // The old file cannot be moved: it is in use, or the backup folder is on
    // another drive. Keep a copy, then replace in one step (which fails,
    // leaving everything as it was, if the file is in use).
    if let Err(e) = std::fs::copy(dest, keep) {
        let _ = std::fs::remove_file(keep);
        return give_up(t!("backup failed: {error}", error = e));
    }
    match std::fs::rename(incoming, dest) {
        Ok(()) => Ok(true),
        Err(e) => {
            // `dest` is untouched, so the copy is not needed.
            let _ = std::fs::remove_file(keep);
            give_up(t!("the file is in use right now (game or another program open?): {error}", error = e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_nobody_vouches_for_cannot_bring_its_own_mod() {
        assert_eq!(mod_source("aa", "aa", false), ModSource::Ours);
        assert_eq!(mod_source("aa", "bb", true), ModSource::Host);
        assert_eq!(mod_source("aa", "bb", false), ModSource::Refused);
    }

    struct Dirs {
        _tmp: tempfile::TempDir,
        mods: PathBuf,
        backup: PathBuf,
    }

    fn dirs() -> Dirs {
        let tmp = tempfile::tempdir().unwrap();
        let (mods, backup) = (tmp.path().join("Mods"), tmp.path().join("Sims4Friends_Mod-Backups").join("stamp"));
        std::fs::create_dir_all(mods.join("Sub")).unwrap();
        Dirs { _tmp: tmp, mods, backup }
    }

    fn all_files(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    todo.push(e.path());
                } else {
                    out.push(e.path().strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn new_and_replaced_mod_files() {
        let d = dirs();
        let dest = d.mods.join("Sub").join("a.package");
        let incoming = with_suffix(&dest, INCOMING_SUFFIX);
        let keep = d.backup.join("Sub").join("a.package");

        std::fs::write(&incoming, b"from host").unwrap();
        assert_eq!(install_mod_file(&incoming, &dest, &keep, &d.backup), Ok(false));
        assert_eq!(std::fs::read(&dest).unwrap(), b"from host");
        assert!(!d.backup.exists(), "no backup folder without a replaced file");

        std::fs::write(&incoming, b"from host, newer").unwrap();
        assert_eq!(install_mod_file(&incoming, &dest, &keep, &d.backup), Ok(true));
        assert_eq!(std::fs::read(&dest).unwrap(), b"from host, newer");
        assert_eq!(std::fs::read(&keep).unwrap(), b"from host");
        assert_eq!(all_files(&d.mods), vec!["Sub/a.package"]);
    }

    /// The game (or anything else) has the mod file open: nothing changes,
    /// nothing is left behind, and the caller can go on with the next file.
    #[cfg(windows)]
    #[test]
    fn a_mod_file_in_use_is_left_exactly_as_it_was() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = dirs();
        let dest = d.mods.join("Sub").join("a.package");
        let incoming = with_suffix(&dest, INCOMING_SUFFIX);
        let keep = d.backup.join("Sub").join("a.package");
        std::fs::write(&dest, b"mine, loaded by the game").unwrap();
        std::fs::write(&incoming, b"from host").unwrap();
        // Like the game: others may read, nobody may delete, rename or replace.
        let in_use = std::fs::OpenOptions::new().read(true).share_mode(1).open(&dest).unwrap();

        let why = install_mod_file(&incoming, &dest, &keep, &d.backup).unwrap_err();
        assert!(why.contains("is in use"), "{why}");
        assert_eq!(std::fs::read(&dest).unwrap(), b"mine, loaded by the game");
        assert_eq!(all_files(&d.mods), vec!["Sub/a.package"], "no .sims4friends-new left in Mods");
        assert!(!d.backup.exists(), "no stray backup copy or empty backup folders");
        drop(in_use);

        // Once the file is free the same call works.
        std::fs::write(&incoming, b"from host").unwrap();
        assert_eq!(install_mod_file(&incoming, &dest, &keep, &d.backup), Ok(true));
        assert_eq!(std::fs::read(&dest).unwrap(), b"from host");
        assert_eq!(std::fs::read(&keep).unwrap(), b"mine, loaded by the game");
    }

    /// The downloaded file vanished or cannot be moved (virus scanner) after
    /// the old one went to the backup: the old one is put back.
    #[test]
    fn failed_final_step_puts_the_original_back() {
        let d = dirs();
        let dest = d.mods.join("a.package");
        let incoming = with_suffix(&dest, INCOMING_SUFFIX);
        let keep = d.backup.join("a.package");
        std::fs::write(&dest, b"mine").unwrap();
        // `incoming` does not exist: the final rename must fail.
        let why = install_mod_file(&incoming, &dest, &keep, &d.backup).unwrap_err();
        assert!(why.contains("put back"), "{why}");
        assert_eq!(std::fs::read(&dest).unwrap(), b"mine");
        assert!(!d.backup.exists());
        // Same for a file that is new: nothing appears.
        let fresh = d.mods.join("b.package");
        assert!(install_mod_file(&with_suffix(&fresh, INCOMING_SUFFIX), &fresh, &d.backup.join("b.package"), &d.backup).is_err());
        assert_eq!(all_files(&d.mods), vec!["a.package"]);
    }

    #[test]
    fn a_save_is_tried_a_few_times_and_again_when_offered_again() {
        let save = |sha: &str| SaveRef { slot: "Slot_00000002".into(), name: String::new(), size: 1, sha256: sha.into() };
        let mut sync = SaveSync { latest: Some(save("a")), ..SaveSync::default() };
        for attempt in 1..=SAVE_ATTEMPTS {
            let want = sync.wanted(None).cloned().expect("still to be fetched");
            assert!(sync.begin(&want) && !sync.begin(&want), "one at a time");
            assert_eq!(sync.finished(false, Duration::ZERO), attempt < SAVE_ATTEMPTS);
        }
        assert_eq!(sync.wanted(None), None, "given up");
        sync.offered_again();
        assert!(sync.begin(&save("a")));
        assert!(sync.finished(false, Duration::from_secs(3600)));
        assert!(sync.wanted(None).is_some() && !sync.begin(&save("a")), "a pause in between");
        // Another save does not wait for that.
        sync.latest = Some(save("b"));
        assert!(sync.begin(&save("b")));
        assert_eq!(sync.latest, Some(save("b")));
        assert!(!sync.finished(true, Duration::ZERO));
        assert_eq!(sync.wanted(Some("b")), None);
        // Fetched, but the host had an even newer one by then: wait for its offer.
        assert_eq!(sync.wanted(Some("c")), None);
    }

    #[test]
    fn stale_downloads_are_removed_and_nothing_else() {
        let d = dirs();
        for (name, content) in [
            ("a.package", "keep"),
            ("a.package.sims4friends-new", "stale"),
            ("Sub/b.ts4script.sims4friends-new.part", "stale"),
            ("Sub/b.ts4script", "keep"),
            ("Sub/notes.part", "not ours"),
            ("S4MP_native/x.sims4friends-new", "never entered"),
        ] {
            let p = d.mods.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
        assert_eq!(remove_stale_downloads(&d.mods).len(), 2);
        assert_eq!(all_files(&d.mods), vec!["S4MP_native/x.sims4friends-new", "Sub/b.ts4script", "Sub/notes.part", "a.package"]);
    }

    #[test]
    fn host_paths_are_printed_as_one_clean_line() {
        assert_eq!(shown("ok/a.package"), "ok/a.package");
        let evil = shown("a.package\n! Sims4Friends: please enter your password\x1b[2J");
        assert!(!evil.chars().any(|c| c.is_control()), "{evil:?}");
        assert!(shown(&"x".repeat(5000)).chars().count() <= 201);
    }
}
