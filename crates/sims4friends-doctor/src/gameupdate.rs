//! Triggering a game update through the store client and waiting for it.
//!
//! Sims4Friends never downloads, copies or patches game files. It only asks Steam or
//! the EA app to do their job and then polls `Default.ini` / the Steam manifest.

use crate::steam::{self, Manifest};
use crate::sys::{RealSystem, System};
use crate::{game_version, Install, Platform};
use anyhow::{anyhow, bail, Result};
use sims4friends_lang::t;
use sims4friends_proto::version::cmp_versions;
use std::cmp::Ordering;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// Default pause between two polls in [`wait_for`].
pub const POLL_INTERVAL: Duration = Duration::from_secs(3);

/// The URL handed to Steam. Steam has no documented "update now" URL; the
/// documented `steam://validate/<appid>` verifies the installed files. The
/// ASSUMPTION (not verified here) is that this also starts Steam if needed and
/// makes it notice and queue a newer build. It never launches the game.
pub fn steam_update_url(appid: u32) -> String {
    format!("steam://validate/{appid}")
}

/// Snapshot passed to the `tick` callback of [`wait_for`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateState {
    pub elapsed: Duration,
    /// Version wanted (the host's).
    pub want: String,
    /// Version currently in `Default.ini`.
    pub game_version: Option<String>,
    /// Steam manifest, if this is a Steam install.
    pub steam: Option<Manifest>,
    pub game_running: bool,
    /// The wanted version is installed, but the store is not (provably) finished yet.
    pub settling: bool,
    /// `true` on the final tick, when the wanted version is installed and the store is finished.
    pub done: bool,
}

impl UpdateState {
    /// One progress line for the console, in the player's language.
    pub fn text(&self) -> String {
        let have = self.game_version.clone().unwrap_or_else(|| t!("unknown"));
        if self.done {
            return t!("Game update finished: version {have}.", have);
        }
        let secs = self.elapsed.as_secs();
        let mut s = if self.settling {
            t!("Version {have} is installed; waiting until the store has finished writing all files ({secs} s)", have, secs)
        } else {
            t!("Waiting for the game update: installed {have}, needed {want} ({secs} s)", have, want = self.want, secs)
        };
        if let Some(m) = &self.steam {
            if m.update_pending() {
                match m.download_percent() {
                    Some(percent) => s.push_str(&t!(", Steam is working (download {percent} %)", percent)),
                    None => s.push_str(&t!(", Steam is working")),
                }
            } else if !self.settling {
                s.push_str(&t!(", Steam does not report an update yet"));
            }
        }
        if self.game_running {
            s.push_str(&t!(" – the game is still running, please quit it"));
        }
        s
    }
}

/// Asks the store to update the game, using the real machine. Refuses while the
/// game is running (the store cannot update a running game).
pub fn trigger(i: &Install) -> Result<String> {
    let sys = RealSystem;
    if sys.game_running() {
        bail!("{}", t!("The Sims 4 is still running. Please quit the game, then the update can start."));
    }
    trigger_with(i, &sys)
}

/// Like [`trigger`], with an injectable [`System`] and without the running-game check.
pub fn trigger_with(i: &Install, sys: &dyn System) -> Result<String> {
    match &i.platform {
        Platform::Steam { appid, .. } => {
            let url = steam_update_url(*appid);
            sys.open_url(&url).map_err(|e| {
                anyhow!("{}", t!("Could not reach Steam ({error}). Please open Steam and update The Sims 4 there.", error = e))
            })?;
            Ok(t!(
                "Steam was asked to verify the files of The Sims 4 ({url}); this should make Steam load an available update. \
                 If Steam does nothing: start the update for The Sims 4 by hand in Steam under Downloads.",
                url
            ))
        }
        Platform::Ea => match sys.ea_app_path() {
            Some(path) => {
                sys.spawn(&path, &[]).map_err(|e| {
                    anyhow!("{}", t!("Could not start the EA App ({error}). Please open the EA App and update The Sims 4 there.", error = e))
                })?;
                Ok(t!("The EA App was started. It updates The Sims 4 by itself if automatic updates are on; \
                       otherwise click “Update” at The Sims 4 there."))
            }
            None => bail!("{}", t!("The EA App was not found. Please open the EA App and update The Sims 4 there.")),
        },
        Platform::Unknown => bail!(
            "{}",
            t!("It is unknown whether the game was installed through Steam or the EA App. Please update the game there by hand.")
        ),
    }
}

