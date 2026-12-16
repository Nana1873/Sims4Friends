//! Which packs (`EP01`, `GP03`, `SP20`, `FP01`) this player owns.
//!
//! The reliable source is the running game: the mod reports its packs and the
//! launcher keeps the last report in a small cache file ([`remember`],
//! [`last_known`]). Pack folders in the game folder ([`installed_folders`]) are
//! only a fallback: some installations carry folders for packs that are not
//! unlocked.

use crate::util::write_atomic;
use anyhow::{Context, Result};
use sims4friends_lang::t;
use sims4friends_proto::{is_pack_code, normalize_pack};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// File name of the cache, kept in the launcher's configuration folder.
pub const CACHE_FILE: &str = "sims4friends-packs.json";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cache {
    /// Packs the game itself reported at some time.
    #[serde(default)]
    packs: Vec<String>,
    /// Packs only known from their folders that were switched off whenever
    /// the game reported, so it could neither confirm nor rule them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    guessed: Vec<String>,
    /// Since when the game has been running without most of `packs`
    /// (seconds since 1970). Any other report ends that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    missing_since: Option<u64>,
}

/// Upper-cases, drops everything that is not a pack code, sorts and removes duplicates.
pub fn clean(codes: &[String]) -> Vec<String> {
    let mut out: Vec<String> = codes.iter().map(|c| normalize_pack(c)).filter(|c| is_pack_code(c)).collect();
    out.sort();
    out.dedup();
    out
}

