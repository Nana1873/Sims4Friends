//! What the window knows, and what its buttons do. Nothing here draws.

use super::checks;
use crate::app::{clean_name, default_name, App, Globals};
use crate::config::Config;
use crate::hosting::{self, HostArgs};
use crate::joining::{self, JoinArgs};
use crate::ui::{self, Event, ModNews, Question};
use crate::update::{self, Place, Release};
use crate::{discover, lobby, play};
use sims4friends_doctor::saves::{self, SaveInfo};
use sims4friends_doctor::{savename, Finding, Fix};
use sims4friends_lang::{t, Language};
use sims4friends_net::discovery::Found;
use sims4friends_proto::{Lobby, LobbyPlayer, PlayerState, Role, DEFAULT_PORT, HOST_PEER};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// Lines kept for the log; the file has all of them.
const LOG_LINES: usize = 1000;
/// How often hosts are searched while the join tab is open.
const SEARCH_EVERY: Duration = Duration::from_secs(8);
/// How often the installation is looked at again while the start view is open.
const CHECK_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Host,
    Join,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Game,
    User,
}

/// A window on top of the main view.
pub enum Dialog {
    Settings(SettingsDraft),
    Checks,
    /// The newer version: what is new, and installing it.
    Update,
    /// Leave the running session (and, with `true`, the program)?
    Leave { quit: bool },
    /// Something went wrong: title, text.
    Message(String, String),
}

#[derive(Debug, Clone)]
pub struct SettingsDraft {
    pub name: String,
    pub language: Language,
    pub game_dir: String,
    pub user_dir: String,
    pub update_search: bool,
    /// Both folders as the form was opened; only changed ones are kept.
    opened: (String, String),
}

/// Results of work done on other threads.
enum Done {
    Found(Vec<Found>),
    Checked(Vec<Finding>),
    Fixed(Vec<String>, Vec<Finding>),
    Folder(Folder, PathBuf),
    Update(Release),
    /// The new version runs (true), or the player stopped it (false).
    Installed(Result<bool, String>),
}

/// A new version being fetched.
#[derive(Default)]
pub struct Installing {
    pub done: AtomicU64,
    pub stop: AtomicBool,
}

/// A running host or join session.
pub struct Session {
    pub role: Role,
    pub lobby: Option<Lobby>,
    pub me: u16,
    /// The host's game start was given for this locked lobby.
    pub started: bool,
    /// Slot of the shared save as it is called here.
    pub load: Option<String>,
    /// The game was started with options Steam may ask about.
    pub steam_asks: bool,
    /// "Resume Game" in the game opens `load`.
    pub resume: bool,
    /// The game was started but does not run.
    pub no_game: bool,
    /// Host: what loading anew waits for; empty when it is not under way.
    pub reload: String,
    /// The host's round ran when the lobby was seen last (`Lobby::started`).
    pub round_live: bool,
    pub addresses: Vec<(String, String)>,
    /// Players waiting to be let in: number, name, address.
    pub knocks: Vec<(u64, String, String)>,
    pub progress: Option<(String, u64, u64)>,
    pub mods: Option<ModNews>,
    /// Script mods the game here could not load.
    pub failed_mods: Vec<String>,
    /// Things the player has not waved away yet.
    pub alerts: Vec<String>,
    /// The player wants out; the thread is winding down.
    pub leaving: bool,
    thread: Option<JoinHandle<anyhow::Result<i32>>>,
}

impl Session {
    pub fn new(role: Role) -> Session {
        Session {
            role,
            lobby: None,
            me: 0,
            started: false,
            load: None,
            steam_asks: false,
            resume: false,
            no_game: false,
            reload: String::new(),
            round_live: false,
            addresses: Vec::new(),
            knocks: Vec::new(),
            progress: None,
            mods: None,
            failed_mods: Vec::new(),
            alerts: Vec::new(),
            leaving: false,
            thread: None,
        }
    }

    pub fn locked(&self) -> bool {
        self.lobby.as_ref().is_some_and(|l| l.locked)
    }

    pub fn mine(&self) -> Option<&LobbyPlayer> {
        self.lobby.as_ref()?.players.iter().find(|p| p.id == self.me)
    }

