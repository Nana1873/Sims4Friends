//! State shared by all commands: the located installation, hashes, the
//! system seam, and the helpers every flow needs (mod install, game update).

use crate::config::Config;
use crate::system::LauncherSystem;
use crate::ui::{self, say};
use anyhow::{anyhow, bail, Context, Result};
use sims4friends_doctor::{gameupdate, modinstall, Ctx, Install, Overrides, System};
use sims4friends_lang::t;
use sims4friends_net::addr::{self, IfaceKind};
use sims4friends_net::ipc::{Bridge, ModEvent};
use sims4friends_proto::version::cmp_versions;
use sims4friends_proto::{auth, Identity, ModConfig, Role, BOOTSTRAP_VERSION, DEFAULT_IPC_PORT, PROTO_VERSION};
use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The `.ts4script` built by `build.rs` from `mod/sims4friends_mod`.
pub const MOD_ARCHIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sims4friends.ts4script"));

/// Developer switch, off unless set: test tools may ask the game through the
/// bridge to the mod (`sims4friends_net::ipc`, `tools/gametest/testchannel.py`).
pub const ENV_TEST_CHANNEL: &str = "SIMS4FRIENDS_TEST_CHANNEL";

/// Longest time a game update is waited for.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(3 * 60 * 60);

/// Global command line options.
#[derive(Debug, Clone, Default)]
pub struct Globals {
    pub game_dir: Option<PathBuf>,
    pub user_dir: Option<PathBuf>,
    pub ipc_port: Option<u16>,
    pub verbose: u8,
    /// Set by a launcher that just replaced itself: the SHA-256 it had before.
    pub updated_from: Option<String>,
}

impl Globals {
    /// The global options as command line arguments (for restarting after a self-update).
    pub fn to_args(&self) -> Vec<std::ffi::OsString> {
        let mut out: Vec<std::ffi::OsString> = Vec::new();
        if let Some(d) = &self.game_dir {
            out.push("--game-dir".into());
            out.push(d.clone().into());
        }
        if let Some(d) = &self.user_dir {
            out.push("--user-dir".into());
            out.push(d.clone().into());
        }
        if let Some(p) = self.ipc_port {
            out.push("--ipc-port".into());
            out.push(p.to_string().into());
        }
        for _ in 0..self.verbose {
            out.push("-v".into());
        }
        out
    }
}

pub struct App {
    pub globals: Globals,
    pub install: Install,
    pub system: Arc<LauncherSystem>,
    pub exe: PathBuf,
    /// SHA-256 of the running executable.
    pub app_sha256: String,
    /// SHA-256 of the embedded mod archive.
    pub embedded_mod_sha256: String,
    /// The developer switch is on, in the settings or through `ENV_TEST_CHANNEL`.
    pub test_channel: bool,
}

impl App {
    /// Locates the game and hashes the launcher. Fails with a message for the player
    /// when the game or the user folder cannot be found.
    pub fn new(globals: Globals) -> Result<App> {
        let system = Arc::new(LauncherSystem::from_env());
        if system.is_sandbox() && (globals.game_dir.is_none() || globals.user_dir.is_none()) {
            bail!(t!("Test sandbox: --game-dir and --user-dir must both be given."));
        }
        // The command line wins over the settings, those over the search.
        let cfg = if system.is_sandbox() { Config::default() } else { Config::load() };
        let chosen = |dir: &str| Some(dir.trim()).filter(|d| !d.is_empty()).map(PathBuf::from);
        let install = sims4friends_doctor::locate(&Overrides {
            game_dir: globals.game_dir.clone().or_else(|| chosen(&cfg.game_dir)),
            user_dir: globals.user_dir.clone().or_else(|| chosen(&cfg.user_dir)),
            ea_docs_dir: None,
        })?;
        sims4friends_doctor::take_over_old_names(&install);
        sims4friends_lang::set_of_game(install.game_language(!system.is_sandbox()));
        let exe = std::env::current_exe().context(t!("The path of the running program could not be found"))?;
        let file = std::fs::File::open(&exe).with_context(|| t!("{path} could not be read", path = exe.display()))?;
        let app_sha256 = auth::sha256_reader(file).with_context(|| t!("{path} could not be read", path = exe.display()))?;
        log::debug!("launcher {} sha256 {}", exe.display(), app_sha256);
        log::debug!("game dir {}, user dir {}", install.game_dir.display(), install.user_dir.display());
        let test_channel = cfg.test_channel || std::env::var_os(ENV_TEST_CHANNEL).is_some_and(|v| !v.is_empty());
        Ok(App { globals, install, system, exe, app_sha256, embedded_mod_sha256: auth::sha256_hex(MOD_ARCHIVE), test_channel })
    }

