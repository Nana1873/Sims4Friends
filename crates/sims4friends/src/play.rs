//! Getting into the shared game: which packs this player owns, and what
//! happens on "start" (back up the save, start the game through Steam or
//! tell the player what to do).

use crate::app::App;
use crate::autoload;
use crate::config;
use crate::gui;
use crate::lobby::{OwnLine, OwnPacks};
use crate::packnames;
use crate::starts::Starts;
use crate::ui::{self, say};
use anyhow::Context;
use sims4friends_doctor::launch::{self, LaunchPlan};
use sims4friends_doctor::{packs, savename, saves, Platform, System};
use sims4friends_lang::t;
use sims4friends_net::ipc::Bridge;
use sims4friends_proto::{ModHello, ModState, PackPlan};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

/// The packs this player owns as far as known now.
pub fn own_packs(app: &App) -> OwnPacks {
    for dir in config::state_dirs(app.sandbox()) {
        if let Some(known) = packs::last_known(&dir) {
            return OwnPacks { confirmed: Some(known), guessed: packs::last_guessed(&dir) };
        }
    }
    OwnPacks { confirmed: None, guessed: packs::installed_folders(&app.install.game_dir) }
}

/// Keeps what the running game confirmed for the next run. Best effort.
fn remember_packs(app: &App, own: &OwnPacks) {
    for dir in config::state_dirs(app.sandbox()) {
        let _ = std::fs::create_dir_all(&dir);
        match packs::remember(&dir, own.confirmed.as_deref().unwrap_or_default(), &own.guessed) {
            Ok(()) => return,
            Err(e) => log::debug!("pack cache not written to {}: {e:#}", dir.display()),
        }
    }
}

/// What the player was told about the packs of the running game.
#[derive(Debug, Default)]
pub struct PackWarnings {
    /// On although the plan switches them off.
    wrong: Vec<String>,
    /// Most packs are missing.
    lost: bool,
}

/// A loss of most packs is believed once it has lasted this long.
const LOSS_IS_REAL_AFTER: Duration = Duration::from_secs(24 * 3600);

/// Takes the packs the running game reported: what the player owns from now
/// on (remembered for the next run). If most packs are suddenly gone, what
/// was known stays, or the next round would switch them off for everybody;
/// the player is warned instead. Returns the text for the game.
pub fn packs_reported(
    app: &App,
    own: &mut OwnPacks,
    starts: &mut Starts,
    reported: &[String],
    told: &mut PackWarnings,
) -> Option<String> {
    starts.reported(reported);
    let gone = own.sudden_loss(reported, starts.switched_off());
    if !gone.is_empty() {
        let dirs = config::state_dirs(app.sandbox());
        if !packs::loss_lasted(&dirs, SystemTime::now(), LOSS_IS_REAL_AFTER) {
            if std::mem::replace(&mut told.lost, true) {
                return None;
            }
            let text = t!(
                "The game runs without {count} of your packs: {packs}. Please do not save, or their content is lost from the save. \
                 Close the game and check whether the packs are still installed.",
                count = gone.len(),
                packs = packnames::list(&gone, 3)
            );
            ui::alert(format!("! {text}"));
            return Some(text);
        }
    }
    *own = own.after_report(reported, starts.switched_off());
    remember_packs(app, own);
    None
}

/// The packs to switch off under `plan`. Counted are also packs the player
/// has only a folder of (bought since the game last reported) and those
/// switched off for an earlier start.
fn packs_to_switch_off(app: &App, plan: Option<&PackPlan>, own: &OwnPacks, starts: &Starts) -> Vec<String> {
    let Some(plan) = plan else { return Vec::new() };
    let folders = packs::installed_folders(&app.install.game_dir);
    plan.disabled_for(&packs::clean(&[own.all().as_slice(), &folders, starts.switched_off()].concat()))
}

