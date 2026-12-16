//! What has to be remembered about a game start beyond this process: which
//! packs were switched off for it (the running game does not report them) and
//! when Sims4Friends asked Steam for it. The game shows up some time after the
//! request - Steam may ask back or update first - and the launcher may be
//! restarted in between.

use crate::config;
use sims4friends_doctor::packs::clean;
use sims4friends_doctor::util::write_atomic;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// File next to the pack cache. It exists only while there is something to remember.
pub const FILE: &str = "sims4friends-packs-off.json";
/// How long after asking Steam the game may still be on its way. A repeated
/// start signal does not start it again before that.
const START_WINDOW: Duration = Duration::from_secs(5 * 60);
/// A start whose game never showed up is forgotten after this long.
const FORGET_AFTER: Duration = Duration::from_secs(12 * 3600);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// Packs switched off for the game that runs now or is being started.
    switched_off: Vec<String>,
    /// When that start was asked for (seconds since 1970).
    at: u64,
    /// The game was seen running since.
    seen: bool,
    /// Sims4Friends itself asked Steam for it, in the round that still goes on.
    requested: bool,
    /// Packs that will be off after the player restarted the running game by hand.
    after_restart: Option<Vec<String>>,
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl State {
    fn begin(switched_off: &[String], requested: bool, now: SystemTime) -> State {
        State { switched_off: clean(switched_off), at: seconds(now), requested, ..State::default() }
    }

    /// Takes note of whether the game runs.
    fn observe(&mut self, running: bool, now: SystemTime) {
        if running {
            self.seen |= *self != State::default();
        } else if let Some(off) = self.after_restart.take() {
            *self = State::begin(&off, false, now);
        } else if self.seen || seconds(now).abs_diff(self.at) >= FORGET_AFTER.as_secs() {
            *self = State::default();
        }
    }

    /// The running game reported its packs. If none of those are on that
    /// should be off after the restart by hand, it is the restarted game.
    fn reported(&mut self, packs: &[String], now: SystemTime) {
        if self.after_restart.as_ref().is_some_and(|off| !off.iter().any(|p| packs.contains(p))) {
            let off = self.after_restart.take().unwrap_or_default();
            *self = State { seen: true, ..State::begin(&off, false, now) };
        }
    }

    fn on_its_way(&self, switched_off: &[String], now: SystemTime) -> bool {
        self.requested
            && !self.seen
            && self.switched_off == clean(switched_off)
            && seconds(now).abs_diff(self.at) < START_WINDOW.as_secs()
    }
}

/// The remembered start, kept in a small file. Writing it is best effort.
pub struct Starts {
    dirs: Vec<PathBuf>,
    state: State,
}

impl Starts {
    pub fn load(sandbox: bool) -> Starts {
        let dirs = config::state_dirs(sandbox);
        let state = dirs.iter().find_map(|d| serde_json::from_slice(&std::fs::read(d.join(FILE)).ok()?).ok()).unwrap_or_default();
        Starts { dirs, state }
    }

    /// Applies `change` and writes the file if anything is different.
    fn update(&mut self, change: impl FnOnce(&mut State)) {
        let before = self.state.clone();
        change(&mut self.state);
        if self.state == before {
            return;
        }
        let mut open = self.state != State::default();
        for dir in &self.dirs {
            let path = dir.join(FILE);
            if !open {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            let _ = std::fs::create_dir_all(dir);
            let written =
                serde_json::to_vec(&self.state).map_err(anyhow::Error::from).and_then(|json| write_atomic(&path, &json));
            match written {
                // Older copies in the other folders go away.
                Ok(()) => open = false,
                Err(e) => log::debug!("{} not written: {e:#}", path.display()),
            }
        }
    }

    /// Packs switched off for the game that runs now or is being started.
    pub fn switched_off(&self) -> &[String] {
        &self.state.switched_off
    }

    /// To be called regularly: whether the game runs (or its mod is connected).
    pub fn observe(&mut self, running: bool) {
        self.update(|s| s.observe(running, SystemTime::now()));
    }

    /// The running game reported `packs`.
    pub fn reported(&mut self, packs: &[String]) {
        self.update(|s| s.reported(packs, SystemTime::now()));
    }

    /// The game is started now without these packs, by Sims4Friends itself
    /// (`requested`) or by the player.
    pub fn begin(&mut self, switched_off: &[String], requested: bool) {
        self.update(|s| *s = State::begin(switched_off, requested, SystemTime::now()));
    }

    /// The game runs; `switched_off` will be off once the player restarted
    /// it. `None`: no restart is needed.
    pub fn after_restart(&mut self, switched_off: Option<&[String]>) {
        self.update(|s| s.after_restart = switched_off.map(clean));
    }

    /// The lobby is open again: the next start is a new one.
    pub fn new_round(&mut self) {
        self.update(|s| s.requested = false);
    }

    /// Sims4Friends asked Steam for exactly this start moments ago and the game
    /// has not shown up yet.
    pub fn on_its_way(&self, switched_off: &[String]) -> bool {
        self.state.on_its_way(switched_off, SystemTime::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    const T0: SystemTime = UNIX_EPOCH;

    fn at(minutes: u64) -> SystemTime {
        T0 + Duration::from_secs(1_800_000_000 + minutes * 60)
    }

    #[test]
    fn a_start_is_remembered_until_its_game_ended() {
        let off = codes(&["GP02"]);
        let mut s = State::begin(&off, true, at(0));
        // Steam asks, updates, ...: no process yet.
        s.observe(false, at(1));
        assert!(s.on_its_way(&off, at(1)));
        assert!(!s.on_its_way(&[], at(1)), "other packs: another start");
        s.observe(false, at(90));
        assert_eq!(s.switched_off, off);
        assert!(!s.on_its_way(&off, at(90)), "given up on by now");
        s.observe(true, at(91));
        assert!(!s.on_its_way(&off, at(0)), "it is there");
        assert_eq!(s.switched_off, off);
        s.observe(false, at(200));
        assert_eq!(s, State::default());
    }

    #[test]
    fn a_game_that_never_shows_up_is_forgotten_at_last() {
        let mut s = State::begin(&codes(&["GP02"]), true, at(0));
        s.observe(false, at(11 * 60));
        assert_ne!(s, State::default());
        s.observe(false, at(12 * 60));
        assert_eq!(s, State::default());
        // Nothing remembered: a running game changes nothing.
        s.observe(true, at(13 * 60));
        assert_eq!(s, State::default());
    }

    #[test]
    fn a_restart_by_hand_takes_effect_with_the_next_game() {
        let wanted = State { after_restart: Some(codes(&["GP02"])), ..State::default() };
        let mut s = wanted.clone();
        s.observe(true, at(0));
        s.reported(&codes(&["EP01", "GP02"]), at(1));
        assert!(s.switched_off.is_empty(), "the old game still runs");
        s.observe(false, at(2));
        assert_eq!(s.switched_off, codes(&["GP02"]));
        assert!(!s.on_its_way(&codes(&["GP02"]), at(2)), "not started by Sims4Friends");
        s.observe(true, at(3));
        s.observe(false, at(4));
        assert_eq!(s, State::default());

        // Nobody saw the old game end, but the new one runs without GP02.
        let mut s = wanted;
        s.reported(&codes(&["EP01"]), at(5));
        assert_eq!((s.switched_off.clone(), s.seen, s.after_restart), (codes(&["GP02"]), true, None));
    }
}