    pub fn sandbox(&self) -> bool {
        self.system.is_sandbox()
    }

    /// The store the game came from, for display.
    pub fn platform_text(&self) -> &'static str {
        match self.install.platform {
            sims4friends_doctor::Platform::Steam { .. } => "Steam",
            sims4friends_doctor::Platform::Ea => "EA App",
            // lang: "store unknown"
            sims4friends_doctor::Platform::Unknown => sims4friends_lang::text("store unknown"),
        }
    }

    pub fn game_version(&self) -> String {
        sims4friends_doctor::game_version(&self.install).unwrap_or_default()
    }

    /// What this peer currently is; re-reads the game version and the installed mod.
    pub fn identity(&self, name: &str) -> Identity {
        Identity {
            name: name.to_string(),
            bootstrap: BOOTSTRAP_VERSION,
            proto: PROTO_VERSION,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            app_sha256: self.app_sha256.clone(),
            mod_sha256: modinstall::installed_sha256(&self.install).unwrap_or_else(|| self.embedded_mod_sha256.clone()),
            game_version: self.game_version(),
            game_build: sims4friends_doctor::game_build(&self.install).unwrap_or_default(),
            platform: self.install.platform.as_str().to_string(),
            os: std::env::consts::OS.to_string(),
        }
    }

    /// Names of tunnel interfaces (WireGuard & co.) on this machine.
    pub fn tunnel_names(&self) -> Vec<String> {
        let mut names: Vec<String> =
            addr::list_interfaces().into_iter().filter(|i| i.kind == IfaceKind::Tunnel).map(|i| i.name).collect();
        names.sort();
        names.dedup();
        names
    }

    pub fn doctor_ctx(&self, role: Role, mod_config: Option<ModConfig>) -> Ctx {
        Ctx {
            role,
            embedded_mod: Some(MOD_ARCHIVE.to_vec()),
            mod_config,
            launcher_exe: Some(self.exe.clone()),
            tunnel_interfaces: self.tunnel_names(),
            allow_elevation: false,
            system: self.system.clone(),
        }
    }

    /// Starts the loopback bridge for the in-game mod with a fresh token.
    /// Without an explicit `--ipc-port` a busy default port falls back to a free one
    /// (the mod learns the port from `sims4friends.json`).
    pub fn start_bridge(&self) -> Result<(Bridge, Receiver<ModEvent>, ModConfig)> {
        let token = auth::nonce();
        let test_channel = self.test_channel;
        if test_channel {
            log::info!("test channel on");
        }
        let started = match self.globals.ipc_port {
            Some(port) => Bridge::start(port, token.clone(), test_channel)?,
            None => match Bridge::start(DEFAULT_IPC_PORT, token.clone(), test_channel) {
                Ok(b) => b,
                Err(e) => {
                    log::debug!("default ipc port busy ({e:#}), picking a free one");
                    Bridge::start(0, token.clone(), test_channel)?
                }
            },
        };
        let cfg = ModConfig { ipc_port: started.0.port(), token, language: sims4friends_lang::current().code().into() };
        Ok((started.0, started.1, cfg))
    }

    /// Makes sure the embedded mod and a `sims4friends.json` matching this run are installed.
    pub fn ensure_mod(&self, cfg: &ModConfig) -> Result<()> {
        if !self.install.mods_dir.is_dir() {
            bail!(t!(
                "The Mods folder {path} is missing and could not be created. Please run “sims4friends doctor --fix”.",
                path = self.install.mods_dir.display()
            ));
        }
        modinstall::remove_old_mod(&self.install); // again: the game may have held it at the start
        if modinstall::installed_sha256(&self.install).as_deref() != Some(self.embedded_mod_sha256.as_str()) {
            let dir = modinstall::install(&self.install, MOD_ARCHIVE, cfg)?;
            say(t!("The Sims4Friends mod was installed to {path}.", path = dir.display()));
            if self.system.game_running() {
                say(t!("  Attention: the game is running already – the mod is loaded only after a restart of the game."));
            }
        } else {
            modinstall::write_config(&self.install, cfg)?;
        }
        Ok(())
    }

    /// Asks the store to update the game and waits until at least `want` is
    /// installed. Game files are never touched by Sims4Friends itself. Returns the
    /// installed version. Stops early (with an error) on Ctrl+C.
    pub fn update_game(&self, want: &str) -> Result<String> {
        let have = self.game_version();
        if !have.is_empty() && cmp_versions(&have, want) != Ordering::Less {
            return Ok(have);
        }
        let mut told = false;
        while self.system.game_running() {
            if !told {
                say(t!("  The Sims 4 is still running. Please close the game – only then can it be updated."));
                told = true;
            }
            if !ui::sleep_unless_stopped(Duration::from_secs(3)) {
                bail!(t!("Cancelled."));
            }
        }
        // Only now: what was saved while quitting belongs to it.
        crate::play::back_up_all(self)?;
        if ui::stopped() {
            bail!(t!("Cancelled."));
        }
        match gameupdate::trigger_with(&self.install, self.system.as_ref()) {
            Ok(text) => say(format!("  {text}")),
            // Not fatal: the player can still start the update by hand while we wait.
            Err(e) => say(format!("  {e:#}")),
        }
        let interval = if self.sandbox() { Duration::from_millis(200) } else { gameupdate::POLL_INTERVAL };
        let start = Instant::now();
        let mut last_print: Option<Instant> = None;
        // Remembers across polls whether the store was seen working, so "finished"
        // is only believed once it has held for several looks in a row.
        let mut watch = gameupdate::UpdateWatch::new(want);
        loop {
            let state = watch.poll(&self.install, self.system.as_ref());
            if state.done {
                say(format!("  {}", state.text()));
                return Ok(state.game_version.unwrap_or_default());
            }
            if last_print.map(|t| t.elapsed() >= Duration::from_secs(15)).unwrap_or(true) {
                last_print = Some(Instant::now());
                say(format!("  {}", state.text()));
            }
            if start.elapsed() >= UPDATE_TIMEOUT {
                return Err(anyhow!(t!(
                    "The game update was not done after {minutes} minutes. Please look in Steam or the EA App \
                     and connect again after that.",
                    minutes = start.elapsed().as_secs() / 60
                )));
            }
            if !ui::sleep_unless_stopped(interval) {
                bail!(t!("Cancelled."));
            }
        }
    }

    /// A private scratch folder for this process (downloads, snapshots).
    pub fn work_dir(&self) -> Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!("sims4friends-{}", std::process::id()));
        std::fs::create_dir_all(&dir).with_context(|| t!("Folder {path} could not be created", path = dir.display()))?;
        Ok(dir)
    }

    pub fn remove_work_dir(&self) {
        let dir = std::env::temp_dir().join(format!("sims4friends-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Default player name: the Windows / Unix user name.
pub fn default_name() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| t!("Player"))
}

/// Trims a player name to something that fits into one console line.
pub fn clean_name(name: &str) -> String {
    let cleaned: String = name.trim().chars().filter(|c| !c.is_control()).take(24).collect();
    if cleaned.is_empty() {
        default_name()
    } else {
        cleaned
    }
}

/// Own codes with fewer letters/digits than this get a warning.
const CODE_MIN_SAFE: usize = 16;

/// A warning if a self-chosen room code is too short to resist
/// guessing; `None` if it is long enough.
pub fn room_code_warning(code: &str) -> Option<String> {
    let strength = code.chars().filter(|c| c.is_alphanumeric()).count();
    if strength >= CODE_MIN_SAFE {
        return None;
    }
    Some(t!(
        "Attention: the room code is short ({strength} characters). Whoever records a join in the same network can find out a \
         short code by trying and then pose as the host. Safer: leave out --code \
         (then Sims4Friends asks about everybody) or choose at least {minimum} letters/digits.",
        strength,
        minimum = CODE_MIN_SAFE
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_own_codes_get_a_warning() {
        for weak in ["code", "c", "SECRET-42", "WS5W-VK4A", "----------------------"] {
            let w = room_code_warning(weak).unwrap_or_else(|| panic!("{weak} must warn"));
            assert!(w.contains("short") && w.contains("--code"), "{w}");
        }
        assert!(room_code_warning("sunflower-in-the-garden-42").is_none());
        assert!(room_code_warning("ABCD-EFGH-JKMN-PQRS").is_none());
    }
}
