//! sims4friends-doctor: finds the game and the user folder, reads versions, detects
//! problems and fixes them, installs the mod, triggers game updates, swaps the
//! launcher executable, manages save slots and the mod inventory, knows the
//! owned packs and starts the game through Steam for a session.
//!
//! Rules this crate keeps:
//! * Game files are never modified or copied. Updates are only *triggered*
//!   through Steam / the EA app and then waited for.
//! * The third-party multiplayer mod is detected by file name only; its files
//!   are never opened, only moved (renamed) into a quarantine folder and back.
//! * Nothing is deleted except regenerated caches and Sims4Friends's own leftovers;
//!   every edited file gets a backup first.

mod diagnose;
pub mod gameupdate;
pub mod launch;
pub mod modinstall;
pub mod modlist;
pub mod options;
pub mod packs;
pub mod savename;
pub mod saves;
pub mod selfupdate;
pub mod steam;
pub mod sys;
pub mod util;

#[cfg(test)]
pub(crate) mod testutil;

pub use diagnose::{
    apply, conflict_entries, diagnose, firewall_add_command, firewall_remove_command, is_conflict_name, restore_conflicts, take_over_old_names,
    Ctx, Finding, Fix, Severity, QUARANTINE_DIR, RESOURCE_CFG,
};
pub use launch::LaunchPlan;
pub use packs::PackSource;
pub use saves::SaveWatch;
pub use sys::{FirewallRule, RealSystem, System};

use anyhow::{anyhow, bail, Result};
use sims4friends_lang::{t, Language};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Steam app id of The Sims 4.
pub const STEAM_APPID: u32 = 1_222_670;

/// Where the game was installed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Platform {
    /// Installed in a Steam library (`<library>/steamapps/common/...`).
    Steam { library: PathBuf, appid: u32 },
    /// Installed through the EA app / Origin.
    Ea,
    Unknown,
}

impl Platform {
    /// The value for `sims4friends_proto::Identity::platform`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Platform::Steam { .. } => "steam",
            Platform::Ea => "ea",
            Platform::Unknown => "unknown",
        }
    }
}

/// A located installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// Game install folder (contains `Game/Bin`).
    pub game_dir: PathBuf,
    /// User folder below `Documents/Electronic Arts` (localized name).
    pub user_dir: PathBuf,
    /// `<user_dir>/Mods`.
    pub mods_dir: PathBuf,
    pub platform: Platform,
}

impl Install {
    /// Builds an `Install` from known folders; the platform is detected from the layout.
    pub fn from_dirs(game_dir: impl Into<PathBuf>, user_dir: impl Into<PathBuf>) -> Install {
        let game_dir = game_dir.into();
        let user_dir = user_dir.into();
        Install { platform: detect_platform(&game_dir), mods_dir: user_dir.join("Mods"), game_dir, user_dir }
    }

    /// The language the game runs in, if it is one with texts here. `system`:
    /// also ask the registry, which the game itself goes by.
    pub fn game_language(&self, system: bool) -> Option<Language> {
        let chosen = if system { registry_locale() } else { None };
        chosen.as_deref().and_then(Language::from_code).or_else(|| match &self.platform {
            Platform::Steam { library, appid } => match steam::read_manifest(library, *appid)?.language.as_str() {
                "german" => Some(Language::German),
                "english" => Some(Language::English),
                _ => None,
            },
            _ => None,
        })
    }

    pub fn options_ini(&self) -> PathBuf {
        self.user_dir.join("Options.ini")
    }

    pub fn saves_dir(&self) -> PathBuf {
        self.user_dir.join("saves")
    }
}

/// Explicit locations; anything left `None` is detected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    /// Game install folder.
    pub game_dir: Option<PathBuf>,
    /// User folder (the one containing `Options.ini`, `Mods`, `saves`).
    pub user_dir: Option<PathBuf>,
    /// The `Electronic Arts` folder to search for the user folder instead of
    /// `<Documents>/Electronic Arts`.
    pub ea_docs_dir: Option<PathBuf>,
}

