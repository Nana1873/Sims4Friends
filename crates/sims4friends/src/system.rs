//! The launcher's [`System`]: the real machine, or (test sandbox) a harmless stand-in.

use sims4friends_doctor::{FirewallRule, RealSystem, System};
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Environment variable that switches the launcher into the test sandbox:
/// no process, firewall or store access, and both folder overrides are mandatory.
pub const ENV_SANDBOX: &str = "SIMS4FRIENDS_TEST_SANDBOX";
/// Sandbox only: file that receives one line per "store update" request
/// instead of Steam / the EA app being asked.
pub const ENV_UPDATE_MARKER: &str = "SIMS4FRIENDS_TEST_UPDATE_MARKER";

/// Sandbox only: while this file exists, the game counts as running.
pub const ENV_GAME_RUNNING: &str = "SIMS4FRIENDS_TEST_GAME_RUNNING";

pub struct LauncherSystem {
    sandbox: bool,
    marker: Option<PathBuf>,
    game_running_flag: Option<PathBuf>,
}

impl LauncherSystem {
    pub fn from_env() -> LauncherSystem {
        let sandbox = std::env::var_os(ENV_SANDBOX).map(|v| !v.is_empty()).unwrap_or(false);
        let marker = if sandbox { std::env::var_os(ENV_UPDATE_MARKER).map(PathBuf::from) } else { None };
        let game_running_flag = if sandbox { std::env::var_os(ENV_GAME_RUNNING).map(PathBuf::from) } else { None };
        LauncherSystem { sandbox, marker, game_running_flag }
    }

    pub fn is_sandbox(&self) -> bool {
        self.sandbox
    }

    fn mark(&self, what: &str) -> io::Result<()> {
        let path = self
            .marker
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "test sandbox: no store available"))?;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(f, "{what}")
    }
}

impl System for LauncherSystem {
    fn game_running(&self) -> bool {
        if self.sandbox {
            self.game_running_flag.as_ref().map(|f| f.exists()).unwrap_or(false)
        } else {
            RealSystem.game_running()
        }
    }

    fn firewall_rule(&self, rule_name: &str, program: &Path) -> FirewallRule {
        if self.sandbox {
            FirewallRule::Present
        } else {
            RealSystem.firewall_rule(rule_name, program)
        }
    }

    fn open_url(&self, url: &str) -> io::Result<()> {
        if self.sandbox {
            self.mark(url)
        } else {
            RealSystem.open_url(url)
        }
    }

    fn spawn(&self, program: &Path, args: &[OsString]) -> io::Result<()> {
        if self.sandbox {
            self.mark(&program.to_string_lossy())
        } else {
            RealSystem.spawn(program, args)
        }
    }

    fn spawn_elevated(&self, program: &str, args: &str) -> io::Result<()> {
        if self.sandbox {
            Err(io::Error::new(io::ErrorKind::Unsupported, "test sandbox: no administrator rights"))
        } else {
            RealSystem.spawn_elevated(program, args)
        }
    }

    fn ea_app_path(&self) -> Option<PathBuf> {
        if self.sandbox {
            None
        } else {
            RealSystem.ea_app_path()
        }
    }
}