/// Warns if the running game has packs on that the plan of the locked lobby
/// switches off and `told` does not have them yet. Returns the text for
/// the game if there is something new to say.
pub fn warn_about_packs(app: &App, plan: Option<&PackPlan>, reported: &[String], told: &mut PackWarnings) -> Option<String> {
    let wrong = plan.map(|p| p.disabled_for(reported)).unwrap_or_default();
    if wrong == told.wrong {
        return None;
    }
    told.wrong = wrong.clone();
    if wrong.is_empty() {
        return None;
    }
    let text = t!(
        "The running game has packs on that not everybody in this round has: {packs}. That can get the round out of \
         sync. Please close it without saving and start again without these packs.",
        packs = short_list(&wrong)
    );
    say(format!("! {text}"));
    say(format!("  {}", launch::instructions(&app.install, &wrong)));
    Some(text)
}

/// How often the launcher looks whether the game runs.
pub fn game_check_interval(app: &App) -> Duration {
    if app.sandbox() {
        Duration::from_millis(200)
    } else {
        Duration::from_secs(3)
    }
}

/// The shared save as it lies on this machine.
pub struct LocalSave {
    pub path: PathBuf,
    /// Slot name without `.save` (a name of this machine, not the host's).
    pub slot: String,
}

/// Buttons in the game's main menu, shown with `sims4friends_lang::in_game`.
// lang: "Resume Game"
pub const RESUME: &str = "Resume Game";
// lang: "Load Game"
pub const LOAD: &str = "Load Game";

impl LocalSave {
    /// "Multiplayer New 01" of 14.12.26 - 16:33: what the game's own list
    /// shows for it, since that list does not show slots.
    pub fn in_words(&self) -> String {
        self.name_in_game().unwrap_or_else(|| format!("{}.save", self.slot))
    }

    fn name_in_game(&self) -> Option<String> {
        let name = savename::display_name(&self.path)?;
        let date = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok().and_then(gui::game_date);
        Some(match date {
            Some(date) => t!("“{name}” of {date}", name, date),
            None => t!("“{name}”", name),
        })
    }
}

/// A few pack codes are named, many are a list nobody reads.
fn short_list(codes: &[String]) -> String {
    const NAMED: usize = 8;
    match codes.len() {
        n if n > NAMED => t!("{codes} and {count} more", codes = codes[..NAMED].join(", "), count = n - NAMED),
        _ => codes.join(", "),
    }
}

/// How to start the game here. In the test sandbox the Steam client is only
/// looked for in the fixture's Steam library, never in the real registry.
fn launch_plan(app: &App, disabled: &[String]) -> LaunchPlan {
    if !app.sandbox() {
        return launch::plan(&app.install, disabled);
    }
    let steam = match &app.install.platform {
        Platform::Steam { library, .. } => Some(library.join(launch::STEAM_EXE)).filter(|p| p.is_file()),
        _ => None,
    };
    launch::plan_with(&app.install, disabled, steam.as_deref())
}

/// What to click in the game. With `resume` the game's own button opens the
/// shared save in its household; it shows its list instead if the save was
/// last written with a pack that is missing here.
fn load_hint(save: Option<&LocalSave>, resume: bool) -> String {
    let shown = |s: &LocalSave| match s.name_in_game() {
        Some(name) => t!("{slot}.save, in the game {name}", slot = &s.slot, name),
        None => format!("{}.save", s.slot),
    };
    match save {
        Some(s) if crate::autoload::available() && resume => t!(
            "Your household loads by itself. If not: in the main menu click “{button}”, that opens your household \
             directly: {save}. If the list of saves comes instead, load this one there.",
            button = sims4friends_lang::in_game(RESUME),
            save = shown(s)
        ),
        Some(s) if resume => t!(
            "In the game then click “{button}”, that opens your household directly: {save}. If the list of saves \
             comes instead, load this one there.",
            button = sims4friends_lang::in_game(RESUME),
            save = shown(s)
        ),
        Some(s) => t!("In the game then load the shared save under “{button}”: {save}.", button = sims4friends_lang::in_game(LOAD), save = shown(s)),
        None => t!("In the game then load the same save as the host."),
    }
}