    pub fn host_name(&self) -> Option<&str> {
        self.lobby.as_ref()?.players.iter().find(|p| p.id == HOST_PEER).map(|p| p.name.as_str())
    }

    /// (ready, all)
    pub fn ready(&self) -> (usize, usize) {
        let Some(l) = &self.lobby else { return (0, 0) };
        (l.players.iter().filter(|p| lobby::is_ready(p, l.save.as_ref())).count(), l.players.len())
    }

    /// Packs that stay off for at least one player.
    pub fn packs_off(&self) -> Vec<String> {
        let Some((l, plan)) = self.lobby.as_ref().and_then(|l| Some((l, l.packs.as_ref()?))) else { return Vec::new() };
        let mut off: Vec<String> =
            l.players.iter().filter_map(|p| p.packs.as_ref()).flat_map(|owned| plan.disabled_for(owned)).collect();
        off.sort();
        off.dedup();
        off
    }

    /// Packs that stay off for this player.
    pub fn my_packs_off(&self) -> Vec<String> {
        packs_off(self.lobby.as_ref(), self.mine()).unwrap_or_default()
    }

    /// Players the host's game waits for while the host is in the world.
    pub fn waiting_for(&self) -> Vec<String> {
        let Some(l) = self.lobby.as_ref().filter(|_| self.started) else { return Vec::new() };
        if l.players.iter().any(|p| p.id == HOST_PEER && p.state != PlayerState::InWorld) {
            return Vec::new();
        }
        let ids = lobby::expected(l);
        l.players.iter().filter(|p| ids.contains(&p.id)).map(|p| p.name.clone()).collect()
    }
}

/// The packs `p` loses under the plan of `l`; `None` while unknown.
pub fn packs_off(l: Option<&Lobby>, p: Option<&LobbyPlayer>) -> Option<Vec<String>> {
    Some(l?.packs.as_ref()?.disabled_for(p?.packs.as_ref()?))
}

pub struct Gui {
    pub globals: Globals,
    pub cfg: Config,
    /// The located installation, or why there is none.
    pub app: Result<Arc<App>, String>,
    /// Read with the saves, not per frame.
    version: String,
    own_packs: Vec<String>,
    pub tab: Tab,
    pub saves: Vec<SaveInfo>,
    /// Names the game shows for the saves, read once per state of the file.
    names: HashMap<(PathBuf, SystemTime), Option<String>>,
    /// Slot of the save to share.
    pub save: Option<String>,
    pub found: Vec<Found>,
    pub searching: bool,
    last_search: Option<Instant>,
    /// `None` until the first look is done.
    pub findings: Option<Vec<Finding>>,
    pub checking: bool,
    /// Repairs are running: no session and no exit meanwhile.
    pub fixing: bool,
    last_check: Option<Instant>,
    /// What the last "fix all" could not do or only asked for.
    pub fix_notes: Vec<String>,
    /// A newer version of this program.
    pub update: Option<Release>,
    pub installing: Option<Arc<Installing>>,
    pub dialog: Option<Dialog>,
    pub question: Option<Question>,
    /// Counts the questions, to tell one from the next.
    pub question_no: u64,
    pub session: Option<Session>,
    pub log: Vec<String>,
    pub log_open: bool,
    /// Port to listen on; `None` is the usual one (tests use any free one).
    pub port: Option<u16>,
    /// Close the program once the session has ended.
    pub quit: Option<Instant>,
    /// A newer launcher took over.
    replaced: bool,
    /// The program may close now.
    pub may_close: bool,
    events: Receiver<Event>,
    done_tx: Sender<Done>,
    done: Receiver<Done>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// What the automatic search finds. In the test sandbox nothing real is looked at.
fn search_install() -> Option<sims4friends_doctor::Install> {
    if crate::system::LauncherSystem::from_env().is_sandbox() {
        return None;
    }
    sims4friends_doctor::locate(&Default::default()).ok()
}

fn locate(globals: &Globals) -> Result<Arc<App>, String> {
    App::new(globals.clone()).map(Arc::new).map_err(|e| ui::window_text(&format!("{e:#}")))
}

impl Gui {
    pub fn new(globals: Globals, cfg: Config, events: Receiver<Event>, wake: Arc<dyn Fn() + Send + Sync>) -> Gui {
        let (done_tx, done) = channel();
        let app = locate(&globals);
        let mut gui = Gui {
            tab: if cfg.mode == "join" { Tab::Join } else { Tab::Host },
            globals,
            cfg,
            app,
            version: String::new(),
            own_packs: Vec::new(),
            saves: Vec::new(),
            names: HashMap::new(),
            save: None,
            found: Vec::new(),
            searching: false,
            last_search: None,
            findings: None,
            checking: false,
            fixing: false,
            last_check: None,
            fix_notes: Vec::new(),
            update: None,
            installing: None,
            dialog: None,
            question: None,
            question_no: 0,
            session: None,
            log: Vec::new(),
            log_open: false,
            port: None,
            quit: None,
            replaced: false,
            may_close: false,
            events,
            done_tx,
            done,
            wake,
        };
        if gui.cfg.name.trim().is_empty() {
            gui.cfg.name = default_name();
        }
        gui.cfg.name = clean_name(&gui.cfg.name);
        gui.reload_saves();
        if gui.app.is_err() {
            gui.open_settings();
        }
        gui
    }