/// Pack folders (`EPxx`, `GPxx`, `SPxx`, `FPxx`) directly in the game folder,
/// sorted. Only folder names are looked at; nothing inside them is read.
pub fn installed_folders(game_dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(rd) = std::fs::read_dir(game_dir) {
        for entry in rd.flatten() {
            if entry.path().is_dir() {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    clean(&names)
}

fn cache_path(config_dir: &Path) -> PathBuf {
    config_dir.join(CACHE_FILE)
}

/// Stores the packs the game confirmed and, separately, those that are still
/// a guess (see [`last_guessed`]). Invalid codes are dropped.
pub fn remember(config_dir: &Path, packs: &[String], guessed: &[String]) -> Result<()> {
    write_cache(config_dir, &Cache { packs: clean(packs), guessed: clean(guessed), missing_since: None })
}

fn write_cache(config_dir: &Path, cache: &Cache) -> Result<()> {
    let json = serde_json::to_vec_pretty(cache).context(t!("Could not save the pack list"))?;
    write_atomic(&cache_path(config_dir), &json)
}

/// The game runs without most of the remembered packs. Notes since when, in
/// the first of `dirs` with a cache, and returns whether that was at least
/// `long_enough` ago.
pub fn loss_lasted(dirs: &[PathBuf], now: SystemTime, long_enough: Duration) -> bool {
    let now = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let Some((dir, mut cache)) = dirs.iter().find_map(|d| Some((d, read_cache(d)?))) else { return false };
    match cache.missing_since {
        Some(since) => now.saturating_sub(since) >= long_enough.as_secs(),
        None => {
            cache.missing_since = Some(now);
            if let Err(e) = write_cache(dir, &cache) {
                log::debug!("pack cache not written to {}: {e:#}", dir.display());
            }
            false
        }
    }
}

fn read_cache(config_dir: &Path) -> Option<Cache> {
    serde_json::from_slice(&std::fs::read(cache_path(config_dir)).ok()?).ok()
}

/// The packs the running game reported last time; `None` if never reported or
/// the cache is unreadable. `Some(vec![])` means "base game only".
pub fn last_known(config_dir: &Path) -> Option<Vec<String>> {
    Some(clean(&read_cache(config_dir)?.packs))
}

/// The packs remembered as a guess: the player has their folders, but the
/// game never ran with them while it reported.
pub fn last_guessed(config_dir: &Path) -> Vec<String> {
    read_cache(config_dir).map(|c| clean(&c.guessed)).unwrap_or_default()
}

/// Where [`owned`] got its answer from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackSource {
    /// Last report of the running game (reliable).
    Game,
    /// Folders in the game folder (may list packs that are not unlocked).
    Folders,
}

/// The best known pack list: the game's last report wins over the folders.
pub fn owned(config_dir: &Path, game_dir: &Path) -> (Vec<String>, PackSource) {
    match last_known(config_dir) {
        Some(packs) => (packs, PackSource::Game),
        None => (installed_folders(game_dir), PackSource::Folders),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::write;

    fn codes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn folders_are_pack_codes_only_and_never_read() {
        let dir = tempfile::tempdir().unwrap();
        let g = dir.path();
        for d in ["EP01", "gp03", "SP20", "FP01", "Game", "Data", "EP1", "EP01x", "__Installer", "XP01"] {
            std::fs::create_dir_all(g.join(d)).unwrap();
        }
        // A file with a pack name is not a pack folder.
        write(&g.join("GP02"), b"file");
        // What is inside a folder does not matter (and is not looked at).
        write(&g.join("EP01").join("whatever.package"), b"x");
        assert_eq!(installed_folders(g), codes(&["EP01", "FP01", "GP03", "SP20"]));
        assert!(installed_folders(&g.join("missing")).is_empty());
    }

    #[test]
    fn a_loss_of_packs_counts_from_its_first_report() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = [dir.path().join("missing"), dir.path().to_path_buf()];
        let at = |hours: u64| UNIX_EPOCH + Duration::from_secs(1_800_000_000 + hours * 3600);
        let day = Duration::from_secs(24 * 3600);
        assert!(!loss_lasted(&dirs, at(0), day), "no cache at all");
        remember(dir.path(), &codes(&["EP01"]), &[]).unwrap();
        assert!(!loss_lasted(&dirs, at(0), day));
        assert!(!loss_lasted(&dirs, at(23), day));
        assert!(loss_lasted(&dirs, at(24), day));
        assert_eq!(last_known(dir.path()), Some(codes(&["EP01"])), "the packs stay");
        remember(dir.path(), &codes(&["EP01"]), &[]).unwrap();
        assert!(!loss_lasted(&dirs, at(48), day), "a normal report ended it");
    }

    #[test]
    fn cache_round_trip_keeps_empty_list_distinct_from_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("config");
        assert_eq!(last_known(&cfg), None);
        remember(&cfg, &codes(&["gp02", " EP01", "EP01", "nonsense", "SP64"]), &codes(&["fp01", "x"])).unwrap();
        assert!(cfg.join(CACHE_FILE).is_file());
        assert_eq!(last_known(&cfg), Some(codes(&["EP01", "GP02", "SP64"])));
        assert_eq!(last_guessed(&cfg), codes(&["FP01"]));
        remember(&cfg, &[], &[]).unwrap();
        assert_eq!(last_known(&cfg), Some(Vec::new()));
        assert!(last_guessed(&cfg).is_empty());
        // Damaged or hand-edited files.
        write(&cfg.join(CACHE_FILE), b"{ not json");
        assert_eq!(last_known(&cfg), None);
        write(&cfg.join(CACHE_FILE), br#"{"packs":["ep05","../x","EP05"]}"#);
        assert_eq!(last_known(&cfg), Some(codes(&["EP05"])));
    }

    #[test]
    fn game_report_wins_over_folders() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("config");
        let game = dir.path().join("game");
        for d in ["EP01", "GP02"] {
            std::fs::create_dir_all(game.join(d)).unwrap();
        }
        assert_eq!(owned(&cfg, &game), (codes(&["EP01", "GP02"]), PackSource::Folders));
        // GP02 has a folder but is not unlocked: the game reports only EP01.
        remember(&cfg, &codes(&["EP01"]), &[]).unwrap();
        assert_eq!(owned(&cfg, &game), (codes(&["EP01"]), PackSource::Game));
        remember(&cfg, &[], &[]).unwrap();
        assert_eq!(owned(&cfg, &game), (Vec::new(), PackSource::Game));
    }
}