/// One folder below `Electronic Arts` that looks like a Sims 4 user folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserDirCandidate {
    pub path: PathBuf,
    /// Modification time of its `Options.ini`; `None` if it has none (stale / never used).
    pub options_modified: Option<SystemTime>,
}

/// All user-folder candidates directly below `ea_root`, best first: folders with
/// an `Options.ini` by descending modification time, then folders that merely
/// look like a user folder (have `saves` or `Mods`) by name.
pub fn user_dir_candidates(ea_root: &Path) -> Vec<UserDirCandidate> {
    let mut out = Vec::new();
    let rd = match std::fs::read_dir(ea_root) {
        Ok(rd) => rd,
        Err(_) => return out,
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let options_modified = std::fs::metadata(path.join("Options.ini")).ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok());
        if options_modified.is_some() || path.join("saves").is_dir() || path.join("Mods").is_dir() {
            out.push(UserDirCandidate { path, options_modified });
        }
    }
    // Other EA games (e.g. The Sims 3) keep an Options.ini here too. Every
    // localized Sims 4 folder name contains a "4"; prefer those when present.
    let is_ts4 = |c: &UserDirCandidate| c.path.file_name().map(|n| n.to_string_lossy().contains('4')).unwrap_or(false);
    if out.iter().any(is_ts4) {
        out.retain(is_ts4);
    }
    out.sort_by(|a, b| match (a.options_modified, b.options_modified) {
        (Some(x), Some(y)) => y.cmp(&x).then_with(|| a.path.cmp(&b.path)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.path.cmp(&b.path),
    });
    out
}

/// The live user folder below `ea_root`: the one with the most recently modified `Options.ini`.
pub fn resolve_user_dir(ea_root: &Path) -> Result<PathBuf> {
    user_dir_candidates(ea_root).into_iter().next().map(|c| c.path).ok_or_else(|| {
        anyhow!(
            "{}",
            t!("No user folder of The Sims 4 found in {path}. Please start the game once and quit it again.", path = ea_root.display())
        )
    })
}

/// `true` if `dir` looks like a Sims 4 install folder.
pub fn is_game_dir(dir: &Path) -> bool {
    dir.join("Game").join("Bin").join("Default.ini").is_file() || dir.join("Game").join("Bin").join("TS4_x64.exe").is_file()
}

/// Detects the store from the folder layout only (Steam is checked first: a
/// Steam install also carries EA registry keys and an `__Installer` folder).
pub fn detect_platform(game_dir: &Path) -> Platform {
    if let Some(common) = game_dir.parent() {
        if let Some(steamapps) = common.parent() {
            let is_layout = common.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case("common")).unwrap_or(false)
                && steamapps.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case("steamapps")).unwrap_or(false);
            if is_layout && steamapps.join(format!("appmanifest_{STEAM_APPID}.acf")).is_file() {
                if let Some(library) = steamapps.parent() {
                    return Platform::Steam { library: library.to_path_buf(), appid: STEAM_APPID };
                }
            }
        }
    }
    if game_dir.join("__Installer").is_dir() {
        return Platform::Ea;
    }
    Platform::Unknown
}

/// Finds the game and the user folder. `overrides` win over detection.
pub fn locate(overrides: &Overrides) -> Result<Install> {
    let game_dir = match &overrides.game_dir {
        Some(dir) => {
            if !dir.is_dir() {
                bail!("{}", t!("The given game folder {path} does not exist.", path = dir.display()));
            }
            dir.clone()
        }
        None => detect_game_dir().ok_or_else(|| {
            anyhow!("{}", t!("The Sims 4 was not found. Please give the game folder with --game-dir."))
        })?,
    };
    let user_dir = match &overrides.user_dir {
        Some(dir) => {
            if !dir.is_dir() {
                bail!("{}", t!("The given user folder {path} does not exist.", path = dir.display()));
            }
            dir.clone()
        }
        None => {
            let ea_root = match &overrides.ea_docs_dir {
                Some(dir) => dir.clone(),
                None => sys::documents_dir()
                    .ok_or_else(|| anyhow!("{}", t!("Could not find the Documents folder.")))?
                    .join("Electronic Arts"),
            };
            resolve_user_dir(&ea_root)?
        }
    };
    Ok(Install::from_dirs(game_dir, user_dir))
}