/// Copies what the game could damage when it runs without some packs: the
/// shared save or, if there is none, every save of the player.
fn back_up(app: &App, save: Option<&LocalSave>) -> anyhow::Result<()> {
    let paths: Vec<PathBuf> = match save {
        Some(s) => vec![s.path.clone()],
        None => saves::list(&app.install).into_iter().map(|s| s.path).collect(),
    };
    for path in paths {
        let copy = saves::backup_before_pack_change(&app.install, &path, SystemTime::now())?;
        say(t!("  Backup of the save (in case the game removes something without these packs): {path}", path = copy.display()));
    }
    Ok(())
}

/// Copies every save of the player before the game is updated: what the new
/// version has written, the old one may not open any more.
pub fn back_up_all(app: &App) -> anyhow::Result<()> {
    let all = saves::list(&app.install);
    for save in &all {
        if ui::stopped() {
            anyhow::bail!(t!("Cancelled."));
        }
        saves::backup_before_pack_change(&app.install, &save.path, SystemTime::now())
            .context(t!("The saves could not be backed up; so the game is not updated"))?;
    }
    if !all.is_empty() {
        say(t!("  {count} saves backed up in {path}.", count = all.len(), path = app.install.user_dir.join(saves::BACKUP_DIR).display()));
    }
    Ok(())
}

/// This player and the game here, the same for the host and everybody else.
pub struct OwnGame {
    /// The player's lobby line, with what counts of the round here.
    pub line: OwnLine,
    /// The last start of the game on this machine.
    pub starts: Starts,
    watch: GameWatch,
    /// What the player was told about the packs of the running game.
    told: PackWarnings,
}

impl OwnGame {
    pub fn new(app: &App) -> OwnGame {
        OwnGame {
            line: OwnLine { packs: own_packs(app), ..Default::default() },
            starts: Starts::load(app.sandbox()),
            watch: GameWatch::default(),
            told: PackWarnings::default(),
        }
    }

    /// To be called regularly; returns whether the game runs.
    pub fn look(&mut self, app: &App) -> bool {
        let running = self.line.mod_connected || app.system.game_running();
        self.starts.observe(running);
        self.watch.look(app, running);
        self.line.no_game = self.watch.missing;
        self.note_world();
        running
    }

    fn note_world(&mut self) {
        self.line.was_in_world |= self.line.started && self.line.in_world;
    }

    pub fn mod_connected(&mut self, bridge: &Bridge, hello: &ModHello) {
        say(t!("The mod in the game is connected (version {version}).", version = &hello.mod_version));
        self.line.mod_connected = true;
        self.starts.observe(true);
        autoload::connected(bridge);
    }

    /// `plan`: the packs of the locked lobby.
    pub fn mod_state(&mut self, app: &App, bridge: &Bridge, state: ModState, plan: Option<&PackPlan>) {
        log::debug!("mod state: in world {}, slot {:?}, packs {:?}", state.in_world, state.slot_name, state.packs);
        self.line.in_world = state.in_world;
        self.line.left_world = state.left_world;
        self.line.travelling = state.travelling;
        self.note_world();
        autoload::reported(&state);
        failed_mods(&mut self.line.failed_mods, state.failed_mods);
        if let Some(reported) = state.packs {
            if let Some(text) = packs_reported(app, &mut self.line.packs, &mut self.starts, &reported, &mut self.told) {
                bridge.notice(&text);
            }
            if let Some(text) = warn_about_packs(app, plan, &reported, &mut self.told) {
                bridge.notice(&text);
            }
        }
    }

    pub fn mod_gone(&mut self) {
        say(t!("The mod in the game is not connected any more (game closed?)."));
        self.line.mod_connected = false;
        self.line.in_world = false;
        self.line.travelling = false;
        self.told = PackWarnings::default();
    }

    /// Starts the game for the locked lobby, see [`start_game`].
    pub fn start(&mut self, app: &App, plan: Option<&PackPlan>, save: Option<&LocalSave>, no_launch: bool) {
        let by_us = start_game(app, plan, &self.line.packs, &mut self.starts, save, no_launch);
        self.watch.begin(by_us);
        self.line.no_game = false;
    }