    /// Runs `work` on a thread of its own and takes its result later.
    fn background(&self, work: impl FnOnce() -> Option<Done> + Send + 'static) {
        let (tx, wake) = (self.done_tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            if let Some(done) = work() {
                let _ = tx.send(done);
                wake();
            }
        });
    }

    pub fn reload_saves(&mut self) {
        self.version = self.app.as_ref().map(|a| a.game_version()).unwrap_or_default();
        self.own_packs = self.app.as_ref().map(|a| play::own_packs(a).all()).unwrap_or_default();
        self.saves = self.app.as_ref().map(|a| saves::list(&a.install)).unwrap_or_default();
        for s in &self.saves {
            self.names.entry((s.path.clone(), s.modified)).or_insert_with(|| savename::display_name(&s.path));
        }
        if !self.saves.iter().any(|s| Some(&s.slot) == self.save.as_ref()) {
            self.save = self.saves.first().map(|s| s.slot.clone());
        }
    }

    /// What the game calls this save, else its slot.
    pub fn save_title<'a>(&'a self, s: &'a SaveInfo) -> &'a str {
        self.names.get(&(s.path.clone(), s.modified)).and_then(|n| n.as_deref()).unwrap_or(&s.slot)
    }

    // ------------------------------------------------------------- every frame

