//! Fixtures shared by the unit tests: a fake install in a temp dir and a fake [`System`].

use crate::sys::{FirewallRule, System};
use crate::{Ctx, Install};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const RESOURCE_CFG_FIXTURE: &[u8] = crate::RESOURCE_CFG.as_bytes();

/// Records everything instead of touching the machine.
pub struct FakeSystem {
    pub running: Mutex<bool>,
    pub firewall: Mutex<FirewallRule>,
    pub urls: Mutex<Vec<String>>,
    pub spawned: Mutex<Vec<(PathBuf, Vec<OsString>)>>,
    pub elevated: Mutex<Vec<(String, String)>>,
    pub ea_app: Mutex<Option<PathBuf>>,
    pub fail_open: Mutex<bool>,
    pub now: Mutex<SystemTime>,
}

impl Default for FakeSystem {
    fn default() -> Self {
        FakeSystem {
            running: Mutex::new(false),
            firewall: Mutex::new(FirewallRule::Present),
            urls: Mutex::new(Vec::new()),
            spawned: Mutex::new(Vec::new()),
            elevated: Mutex::new(Vec::new()),
            ea_app: Mutex::new(None),
            fail_open: Mutex::new(false),
            // 2026-12-13 18:06:30 UTC
            now: Mutex::new(UNIX_EPOCH + Duration::from_secs(1_797_185_190)),
        }
    }
}

impl System for FakeSystem {
    fn now(&self) -> SystemTime {
        *self.now.lock().unwrap()
    }
    fn game_running(&self) -> bool {
        *self.running.lock().unwrap()
    }
    fn firewall_rule(&self, _rule_name: &str, _program: &Path) -> FirewallRule {
        *self.firewall.lock().unwrap()
    }
    fn open_url(&self, url: &str) -> io::Result<()> {
        if *self.fail_open.lock().unwrap() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no handler"));
        }
        self.urls.lock().unwrap().push(url.to_string());
        Ok(())
    }
    fn spawn(&self, program: &Path, args: &[OsString]) -> io::Result<()> {
        self.spawned.lock().unwrap().push((program.to_path_buf(), args.to_vec()));
        Ok(())
    }
    fn spawn_elevated(&self, program: &str, args: &str) -> io::Result<()> {
        self.elevated.lock().unwrap().push((program.to_string(), args.to_string()));
        Ok(())
    }
    fn ea_app_path(&self) -> Option<PathBuf> {
        self.ea_app.lock().unwrap().clone()
    }
}

pub fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

pub fn write_with_mtime(path: &Path, data: &[u8], mtime: SystemTime) {
    write(path, data);
    let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(mtime).unwrap();
}

pub fn game_version_txt(version: &str) -> Vec<u8> {
    let mut v = (version.len() as u32).to_le_bytes().to_vec();
    v.extend_from_slice(version.as_bytes());
    v
}

pub fn acf(state_flags: u32, buildid: &str, target: &str) -> String {
    format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"1222670\"\n\t\"StateFlags\"\t\t\"{state_flags}\"\n\t\"buildid\"\t\t\"{buildid}\"\n\t\"BytesToDownload\"\t\t\"1000\"\n\t\"BytesDownloaded\"\t\t\"250\"\n\t\"TargetBuildID\"\t\t\"{target}\"\n\t\"InstalledDepots\"\n\t{{\n\t\t\"1222671\"\n\t\t{{\n\t\t\t\"manifest\"\t\t\"1\"\n\t\t}}\n\t}}\n}}\n"
    )
}

pub fn default_ini(version: &str) -> String {
    format!("[Config]\r\nfoo = 1\r\n\r\n[Version]\r\ncdsversion = 49.0\r\ngameversion = {version}\r\ncodeversion = 1.300.000.258\r\n")
}

pub const OPTIONS_OK: &[u8] = b"[options]\r\nedgescrolling = 1\r\n\r\nscriptmodsenabled = 1\r\nmodsdisabled = 0\r\nlanguage = de-DE\r\n";

/// A healthy fake installation: game dir, user dir "Die Sims 4" with Options.ini,
/// Mods + Resource.cfg, GameVersion.txt, saves folder.
pub struct Fixture {
    pub tmp: tempfile::TempDir,
    pub game_dir: PathBuf,
    pub user_dir: PathBuf,
    pub sys: Arc<FakeSystem>,
    pub launcher: PathBuf,
}

impl Fixture {
    fn build(game_dir_rel: &str, version: &str) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        // Canonical root so path comparisons are stable.
        let root = tmp.path().to_path_buf();
        let game_dir = root.join(game_dir_rel);
        write(&game_dir.join("Game").join("Bin").join("Default.ini"), default_ini(version).as_bytes());
        let user_dir = root.join("Docs").join("Electronic Arts").join("Die Sims 4");
        write(&user_dir.join("Options.ini"), OPTIONS_OK);
        write(&user_dir.join("GameVersion.txt"), &game_version_txt(version));
        write(&user_dir.join("Mods").join("Resource.cfg"), RESOURCE_CFG_FIXTURE);
        std::fs::create_dir_all(user_dir.join("saves")).unwrap();
        let launcher = root.join("launcher").join("sims4friends.exe");
        write(&launcher, b"launcher");
        Fixture { tmp, game_dir, user_dir, sys: Arc::new(FakeSystem::default()), launcher }
    }

    pub fn steam(version: &str) -> Fixture {
        let fx = Fixture::build("SteamLibrary/steamapps/common/The Sims 4", version);
        fx.set_acf(4, "27241311", "27241311");
        fx
    }

    pub fn ea(version: &str) -> Fixture {
        let fx = Fixture::build("EA Games/The Sims 4", version);
        std::fs::create_dir_all(fx.game_dir.join("__Installer")).unwrap();
        fx
    }

    pub fn root(&self) -> &Path {
        self.tmp.path()
    }

    pub fn set_acf(&self, state_flags: u32, buildid: &str, target: &str) {
        write(
            &self.root().join("SteamLibrary").join("steamapps").join("appmanifest_1222670.acf"),
            acf(state_flags, buildid, target).as_bytes(),
        );
    }

    pub fn set_game_version(&self, version: &str) {
        write(&self.game_dir.join("Game").join("Bin").join("Default.ini"), default_ini(version).as_bytes());
    }

    pub fn install(&self) -> Install {
        Install::from_dirs(&self.game_dir, &self.user_dir)
    }

    pub fn mods(&self) -> PathBuf {
        self.user_dir.join("Mods")
    }

    /// A context that never touches the machine.
    pub fn ctx(&self) -> Ctx {
        Ctx { launcher_exe: Some(self.launcher.clone()), system: self.sys.clone(), ..Ctx::default() }
    }
}