    /// The round is over: the next start of the game is a new one.
    pub fn round_over(&mut self) {
        self.line.round_over();
        self.starts.new_round();
        self.watch.begin(false);
    }
}

/// Watches whether the game that Sims4Friends started runs, and goes on running.
#[derive(Debug, Default)]
struct GameWatch {
    /// When it was started, or last seen running since.
    last: Option<Instant>,
    seen: bool,
    missing: bool,
}

impl GameWatch {
    /// The game was started, or ran already. `false`: the player starts it by hand.
    fn begin(&mut self, by_us: bool) {
        *self = GameWatch { last: by_us.then(Instant::now), ..GameWatch::default() };
        ui::emit(ui::Event::NoGame(false));
    }

    /// To be called regularly; tells the player when the game does not come up or went away.
    fn look(&mut self, app: &App, running: bool) {
        // Steam may ask back or update first; the game may restart itself right away.
        let (coming_up, gone) = if app.sandbox() { (3, 1) } else { (90, 20) };
        if self.step(running, Duration::from_secs(if self.seen { gone } else { coming_up })) {
            log::info!("game missing: {} (seen before: {})", self.missing, self.seen);
            ui::emit(ui::Event::NoGame(self.missing));
            if self.missing {
                if self.seen {
                    say(t!("The Sims 4 is not running any more."));
                } else {
                    say(t!("The Sims 4 is not running. Is Steam asking something or updating right now?"));
                }
                ui::console_only(t!("  Otherwise type “again”, then Sims4Friends starts the game once more."));
            }
        }
    }

    /// Whether `missing` changed.
    fn step(&mut self, running: bool, patience: Duration) -> bool {
        let Some(last) = self.last else { return false };
        if running {
            if !self.seen {
                log::info!("the game runs");
            }
            self.last = Some(Instant::now());
            self.seen = true;
        }
        let missing = !running && last.elapsed() >= patience;
        std::mem::replace(&mut self.missing, missing) != missing
    }
}