/// What is watched to tell whether a store is still writing game files:
/// `Default.ini` plus a cheap listing (no file is opened) of the two folders
/// every patch touches.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct InstallSignature {
    default_ini: Option<(u64, Option<SystemTime>)>,
    folders: Vec<(usize, u64, Option<SystemTime>)>,
}

fn install_signature(i: &Install) -> InstallSignature {
    let bin = i.game_dir.join("Game").join("Bin");
    let stat = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()));
    let listing = |dir: &Path| {
        let (mut count, mut bytes, mut newest) = (0usize, 0u64, None);
        if let Ok(rd) = std::fs::read_dir(dir) {
            for meta in rd.flatten().filter_map(|e| e.metadata().ok()) {
                count += 1;
                bytes = bytes.wrapping_add(meta.len());
                newest = newest.max(meta.modified().ok());
            }
        }
        (count, bytes, newest)
    };
    InstallSignature {
        default_ini: stat(&bin.join("Default.ini")),
        folders: vec![listing(&bin), listing(&i.game_dir.join("Data").join("Client"))],
    }
}

/// Calm polls needed after an update was seen in progress on Steam (the
/// manifest is the real signal; the second poll guards against reading it
/// while Steam rewrites it).
const CALM_POLLS_STEAM: u32 = 2;
/// Calm polls needed elsewhere (EA app: there is no manifest to ask, so the
/// version must be there and the game files must have stopped changing).
const CALM_POLLS_OTHER: u32 = 3;

/// Follows one game update across polls. Keeps what a single look at the
/// files cannot know: whether an update was seen in progress and for how many
/// polls in a row everything has looked finished and unchanged since.
#[derive(Debug, Clone)]
pub struct UpdateWatch {
    want: String,
    start: Instant,
    saw_unfinished: bool,
    calm: u32,
    last: Option<InstallSignature>,
}

impl UpdateWatch {
    pub fn new(want: &str) -> UpdateWatch {
        UpdateWatch { want: want.to_string(), start: Instant::now(), saw_unfinished: false, calm: 0, last: None }
    }

    /// Looks once. `state.done` is `true` when the wanted version is installed
    /// and the store is finished:
    /// * Steam: the manifest was read, reports `StateFlags == 4` and no newer
    ///   target build. A missing or unreadable manifest counts as "busy".
    /// * If this watch ever saw the update unfinished, the finished state must
    ///   also hold, with unchanged game files, on several polls in a row.
    pub fn poll(&mut self, i: &Install, sys: &dyn System) -> UpdateState {
        let version = game_version(i);
        let (manifest, store_idle) = match &i.platform {
            Platform::Steam { library, appid } => {
                let m = steam::read_manifest(library, *appid);
                let idle = m.as_ref().map(|m| m.state_flags == Some(4) && !m.update_pending()).unwrap_or(false);
                (m, idle)
            }
            _ => (None, true),
        };
        let version_ok = version.as_deref().map(|v| cmp_versions(v, &self.want) != Ordering::Less).unwrap_or(false);
        let signature = install_signature(i);
        if version_ok && store_idle {
            let unchanged = self.last.as_ref() == Some(&signature);
            self.calm = if self.calm == 0 || unchanged { self.calm + 1 } else { 1 };
        } else {
            self.saw_unfinished = true;
            self.calm = 0;
        }
        self.last = Some(signature);
        let needed = match (&i.platform, self.saw_unfinished) {
            (_, false) => 1,
            (Platform::Steam { .. }, true) => CALM_POLLS_STEAM,
            (_, true) => CALM_POLLS_OTHER,
        };
        UpdateState {
            elapsed: self.start.elapsed(),
            want: self.want.clone(),
            game_version: version,
            steam: manifest,
            game_running: sys.game_running(),
            settling: version_ok && self.calm < needed,
            done: version_ok && store_idle && self.calm >= needed,
        }
    }
}

/// Polls until the installed game version is at least `want` and the store
/// has finished (see [`UpdateWatch::poll`]). Returns the installed version.
/// `tick` is called after every poll, including the final one.
pub fn wait_for(i: &Install, want: &str, timeout: Duration, tick: &mut dyn FnMut(&UpdateState)) -> Result<String> {
    wait_for_with(i, want, timeout, POLL_INTERVAL, &RealSystem, tick)
}

