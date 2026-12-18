//! The player's settings and last answers, kept in a small JSON file next to the
//! executable (or, if that folder is not writable, in the user's config folder).

use serde::{Deserialize, Serialize};
use sims4friends_lang::Language;
use std::path::PathBuf;

/// Overrides the location of the settings file.
pub const ENV_CONFIG: &str = "SIMS4FRIENDS_CONFIG";
/// Overrides the chosen language (`en`, `de`).
pub const ENV_LANG: &str = "SIMS4FRIENDS_LANG";
const FILE_NAME: &str = "sims4friends-settings.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// `host` or `join`.
    pub mode: String,
    pub name: String,
    pub join_addr: String,
    pub sync_mods: bool,
    /// Folders chosen by the player; empty means "search".
    pub game_dir: String,
    pub user_dir: String,
    /// `en` or `de`; empty means the language of the system.
    pub language: String,
    /// Do not look for a newer version at the start.
    pub no_update_search: bool,
    /// The developer switch: test tools on this PC may ask the game (`app::ENV_TEST_CHANNEL` does the same).
    pub test_channel: bool,
}

fn candidates() -> Vec<PathBuf> {
    if let Some(p) = std::env::var_os(ENV_CONFIG).filter(|p| !p.is_empty()) {
        return vec![PathBuf::from(p)];
    }
    let mut out = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        out.push(dir.join(FILE_NAME));
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    if let Some(base) = base {
        out.push(base.join("Sims4Friends").join(FILE_NAME));
    }
    out
}

/// Renames the files of versions up to 0.4 (called S4Together) and up to 0.3
/// (German names).
pub fn take_over_old_names() {
    use sims4friends_doctor::util::take_over;
    for dir in state_dirs(crate::system::LauncherSystem::from_env().is_sandbox()) {
        if dir.file_name().is_some_and(|n| n == "Sims4Friends") {
            take_over(&dir.with_file_name("S4Together"), &dir);
        }
        for (old, new) in [
            ("s4together-settings.json", FILE_NAME),
            ("s4together-einstellungen.json", FILE_NAME),
            ("s4together-packs-off.json", crate::starts::FILE),
            ("s4together-packs-aus.json", crate::starts::FILE),
            ("s4together-packs.json", sims4friends_doctor::packs::CACHE_FILE),
            ("s4together-log.txt", crate::gui::LOG_FILE),
            ("s4together-protokoll.txt", crate::gui::LOG_FILE),
            ("s4together-log-before.txt", crate::gui::LOG_BEFORE),
            ("s4together-protokoll-vorher.txt", crate::gui::LOG_BEFORE),
        ] {
            take_over(&dir.join(old), &dir.join(new));
        }
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let player = name
                .to_str()
                .and_then(|n| n.strip_prefix("s4together-log-from-").or_else(|| n.strip_prefix("s4together-protokoll-von-")));
            if let Some(player) = player {
                take_over(&entry.path(), &dir.join(format!("{}{player}", crate::sharelog::PREFIX)));
            }
        }
    }
}

/// Folders for small state files kept next to the settings (e.g. the pack
/// cache), in the same order of preference as the settings file. In the test
/// sandbox only an explicit [`ENV_CONFIG`] counts, so tests never write next
/// to the test binary.
pub fn state_dirs(sandbox: bool) -> Vec<PathBuf> {
    if sandbox && std::env::var_os(ENV_CONFIG).filter(|p| !p.is_empty()).is_none() {
        return Vec::new();
    }
    let mut out: Vec<PathBuf> = candidates().into_iter().filter_map(|p| p.parent().map(|d| d.to_path_buf())).collect();
    out.dedup();
    out
}

/// The language to start with: command line, environment, settings, system.
/// In the test sandbox nothing depends on the machine: English.
pub fn language(wanted: Option<&str>) -> Language {
    let env = std::env::var(ENV_LANG).ok();
    if let Some(l) = wanted.and_then(Language::from_code).or_else(|| env.as_deref().and_then(Language::from_code)) {
        return l;
    }
    if crate::system::LauncherSystem::from_env().is_sandbox() {
        return Language::English;
    }
    Config::load().chosen_language()
}

impl Config {
    /// The language of the settings, else the system's.
    pub fn chosen_language(&self) -> Language {
        Language::from_code(&self.language).unwrap_or_else(sims4friends_lang::of_system)
    }

    pub fn load() -> Config {
        for path in candidates() {
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(cfg) = serde_json::from_slice(&bytes) {
                    log::debug!("settings loaded from {}", path.display());
                    return cfg;
                }
            }
        }
        Config::default()
    }

    /// Best effort; returns where the file was written.
    pub fn save(&self) -> Option<PathBuf> {
        let sandbox = crate::system::LauncherSystem::from_env().is_sandbox();
        if state_dirs(sandbox).is_empty() {
            return None;
        }
        let json = serde_json::to_vec_pretty(self).ok()?;
        for path in candidates() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if sims4friends_doctor::util::write_atomic(&path, &json).is_ok() {
                log::debug!("settings saved to {}", path.display());
                return Some(path);
            }
        }
        None
    }
}