/// Registry (`Install Dir`), then every Steam library.
fn detect_game_dir() -> Option<PathBuf> {
    registry_game_dir().filter(|d| is_game_dir(d)).or_else(steam_game_dir)
}

fn registry_game_dir() -> Option<PathBuf> {
    let dir = registry_value("Install Dir")?;
    Some(PathBuf::from(dir.trim_end_matches(['\\', '/'])))
}

/// `de_DE`, `en_US` ...
fn registry_locale() -> Option<String> {
    registry_value("Locale")
}

#[cfg(windows)]
fn registry_value(name: &str) -> Option<String> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    use winreg::RegKey;
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        if let Ok(key) = hklm.open_subkey_with_flags("SOFTWARE\\Maxis\\The Sims 4", KEY_READ | view) {
            if let Some(value) = key.get_value::<String, _>(name).ok().filter(|v| !v.trim().is_empty()) {
                return Some(value.trim().to_string());
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn registry_value(_: &str) -> Option<String> {
    None
}

/// Steam installation folders known to the system (registry on Windows).
#[cfg(windows)]
pub(crate) fn steam_roots() -> Vec<PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY};
    use winreg::RegKey;
    let mut roots = Vec::new();
    if let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags("SOFTWARE\\Valve\\Steam", KEY_READ | KEY_WOW64_32KEY) {
        if let Ok(p) = key.get_value::<String, _>("InstallPath") {
            roots.push(PathBuf::from(p));
        }
    }
    if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Valve\\Steam") {
        if let Ok(p) = key.get_value::<String, _>("SteamPath") {
            roots.push(PathBuf::from(p));
        }
    }
    roots
}

/// Steam installation folders known to the system (registry on Windows).
#[cfg(not(windows))]
pub(crate) fn steam_roots() -> Vec<PathBuf> {
    std::env::var_os("HOME")
        .map(|h| {
            let h = PathBuf::from(h);
            vec![h.join(".steam/steam"), h.join(".local/share/Steam"), h.join("Library/Application Support/Steam")]
        })
        .unwrap_or_default()
}

fn steam_game_dir() -> Option<PathBuf> {
    for root in steam_roots() {
        let mut libraries = vec![root.clone()];
        if let Ok(bytes) = std::fs::read(root.join("steamapps").join("libraryfolders.vdf")) {
            libraries.extend(steam::parse_library_folders(&String::from_utf8_lossy(&bytes)));
        }
        for lib in libraries {
            if steam::manifest_path(&lib, STEAM_APPID).is_file() {
                let dir = lib.join("steamapps").join("common").join("The Sims 4");
                if is_game_dir(&dir) {
                    return Some(dir);
                }
            }
        }
    }
    None
}

/// Extracts `gameversion` from the `[Version]` section of a `Default.ini`.
pub fn parse_default_ini_version(text: &str) -> Option<String> {
    let mut in_version = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_version = t.eq_ignore_ascii_case("[version]");
            continue;
        }
        if in_version {
            if let Some((k, v)) = t.split_once('=') {
                if k.trim().eq_ignore_ascii_case("gameversion") {
                    let v = v.trim();
                    if !v.is_empty() {
                        return Some(v.to_string());
                    }
                }
            }
        }
    }
    None
}

/// The installed game version from `Game/Bin/Default.ini` (`[Version] gameversion`).
pub fn game_version(i: &Install) -> Option<String> {
    let bytes = std::fs::read(i.game_dir.join("Game").join("Bin").join("Default.ini")).ok()?;
    parse_default_ini_version(&String::from_utf8_lossy(&bytes))
}

/// The Steam build id from the app manifest; `None` for other stores.
pub fn game_build(i: &Install) -> Option<String> {
    match &i.platform {
        Platform::Steam { library, appid } => {
            steam::read_manifest(library, *appid).map(|m| m.buildid).filter(|b| !b.is_empty())
        }
        _ => None,
    }
}