/// [`wait_for`] with an injectable poll interval and [`System`].
pub fn wait_for_with(
    i: &Install,
    want: &str,
    timeout: Duration,
    interval: Duration,
    sys: &dyn System,
    tick: &mut dyn FnMut(&UpdateState),
) -> Result<String> {
    let mut watch = UpdateWatch::new(want);
    loop {
        let state = watch.poll(i, sys);
        tick(&state);
        if state.done {
            return Ok(state.game_version.unwrap_or_default());
        }
        let elapsed = state.elapsed;
        if elapsed >= timeout {
            bail!(
                "{}",
                t!(
                    "The game update did not finish within {secs} s (installed: {have}, needed: {want}). \
                     Please check in Steam or the EA App whether the update is running, then connect again.",
                    secs = elapsed.as_secs(),
                    have = state.game_version.clone().unwrap_or_else(|| t!("unknown")),
                    want
                )
            );
        }
        std::thread::sleep(interval.min(timeout - elapsed));
    }
}

/// `true` if a Sims 4 process is running on this machine. Read-only, kills nothing.
pub fn game_running() -> bool {
    RealSystem.game_running()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Fixture;
    use std::path::PathBuf;

    #[test]
    fn steam_trigger_opens_validate_url_only() {
        let fx = Fixture::steam("1.0.0.0");
        let msg = trigger_with(&fx.install(), fx.sys.as_ref()).unwrap();
        assert_eq!(*fx.sys.urls.lock().unwrap(), vec!["steam://validate/1222670".to_string()]);
        assert!(fx.sys.spawned.lock().unwrap().is_empty());
        assert!(msg.contains("Steam"));
    }

    #[test]
    fn steam_trigger_failure_is_a_clear_error() {
        let fx = Fixture::steam("1.0.0.0");
        *fx.sys.fail_open.lock().unwrap() = true;
        let err = trigger_with(&fx.install(), fx.sys.as_ref()).unwrap_err().to_string();
        assert!(err.contains("Could not reach Steam"), "{err}");
    }

    #[test]
    fn ea_trigger_starts_ea_app_or_explains() {
        let fx = Fixture::ea("1.0.0.0");
        let err = trigger_with(&fx.install(), fx.sys.as_ref()).unwrap_err().to_string();
        assert!(err.contains("EA App"), "{err}");
        *fx.sys.ea_app.lock().unwrap() = Some(PathBuf::from("C:\\EA\\EALauncher.exe"));
        let msg = trigger_with(&fx.install(), fx.sys.as_ref()).unwrap();
        assert!(msg.contains("EA App"));
        let spawned = fx.sys.spawned.lock().unwrap();
        assert_eq!(spawned.len(), 1);
        assert_eq!(spawned[0].0, PathBuf::from("C:\\EA\\EALauncher.exe"));
        assert!(fx.sys.urls.lock().unwrap().is_empty());
    }

    #[test]
    fn unknown_platform_cannot_trigger() {
        let fx = Fixture::ea("1.0.0.0");
        let mut i = fx.install();
        i.platform = Platform::Unknown;
        assert!(trigger_with(&i, fx.sys.as_ref()).is_err());
        assert!(fx.sys.urls.lock().unwrap().is_empty() && fx.sys.spawned.lock().unwrap().is_empty());
    }

    #[test]
    fn wait_returns_immediately_when_up_to_date() {
        let fx = Fixture::steam("1.130.84.1020");
        let mut ticks = 0;
        let v = wait_for_with(&fx.install(), "1.130.84.1020", Duration::from_secs(5), Duration::from_millis(1), fx.sys.as_ref(), &mut |s| {
            ticks += 1;
            assert!(s.done);
            assert!(s.text().contains("finished"));
        })
        .unwrap();
        assert_eq!(v, "1.130.84.1020");
        assert_eq!(ticks, 1);
    }

    #[test]
    fn wait_follows_steam_update_through_its_phases() {
        let fx = Fixture::steam("1.129.0.1000");
        let i = fx.install();
        let mut ticks = 0;
        let mut texts = Vec::new();
        let v = wait_for_with(&i, "1.130.84.1020", Duration::from_secs(30), Duration::from_millis(1), fx.sys.as_ref(), &mut |s| {
            ticks += 1;
            texts.push(s.text());
            match ticks {
                1 => {
                    assert!(!s.done);
                    fx.set_acf(1026, "27241311", "27300000"); // Steam starts updating
                }
                2 => {
                    assert!(s.steam.as_ref().unwrap().update_pending());
                    // files are already new, but Steam is still committing
                    fx.set_game_version("1.130.84.1020");
                }
                3 => {
                    assert!(!s.done, "must wait for the manifest to settle");
                    fx.set_acf(4, "27300000", "27300000");
                }
                4 => {
                    // Finished for the first time: confirmed by one more look.
                    assert!(!s.done && s.settling, "one calm poll is not enough after an update");
                    assert!(s.text().contains("finished writing"), "{}", s.text());
                }
                _ => assert!(s.done),
            }
        })
        .unwrap();
        assert_eq!(v, "1.130.84.1020");
        assert_eq!(ticks, 5);
        assert!(texts[0].contains("not report an update yet"), "{}", texts[0]);
        assert!(texts[1].contains("download 25 %"), "{}", texts[1]);
    }

    #[test]
    fn wait_accepts_newer_version_on_ea() {
        let fx = Fixture::ea("1.131.0.1000");
        let v = wait_for_with(&fx.install(), "1.130.84.1020", Duration::from_secs(1), Duration::from_millis(1), fx.sys.as_ref(), &mut |_| {}).unwrap();
        assert_eq!(v, "1.131.0.1000");
    }

    #[test]
    fn wait_times_out_with_a_clear_error() {
        let fx = Fixture::steam("1.129.0.1000");
        *fx.sys.running.lock().unwrap() = true;
        let mut last = String::new();
        let err = wait_for_with(&fx.install(), "1.130.84.1020", Duration::from_millis(20), Duration::from_millis(5), fx.sys.as_ref(), &mut |s| {
            last = s.text();
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("did not finish"), "{err}");
        assert!(last.contains("please quit it"), "{last}");
    }

    /// Steam rewrites the manifest during an update: a missing, empty or
    /// truncated manifest is "busy", never "idle".
    #[test]
    fn unreadable_steam_manifest_is_not_idle() {
        let fx = Fixture::steam("1.130.84.1020");
        let i = fx.install();
        let acf_path = fx.root().join("SteamLibrary").join("steamapps").join("appmanifest_1222670.acf");
        let mut watch = UpdateWatch::new("1.130.84.1020");

        std::fs::remove_file(&acf_path).unwrap();
        let s = watch.poll(&i, fx.sys.as_ref());
        assert!(!s.done && s.settling, "no manifest: {s:?}");
        std::fs::write(&acf_path, b"").unwrap();
        assert!(!watch.poll(&i, fx.sys.as_ref()).done, "empty manifest");
        std::fs::write(&acf_path, b"\"AppState\"\n{\n\t\"appid\"\t\t\"1222670\"\n").unwrap();
        assert!(!watch.poll(&i, fx.sys.as_ref()).done, "truncated manifest without StateFlags");
        fx.set_acf(1026, "27241311", "27300000");
        assert!(!watch.poll(&i, fx.sys.as_ref()).done, "update running");

        fx.set_acf(4, "27300000", "27300000");
        assert!(!watch.poll(&i, fx.sys.as_ref()).done, "first calm poll");
        // A relapse starts the count again.
        std::fs::remove_file(&acf_path).unwrap();
        assert!(!watch.poll(&i, fx.sys.as_ref()).done);
        fx.set_acf(4, "27300000", "27300000");
        assert!(!watch.poll(&i, fx.sys.as_ref()).done);
        let s = watch.poll(&i, fx.sys.as_ref());
        assert!(s.done && !s.settling, "{s:?}");
    }

    /// EA app: no manifest. After an update was seen, the version must be
    /// there and the game files must have stopped changing for a few polls.
    #[test]
    fn ea_update_is_done_only_when_the_files_stopped_changing() {
        let fx = Fixture::ea("1.129.0.1000");
        let i = fx.install();
        let bin = fx.game_dir.join("Game").join("Bin");
        let mut watch = UpdateWatch::new("1.130.84.1020");
        assert!(!watch.poll(&i, fx.sys.as_ref()).done);

        fx.set_game_version("1.130.84.1020");
        let s = watch.poll(&i, fx.sys.as_ref());
        assert!(!s.done && s.settling, "Default.ini alone is not enough: {s:?}");
        // The EA app is still patching: files keep appearing / growing.
        crate::testutil::write(&bin.join("TS4_x64.exe"), b"new exe");
        assert!(!watch.poll(&i, fx.sys.as_ref()).done);
        crate::testutil::write(&fx.game_dir.join("Data").join("Client").join("ClientDeltaBuild0.package"), b"delta");
        assert!(!watch.poll(&i, fx.sys.as_ref()).done);
        assert!(!watch.poll(&i, fx.sys.as_ref()).done, "second calm poll");
        let s = watch.poll(&i, fx.sys.as_ref());
        assert!(s.done, "third calm poll: {s:?}");
        assert_eq!(s.game_version.as_deref(), Some("1.130.84.1020"));

        // Nothing was in progress: an up-to-date game is accepted at once.
        assert!(UpdateWatch::new("1.130.84.1020").poll(&i, fx.sys.as_ref()).done);
    }
}