/// Carries out the start of the locked lobby on this machine: works out the
/// packs to switch off under `plan`, backs up the save first if any, then
/// starts the game through Steam (unless `no_launch`) or tells the player
/// exactly what to do. The packs switched off are remembered in `starts`.
/// Returns whether Sims4Friends can start it here (or it runs already).
fn start_game(
    app: &App,
    plan: Option<&PackPlan>,
    own: &OwnPacks,
    starts: &mut Starts,
    save: Option<&LocalSave>,
    no_launch: bool,
) -> bool {
    let running = app.system.game_running();
    // A running game may show an older save on its button, or be writing this one.
    let resume = !running
        && save.is_some_and(|s| match saves::bring_to_front(&app.install, &s.path) {
            Ok(()) => true,
            Err(e) => {
                log::warn!("save not brought to front: {e:#}");
                false
            }
        });
    ui::emit(ui::Event::Load { save: save.map(LocalSave::in_words), steam_asks: false, resume });
    let disabled = packs_to_switch_off(app, plan, own, starts);
    if running {
        say(t!("The Sims 4 is running already – Sims4Friends does not start it again."));
        // Off already if this is a repeated start signal for the running game.
        let restart = !disabled.iter().all(|p| starts.switched_off().contains(p));
        starts.after_restart(restart.then_some(disabled.as_slice()));
        if restart {
            if let Err(e) = back_up(app, save) {
                say(t!("! The backup of the save failed: {error}", error = format!("{e:#}")));
                say(t!("  Please back up the folder “saves” yourself before you start the game without these packs."));
            }
            if !no_launch && matches!(launch_plan(app, &disabled), LaunchPlan::Start { .. }) {
                ui::alert(t!(
                    "  Packs can only be switched off when the game starts. For this round these would have to be off: {packs}. \
                     Close the game. Then the host gives the start signal once more (unlock, lock, start), \
                     and Sims4Friends starts it without these packs.",
                    packs = packnames::list(&disabled, 6)
                ));
                say(t!("  Or by hand: {instructions}", instructions = launch::instructions(&app.install, &disabled)));
            } else {
                ui::alert(t!(
                    "  Packs can only be switched off when the game starts. For this round these would have to be off: {packs}. \
                     For that close the game and start it again like this: {instructions}",
                    packs = short_list(&disabled),
                    instructions = launch::instructions(&app.install, &disabled)
                ));
            }
        } else if !disabled.is_empty() {
            say(t!("  These packs are switched off for the round already: {packs}.", packs = disabled.join(", ")));
        }
        say(format!("  {}", load_hint(save, resume)));
        return !no_launch && matches!(launch_plan(app, &disabled), LaunchPlan::Start { .. });
    }
    if !no_launch && starts.on_its_way(&disabled) {
        say(t!("Sims4Friends has only just started The Sims 4 and is still waiting for the game – it is not started again."));
        say(t!(
            "  If Steam asks, click “Continue” there. If nothing happens even after a few minutes: {instructions}",
            instructions = launch::instructions(&app.install, &disabled)
        ));
        say(format!("  {}", load_hint(save, resume)));
        return true;
    }
    starts.begin(&disabled, false);
    if !disabled.is_empty() {
        say(t!(
            "For this round {count} pack(s) stay off for you that not everybody has: {packs}.",
            count = disabled.len(),
            packs = disabled.join(", ")
        ));
        if let Err(e) = back_up(app, save) {
            // Without a copy the game is not started with packs switched off.
            say(t!("! The backup of the save failed: {error}", error = format!("{e:#}")));
            ui::alert(t!(
                "  So Sims4Friends does not start the game itself. {instructions}",
                instructions = launch::instructions(&app.install, &disabled)
            ));
            say(format!("  {}", load_hint(save, resume)));
            return false;
        }
    }
    let mut by_us = false;
    if no_launch {
        say(t!(
            "The game is not started automatically (--no-launch). {instructions}",
            instructions = launch::instructions(&app.install, &disabled)
        ));
    } else {
        let plan = launch_plan(app, &disabled);
        let log = std::env::var_os(launch::ENV_TEST_LAUNCH_LOG).filter(|v| !v.is_empty()).map(PathBuf::from);
        // Noted before Steam is asked, so that it holds whatever happens next.
        by_us = matches!(plan, LaunchPlan::Start { .. });
        starts.begin(&disabled, by_us);
        log::debug!("start: {plan:?}, own packs {own:?}, running {running}, resume {resume}");
        match launch::start_with(&plan, log.as_deref(), app.system.as_ref()) {
            Ok(()) => {
                match plan {
                    LaunchPlan::Start { .. } => {
                        say(plan.text());
                        ui::emit(ui::Event::Load { save: save.map(LocalSave::in_words), steam_asks: !disabled.is_empty(), resume });
                        if resume && !app.sandbox() {
                            crate::autoload::spawn();
                        }
                    }
                    LaunchPlan::Manual { .. } => ui::alert(plan.text()),
                }
                if matches!(plan, LaunchPlan::Start { .. }) && !disabled.is_empty() {
                    say(t!("  Steam may ask about the launch options: click “Continue” there."));
                }
            }
            Err(e) => {
                starts.begin(&disabled, false);
                ui::alert(format!("! {e:#} {}", launch::instructions(&app.install, &disabled)));
            }
        }
    }
    say(format!("  {}", load_hint(save, resume)));
    by_us
}

/// The local save of a slot name that Sims4Friends itself chose (never a name from the network).
pub fn local_save(app: &App, slot: &str) -> LocalSave {
    LocalSave { path: app.install.saves_dir().join(format!("{slot}.save")), slot: slot.to_string() }
}

/// The game reported which script mods it could not load: told once per change.
fn failed_mods(own: &mut Vec<String>, reported: Vec<String>) {
    if *own == reported {
        return;
    }
    if !reported.is_empty() {
        say(t!("Mods the game could not load: {files}", files = reported.join(", ")));
    }
    ui::emit(ui::Event::FailedMods(reported.clone()));
    *own = reported;
}