/// Parses the user folder's `GameVersion.txt`: a 4-byte little-endian length
/// followed by that many ASCII bytes. Falls back to the printable tail.
pub fn parse_game_version_txt(data: &[u8]) -> Option<String> {
    let valid = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.') && s.chars().any(|c| c.is_ascii_digit());
    if data.len() >= 4 {
        let len = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
        if len > 0 && data.len() >= 4 + len {
            if let Ok(s) = std::str::from_utf8(&data[4..4 + len]) {
                let s = s.trim();
                if valid(s) {
                    return Some(s.to_string());
                }
            }
        }
    }
    // Plain text or damaged prefix: take the longest run of digits and dots.
    let text: String = data.iter().map(|&b| if b.is_ascii_digit() || b == b'.' { b as char } else { ' ' }).collect();
    text.split_whitespace().filter(|s| valid(s) && s.contains('.')).max_by_key(|s| s.len()).map(|s| s.to_string())
}

/// The version the game wrote into `<user_dir>/GameVersion.txt` when it last
/// ran. May be older than [`game_version`] right after an update.
pub fn last_run_game_version(i: &Install) -> Option<String> {
    parse_game_version_txt(&std::fs::read(i.user_dir.join("GameVersion.txt")).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use std::time::Duration;

    #[test]
    fn default_ini_version() {
        let text = "[Other]\ngameversion = 9.9\n[Version]\r\ncdsversion = 49.0\r\ngameversion = 1.130.84.1020\r\ncodeversion = 1.300.000.258\r\n[Next]\ngameversion = 0\n";
        assert_eq!(parse_default_ini_version(text).as_deref(), Some("1.130.84.1020"));
        assert_eq!(parse_default_ini_version("[Version]\ncodeversion = 1\n"), None);
    }

    #[test]
    fn binary_game_version_txt() {
        let mut data = vec![0x0d, 0, 0, 0];
        data.extend_from_slice(b"1.130.84.1020");
        assert_eq!(parse_game_version_txt(&data).as_deref(), Some("1.130.84.1020"));
        // plain text variant and damaged prefix
        assert_eq!(parse_game_version_txt(b"1.99.305.1020\r\n").as_deref(), Some("1.99.305.1020"));
        let mut bad = vec![0xff, 0xff, 0, 0];
        bad.extend_from_slice(b"1.2.3.4");
        assert_eq!(parse_game_version_txt(&bad).as_deref(), Some("1.2.3.4"));
        assert_eq!(parse_game_version_txt(b""), None);
        assert_eq!(parse_game_version_txt(&[4, 0, 0, 0, b'a', b'b', b'c', b'd']), None);
    }

    #[test]
    fn locate_with_overrides_steam() {
        let fx = Fixture::steam("1.130.84.1020");
        let i = locate(&Overrides { game_dir: Some(fx.game_dir.clone()), user_dir: Some(fx.user_dir.clone()), ea_docs_dir: None }).unwrap();
        assert_eq!(i.game_dir, fx.game_dir);
        assert_eq!(i.mods_dir, fx.user_dir.join("Mods"));
        assert_eq!(i.platform, Platform::Steam { library: fx.root().join("SteamLibrary"), appid: STEAM_APPID });
        assert_eq!(i.platform.as_str(), "steam");
        assert_eq!(game_version(&i).as_deref(), Some("1.130.84.1020"));
        assert_eq!(game_build(&i).as_deref(), Some("27241311"));
        assert_eq!(last_run_game_version(&i).as_deref(), Some("1.130.84.1020"));
    }

    #[test]
    fn platform_ea_and_unknown() {
        let fx = Fixture::ea("1.130.84.1020");
        assert_eq!(fx.install().platform, Platform::Ea);
        assert_eq!(game_build(&fx.install()), None);
        assert_eq!(game_version(&fx.install()).as_deref(), Some("1.130.84.1020"));
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(detect_platform(dir.path()), Platform::Unknown);
        // steamapps layout without a manifest is not Steam
        let g = dir.path().join("steamapps").join("common").join("The Sims 4");
        std::fs::create_dir_all(&g).unwrap();
        assert_eq!(detect_platform(&g), Platform::Unknown);
    }

    #[test]
    fn locate_rejects_missing_override_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let err = locate(&Overrides { game_dir: Some(dir.path().join("nope")), user_dir: None, ea_docs_dir: None }).unwrap_err();
        assert!(err.to_string().contains("does not exist"));
    }

    #[test]
    fn localized_user_dir_newest_options_wins() {
        let fx = Fixture::steam("1.0.0.0");
        let ea = fx.root().join("Docs").join("Electronic Arts");
        let de = ea.join("Die Sims 4");
        let en = ea.join("The Sims 4");
        let fr = ea.join("Les Sims 4");
        for d in [&de, &en, &fr] {
            std::fs::create_dir_all(d.join("saves")).unwrap();
        }
        std::fs::create_dir_all(ea.join("Unrelated Game")).unwrap();
        let now = SystemTime::now();
        // "The Sims 4" is stale (saves only), "Les Sims 4" has an old Options.ini.
        write_with_mtime(&fr.join("Options.ini"), b"[options]\r\n", now - Duration::from_secs(90 * 86_400));
        write_with_mtime(&de.join("Options.ini"), b"[options]\r\n", now - Duration::from_secs(60));

        let cands = user_dir_candidates(&ea);
        assert_eq!(cands.iter().map(|c| c.path.clone()).collect::<Vec<_>>(), vec![de.clone(), fr.clone(), en.clone()]);
        assert!(cands[2].options_modified.is_none());
        assert_eq!(resolve_user_dir(&ea).unwrap(), de);

        let i = locate(&Overrides { game_dir: Some(fx.game_dir.clone()), user_dir: None, ea_docs_dir: Some(ea.clone()) }).unwrap();
        assert_eq!(i.user_dir, de);

        // Now the English folder becomes the live one.
        write_with_mtime(&en.join("Options.ini"), b"[options]\r\n", now);
        assert_eq!(resolve_user_dir(&ea).unwrap(), en);

        // Another EA game with an even newer Options.ini must not win.
        write_with_mtime(&ea.join("Die Sims 3").join("Options.ini"), b"[options]\r\n", now + Duration::from_secs(60));
        assert_eq!(resolve_user_dir(&ea).unwrap(), en);
        assert_eq!(user_dir_candidates(&ea).len(), 3);
    }

    #[test]
    fn user_dir_missing_is_a_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Something")).unwrap();
        let err = resolve_user_dir(dir.path()).unwrap_err().to_string();
        assert!(err.contains("user folder"), "{err}");
        // A lone folder without Options.ini but with saves is still accepted.
        std::fs::create_dir_all(dir.path().join("The Sims 4").join("saves")).unwrap();
        assert_eq!(resolve_user_dir(dir.path()).unwrap(), dir.path().join("The Sims 4"));
    }
}

#[cfg(test)]
mod real_machine {
    use super::*;

    /// Read-only probe of the real machine (no fix is applied, nothing is
    /// started). Run by hand: `cargo test -p sims4friends-doctor -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads the real installation; run by hand"]
    fn smoke_read_only() {
        let i = match locate(&Overrides::default()) {
            Ok(i) => i,
            Err(e) => {
                println!("locate: {e}");
                return;
            }
        };
        println!("game_dir  = {}", i.game_dir.display());
        println!("user_dir  = {}", i.user_dir.display());
        println!("platform  = {:?}", i.platform);
        println!("version   = {:?}", game_version(&i));
        println!("build     = {:?}", game_build(&i));
        println!("last run  = {:?}", last_run_game_version(&i));
        println!("running   = {}", gameupdate::game_running());
        println!("saves     = {:?}", saves::list(&i).iter().map(|s| s.slot.clone()).collect::<Vec<_>>());
        for f in diagnose(&i, &Ctx::default()) {
            println!("[{:?}] {} – {}", f.severity, f.id, f.text);
            if let Some(fix) = &f.fix {
                println!("      Fix: {}", fix.describe());
            }
        }
    }
}