    /// Takes in everything that happened since the last frame.
    pub fn update(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.take(event);
        }
        while let Ok(done) = self.done.try_recv() {
            match done {
                Done::Found(found) => {
                    self.searching = false;
                    self.found = found;
                }
                Done::Checked(findings) => {
                    self.checking = false;
                    self.findings = Some(findings);
                }
                Done::Fixed(notes, findings) => {
                    self.checking = false;
                    self.fixing = false;
                    self.fix_notes = notes;
                    self.findings = Some(findings);
                }
                Done::Update(release) => self.update = Some(release),
                Done::Installed(result) => {
                    self.installing = None;
                    self.dialog = None;
                    match result {
                        Ok(true) => self.hand_over(),
                        Ok(false) => {}
                        Err(text) => self.dialog = Some(Dialog::Message(t!("The update did not work"), text)),
                    }
                }
                Done::Folder(which, path) => {
                    if let Some(Dialog::Settings(draft)) = &mut self.dialog {
                        let path = path.display().to_string();
                        match which {
                            Folder::Game => draft.game_dir = path,
                            Folder::User => draft.user_dir = path,
                        }
                    }
                }
            }
        }
        if self.session.as_ref().and_then(|s| s.thread.as_ref()).is_some_and(|t| t.is_finished()) {
            self.session_ended();
        }
        if self.session.is_none() {
            if self.quit.is_some() && !self.fixing && self.installing.is_none() {
                self.may_close = true;
            }
            let due = |last: Option<Instant>, every: Duration| last.is_none_or(|t| t.elapsed() >= every);
            if due(self.last_check, CHECK_EVERY) {
                self.check();
                self.reload_saves();
            }
            if self.tab == Tab::Join && due(self.last_search, SEARCH_EVERY) {
                self.search();
            }
        }
        // A session that does not end (a connection attempt that hangs) does
        // not keep the program open for ever.
        if self.quit.is_some_and(|t| t.elapsed() >= Duration::from_secs(12)) {
            self.may_close = true;
        }
    }

    pub fn take(&mut self, event: Event) {
        match event {
            Event::Line(text) => self.note_line(text),
            Event::Alert(text) => {
                self.note_line(text.clone());
                if let Some(s) = &mut self.session {
                    if !s.alerts.contains(&text) {
                        s.alerts.push(text);
                    }
                }
            }
            Event::Question(q) => {
                self.question = Some(q);
                self.question_no += 1;
            }
            Event::Replaced => self.hand_over(),
            event => {
                let Some(s) = &mut self.session else { return };
                match event {
                    Event::Lobby { lobby, me } => {
                        if !lobby.locked {
                            s.started = false;
                        }
                        if !lobby.started && std::mem::replace(&mut s.round_live, lobby.locked && lobby.started) {
                            s.started = false; // the round is over, the host starts it again
                            s.no_game = false;
                        }
                        s.round_live = lobby.locked && lobby.started;
                        s.me = me;
                        if lobby.players.iter().any(|p| p.id == me && p.state != PlayerState::Syncing) {
                            s.progress = None;
                        }
                        s.lobby = Some(lobby);
                    }
                    Event::Hosting { addresses } => s.addresses = addresses,
                    Event::Progress { what, done, total } => s.progress = Some((what, done, total)),
                    Event::Mods(news) => s.mods = Some(news),
                    Event::FailedMods(mods) => s.failed_mods = mods,
                    Event::Knock { id, name, address } => s.knocks.push((id, name, address)),
                    Event::KnockOver(id) => s.knocks.retain(|k| k.0 != id),
                    Event::NoGame(missing) => s.no_game = missing,
                    Event::Reload(text) => s.reload = text,
                    Event::Started => s.started = true,
                    Event::RoundOver => {
                        s.started = false;
                        s.no_game = false;
                    }
                    Event::Load { save, steam_asks, resume } => {
                        s.load = save;
                        s.steam_asks = steam_asks;
                        s.resume = resume;
                    }
                    Event::Disconnected => {
                        s.lobby = None;
                        s.progress = None;
                    }
                    _ => {}
                }
            }
        }
    }

    /// Another launcher has taken over and has the settings now.
    fn hand_over(&mut self) {
        self.replaced = true;
        self.quit = Some(Instant::now());
        ui::request_stop();
    }

    fn note_line(&mut self, text: String) {
        self.log.push(text);
        if self.log.len() > LOG_LINES {
            self.log.drain(..LOG_LINES / 10);
        }
    }

    // ---------------------------------------------------------------- sessions

    /// The host from the list that the typed address belongs to.
    pub fn chosen_host(&self) -> Option<&Found> {
        let wanted = joining::parse_ip(&self.cfg.join_addr)?;
        self.found.iter().find(|f| f.addr == wanted)
    }

    pub fn choose_host(&mut self, n: usize) {
        if let Some(f) = self.found.get(n) {
            self.cfg.join_addr = shown_address(f);
        }
    }

    pub fn can_host(&self) -> bool {
        self.app.is_ok() && self.session.is_none() && !self.fixing && self.installing.is_none()
    }

    pub fn can_join(&self) -> bool {
        self.app.is_ok()
            && self.session.is_none()
            && !self.fixing
            && self.installing.is_none()
            && !self.cfg.join_addr.trim().is_empty()
    }

    pub fn host(&mut self) {
        let Ok(app) = self.app.clone() else { return };
        self.cfg.mode = "host".into();
        let args = HostArgs {
            name: Some(self.cfg.name.clone()),
            no_save: self.save.is_none(),
            save: self.save.clone(),
            port: self.port,
            ..HostArgs::default()
        };
        self.run_session(Session::new(Role::Host), move || hosting::run(&app, args));
    }

    pub fn join(&mut self) {
        let Ok(app) = self.app.clone() else { return };
        self.cfg.mode = "join".into();
        let args = JoinArgs {
            addr: self.cfg.join_addr.trim().to_string(),
            name: Some(self.cfg.name.clone()),
            code: None,
            sync_mods: self.cfg.sync_mods,
            no_launch: false,
        };
        self.run_session(Session::new(Role::Client), move || joining::run(&app, args));
    }

    fn run_session(&mut self, mut session: Session, work: impl FnOnce() -> anyhow::Result<i32> + Send + 'static) {
        if self.session.is_some() {
            return;
        }
        // Typed in on the start page.
        self.cfg.name = clean_name(&self.cfg.name);
        self.save_config();
        self.log.clear();
        self.dialog = None;
        self.question = None;
        ui::new_session();
        let wake = self.wake.clone();
        session.thread = std::thread::Builder::new()
            .name("sims4friends-session".into())
            .spawn(move || {
                // Also wakes the window if the work panics.
                struct Wake(Arc<dyn Fn() + Send + Sync>);
                impl Drop for Wake {
                    fn drop(&mut self) {
                        let wake = self.0.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(50));
                            wake();
                        });
                    }
                }
                let _wake = Wake(wake);
                work()
            })
            .ok();
        if session.thread.is_none() {
            self.dialog = Some(Dialog::Message(t!("That did not work"), t!("Windows could not start a new thread.")));
            return;
        }
        self.session = Some(session);
    }

    fn session_ended(&mut self) {
        let Some(mut s) = self.session.take() else { return };
        // What it said last may have arrived just now.
        self.session = Some(Session::new(s.role));
        while let Ok(event) = self.events.try_recv() {
            self.take(event);
        }
        s.alerts.extend(self.session.take().map(|s| s.alerts).unwrap_or_default());
        self.question = None;
        if matches!(self.dialog, Some(Dialog::Leave { .. })) {
            self.dialog = None;
        }
        let error = match s.thread.take().map(|t| t.join()) {
            Some(Ok(Ok(0))) | None => None,
            Some(Ok(Ok(_))) => Some(s.alerts.last().cloned().unwrap_or_else(|| t!("Unknown error."))),
            Some(Ok(Err(e))) => Some(ui::window_text(&format!("{e:#}"))),
            Some(Err(_)) => Some(t!("Internal error. The log is next to the settings.")),
        };
        if let Some(text) = error.filter(|_| !s.leaving && self.quit.is_none()) {
            let text = text.strip_prefix(&t!("Error: {error}", error = "")).unwrap_or(&text).to_string();
            self.dialog = Some(Dialog::Message(t!("That did not work"), text));
        }
        // Versions, mods and saves may have changed.
        self.last_check = None;
    }

    /// Whether leaving would pull somebody out of a game.
    fn leaving_hurts(&self) -> bool {
        let others = |s: &Session| {
            let l = s.lobby.as_ref()?;
            Some(l.players.iter().any(|p| p.id != s.me && p.detail != sims4friends_net::host::LOST_TEXT))
        };
        self.session.as_ref().is_some_and(|s| !s.leaving && others(s).unwrap_or(false))
    }

    pub fn ask_to_leave(&mut self, quit: bool) {
        if self.leaving_hurts() {
            self.dialog = Some(Dialog::Leave { quit });
        } else {
            self.leave(quit);
        }
    }

    pub fn leave(&mut self, quit: bool) {
        self.dialog = None;
        if quit {
            self.save_config();
            self.quit.get_or_insert_with(Instant::now);
            self.stop_installing();
        }
        if let Some(s) = &mut self.session {
            s.leaving = true;
            ui::request_stop();
        }
    }

    /// Lets the player who asked first in, or not.
    pub fn admit(&mut self, yes: bool) {
        let Some(s) = self.session.as_mut().filter(|s| !s.knocks.is_empty()) else { return };
        let (id, ..) = s.knocks.remove(0);
        ui::type_command(&format!("{} {id}", if yes { "admit" } else { "refuse" }));
    }

    pub fn answer(&mut self, yes: bool) {
        if let Some(q) = self.question.take() {
            let _ = q.answer.send(yes);
        }
    }

    // ---------------------------------------------------- settings and checks

    pub fn open_settings(&mut self) {
        let (game, user) = match &self.app {
            Ok(app) => (app.install.game_dir.display().to_string(), app.install.user_dir.display().to_string()),
            Err(_) => (self.cfg.game_dir.clone(), self.cfg.user_dir.clone()),
        };
        self.dialog = Some(Dialog::Settings(SettingsDraft {
            name: self.cfg.name.clone(),
            language: sims4friends_lang::current(),
            opened: (game.clone(), user.clone()),
            game_dir: game,
            user_dir: user,
            update_search: !self.cfg.no_update_search,
        }));
    }

    /// Fills both folders with what the search finds.
    pub fn search_folders(&mut self) {
        let found = search_install();
        let Some(Dialog::Settings(draft)) = &mut self.dialog else { return };
        if let Some(i) = found {
            draft.game_dir = i.game_dir.display().to_string();
            draft.user_dir = i.user_dir.display().to_string();
        } else {
            draft.game_dir.clear();
            draft.user_dir.clear();
        }
    }

    pub fn save_settings(&mut self) {
        let Some(Dialog::Settings(draft)) = self.dialog.take() else { return };
        self.cfg.name = clean_name(&draft.name);
        if self.cfg.no_update_search == draft.update_search {
            self.cfg.no_update_search = !draft.update_search;
            self.update = None;
            self.look_for_update();
        }
        if draft.language != sims4friends_lang::current() {
            self.cfg.language = draft.language.code().into();
            sims4friends_lang::set(draft.language);
            // Also beats a language given on the command line.
            std::env::remove_var(crate::config::ENV_LANG);
        }
        // Only folders changed here are kept, and those the search finds by
        // itself are not pinned: they may move with an update of the game.
        let (game, user) = (draft.game_dir.trim(), draft.user_dir.trim());
        if (game, user) != (draft.opened.0.as_str(), draft.opened.1.as_str()) {
            let auto = search_install();
            let found = auto.as_ref().map(|i| (i.game_dir.display().to_string(), i.user_dir.display().to_string()));
            let dir = |typed: &str| Some(typed).filter(|t| !t.is_empty()).map(PathBuf::from);
            if game != draft.opened.0 {
                self.cfg.game_dir = if found.as_ref().is_some_and(|f| f.0 == game) { String::new() } else { game.into() };
                // Also beats a folder given on the command line.
                self.globals.game_dir = dir(game);
            }
            if user != draft.opened.1 {
                self.cfg.user_dir = if found.as_ref().is_some_and(|f| f.1 == user) { String::new() } else { user.into() };
                self.globals.user_dir = dir(user);
            }
        }
        self.save_config();
        self.app = locate(&self.globals);
        self.reload_saves();
        self.findings = None;
        self.last_check = None;
        if let Err(text) = &self.app {
            self.dialog = Some(Dialog::Message(t!("Folder not found"), text.clone()));
        }
    }

    fn save_config(&self) {
        if !self.replaced {
            self.cfg.save();
        }
    }

    pub fn pick_folder(&self, which: Folder, start: &str) {
        let start = PathBuf::from(start);
        self.background(move || {
            let dialog = rfd::FileDialog::new().set_title(match which {
                Folder::Game => t!("Choose the game folder"),
                Folder::User => t!("Choose The Sims 4 folder in Documents"),
            });
            let dialog = if start.is_dir() { dialog.set_directory(start) } else { dialog };
            dialog.pick_folder().map(|p| Done::Folder(which, p))
        });
    }

    pub fn search(&mut self) {
        self.last_search = Some(Instant::now());
        let sandbox = self.app.as_ref().map(|a| a.sandbox()).unwrap_or(true);
        if self.searching || sandbox {
            return;
        }
        self.searching = true;
        self.background(|| Some(Done::Found(discover::probe(Duration::from_millis(1500)))));
    }

    pub fn check(&mut self) {
        self.last_check = Some(Instant::now());
        let Ok(app) = self.app.clone() else { return };
        if self.checking {
            return;
        }
        self.checking = true;
        self.background(move || {
            let ctx = app.doctor_ctx(Role::Host, None);
            Some(Done::Checked(sims4friends_doctor::diagnose(&app.install, &ctx)))
        });
    }

    pub fn open_checks(&mut self) {
        self.fix_notes.clear();
        self.dialog = Some(Dialog::Checks);
        self.check();
    }

    /// "Fix all": the player asked for it, so Windows may ask for
    /// administrator rights.
    pub fn fix_all(&mut self) {
        let Ok(app) = self.app.clone() else { return };
        if self.checking {
            return;
        }
        let fixes: Vec<Fix> = checks::fixable(self.findings.as_deref().unwrap_or_default());
        self.checking = true;
        self.fixing = true;
        self.background(move || {
            let mut ctx = app.doctor_ctx(Role::Host, sims4friends_doctor::modinstall::installed_config(&app.install));
            ctx.allow_elevation = true;
            let mut notes = Vec::new();
            for fix in &fixes {
                if crate::doctor_cmd::must_wait_for_game_exit(fix, ctx.system.game_running()) {
                    notes.push(t!("Please quit The Sims 4 first, otherwise the game overwrites the setting."));
                    continue;
                }
                if let Err(e) = sims4friends_doctor::apply(&app.install, fix, &ctx) {
                    notes.push(format!("{e:#}"));
                }
            }
            // The firewall rule appears only after Windows has asked.
            if fixes.iter().any(|f| f.only_requests()) && !app.sandbox() {
                std::thread::sleep(Duration::from_secs(4));
            }
            Some(Done::Fixed(notes, sims4friends_doctor::diagnose(&app.install, &ctx)))
        });
    }

    // ---------------------------------------------------------------- updates

    /// Looks for a newer version. Nothing is shown if that does not work, for
    /// example without internet.
    pub fn look_for_update(&self) {
        let sandbox = crate::system::LauncherSystem::from_env().is_sandbox();
        if sandbox || self.cfg.no_update_search || self.session.is_some() {
            return;
        }
        let Some(place) = Place::of_project() else { return };
        self.background(move || match place.newer_than(env!("CARGO_PKG_VERSION")) {
            Ok(release) => release.map(Done::Update),
            Err(e) => {
                log::info!("no look for updates: {e:#}");
                None
            }
        });
    }

    /// The player wants the new version: fetches it, puts it in place of this
    /// program and starts it.
    pub fn install_update(&mut self) {
        let Some(release) = self.update.clone().filter(|_| self.session.is_none() && !self.fixing && self.installing.is_none()) else {
            return;
        };
        let (Some(place), Ok(exe)) = (Place::of_project(), std::env::current_exe()) else { return };
        self.save_config();
        let state = Arc::new(Installing::default());
        self.installing = Some(state.clone());
        let mut args = self.globals.to_args();
        args.push("gui".into());
        let wake = self.wake.clone();
        self.background(move || {
            let fetched = place.fetch(&release, &mut |n| {
                state.done.store(n, Ordering::Relaxed);
                wake();
                !state.stop.load(Ordering::Relaxed)
            });
            let result = fetched.and_then(|fetched| match fetched {
                Some(fetched) => update::install(&exe, &release, &fetched, &args).map(|()| true),
                None => Ok(false),
            });
            Some(Done::Installed(result.map_err(|e| format!("{e:#}"))))
        });
    }

    pub fn stop_installing(&self) {
        if let Some(i) = &self.installing {
            i.stop.store(true, Ordering::Relaxed);
        }
    }

    /// The version of the game here; empty while unknown.
    pub fn game_version(&self) -> &str {
        &self.version
    }

    /// Number of packs the player owns as far as known.
    pub fn own_pack_count(&self) -> usize {
        self.own_packs.len()
    }

    /// The codes of the packs the player owns as far as known.
    pub fn own_packs(&self) -> &[String] {
        &self.own_packs
    }
}

/// How an address is shown: without the usual port.
pub fn shown_address(f: &Found) -> String {
    if f.addr.port() == DEFAULT_PORT {
        f.addr.ip().to_string()
    } else {
        f.addr.to_string()
    }
}
