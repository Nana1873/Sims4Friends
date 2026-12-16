//! The logs of all players end up at the host: a player's launcher sends what
//! it and the mod write (and the game's error reports) while it is connected,
//! the host's launcher keeps one file per player next to its own log.

use crate::{config, ui};
use sims4friends_doctor::modinstall::MOD_DIR_NAME;
use sims4friends_doctor::Install;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How often a player's launcher looks for new lines.
const PAUSE: Duration = Duration::from_secs(1);
/// Most bytes of one file that are sent at once.
const PART: u64 = 32 * 1024;
/// Most bytes kept of one error report of the game.
const REPORT: u64 = 64 * 1024;
/// Most bytes the host keeps of one player.
const KEEP: u64 = 32 * 1024 * 1024;
/// How far back the mod's log is read when joining: what the running game
/// wrote before the connection (its start, the packs it found, a first load).
const EARLIER: u64 = 256 * 1024;
/// A mod log not written to for this long belongs to a game that is not running.
const STALE: Duration = Duration::from_secs(10 * 60);
/// The line the mod writes first after the game started it names the
/// Python version; older mods had another name and wrote it in German.
fn is_mod_start(line: &str) -> bool {
    ["Sims4Friends mod ", "S4Together mod ", "S4Together-Mod "].iter().any(|name| line.contains(name)) && line.contains("(Python ")
}

/// Player: what has not been sent yet.
pub struct Collector {
    user_dir: PathBuf,
    mod_log: PathBuf,
    offset: u64,
    /// Error reports up to here are old or sent.
    reports: SystemTime,
    last: Option<Instant>,
}

impl Collector {
    pub fn new(install: &Install) -> Collector {
        let mod_log = install.mods_dir.join(MOD_DIR_NAME).join("sims4friends_mod.log");
        let offset = earlier_start(&mod_log, SystemTime::now());
        Collector { user_dir: install.user_dir.clone(), mod_log, offset, reports: SystemTime::now(), last: None }
    }

    /// New text for the host, one part per source. Looks once a second.
    pub fn poll(&mut self) -> Vec<String> {
        if self.last.is_some_and(|t| t.elapsed() < PAUSE) {
            return Vec::new();
        }
        self.last = Some(Instant::now());
        let mut out = Vec::new();
        let lines = ui::take_log_lines();
        if !lines.is_empty() {
            out.push(lines.iter().map(|l| format!("[Launcher] {l}\n")).collect());
        }
        if let Some(text) = self.mod_lines() {
            out.push(text.lines().map(|l| format!("[Mod] {l}\n")).collect());
        }
        out.extend(self.new_reports());
        out
    }

    /// Whole lines the mod wrote since the last look.
    fn mod_lines(&mut self) -> Option<String> {
        let mut file = File::open(&self.mod_log).ok()?;
        let size = file.metadata().ok()?.len();
        if size < self.offset {
            self.offset = 0; // started over
        }
        file.seek(SeekFrom::Start(self.offset)).ok()?;
        let mut bytes = Vec::new();
        file.take(PART).read_to_end(&mut bytes).ok()?;
        let end = match bytes.iter().rposition(|b| *b == b'\n') {
            Some(n) => n + 1,
            None if bytes.len() as u64 == PART => bytes.len(),
            None => return None,
        };
        self.offset += end as u64;
        Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }

    /// `lastException*.txt` and the like, written since the last look.
    fn new_reports(&mut self) -> Vec<String> {
        let mut found: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(&self.user_dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_lowercase();
                name.ends_with(".txt") && ["lastexception", "lastuiexception", "lastcrash"].iter().any(|s| name.starts_with(s))
            })
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .filter(|(t, _)| *t > self.reports)
            .collect();
        found.sort();
        let mut out = Vec::new();
        for (time, path) in found.into_iter().take(3) {
            self.reports = time;
            let mut bytes = Vec::new();
            if File::open(&path).is_ok_and(|f| f.take(REPORT).read_to_end(&mut bytes).is_ok()) {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                out.push(format!("[Game error {name}]\n{}\n", String::from_utf8_lossy(&bytes)));
            }
        }
        out
    }
}

/// Where the lines of the running game start in the mod's log: its last start,
/// at most [`EARLIER`] bytes back. The end of the file if the game is not
/// running (nothing of an earlier game is sent).
fn earlier_start(mod_log: &Path, now: SystemTime) -> u64 {
    let Ok(meta) = std::fs::metadata(mod_log) else { return 0 };
    let len = meta.len();
    let fresh = meta.modified().ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age < STALE);
    if !fresh {
        return len;
    }
    let from = len.saturating_sub(EARLIER);
    let mut bytes = Vec::new();
    let read = File::open(mod_log).and_then(|mut f| {
        f.seek(SeekFrom::Start(from))?;
        f.take(EARLIER).read_to_end(&mut bytes)
    });
    if read.is_err() {
        return len;
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut start = if from == 0 { Some(0) } else { text.find('\n').map(|n| n + 1) };
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if is_mod_start(line) {
            start = Some(at);
        }
        at += line.len();
    }
    // byte offsets of the lossy text match as long as the log is UTF-8
    start.map_or(len, |s| from + s as u64)
}

/// Host: one file per player. It grows over several rounds until it is too big.
#[derive(Default)]
pub struct Keeper {
    files: Vec<(String, Option<File>, u64)>,
}

impl Keeper {
    pub fn add(&mut self, player: &str, text: &str, sandbox: bool) {
        self.add_in(&config::state_dirs(sandbox), player, text);
    }

    fn add_in(&mut self, dirs: &[PathBuf], player: &str, text: &str) {
        let name = file_name(player);
        let at = self.files.iter().position(|(n, ..)| *n == name).unwrap_or_else(|| {
            let mut file = dirs.iter().find_map(|d| {
                let path = Path::new(d).join(&name);
                let full = std::fs::metadata(&path).is_ok_and(|m| m.len() > KEEP / 2);
                if full {
                    let _ = std::fs::remove_file(&path);
                }
                File::options().create(true).append(true).open(path).ok()
            });
            let size = file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
            if let Some(f) = file.as_mut() {
                let _ = writeln!(f, "==== New round, {} ====", crate::gui::game_date(SystemTime::now()).unwrap_or_default());
            }
            self.files.push((name, file, size));
            self.files.len() - 1
        });
        let (_, file, size) = &mut self.files[at];
        let Some(file) = file.as_mut().filter(|_| *size + text.len() as u64 <= KEEP) else { return };
        *size += text.len() as u64;
        let _ = file.write_all(text.as_bytes());
    }
}

/// Start of the name of a player's log at the host.
pub const PREFIX: &str = "sims4friends-log-from-";

/// The name comes from the network: nothing but letters and digits gets into a path.
fn file_name(player: &str) -> String {
    let safe: String = player.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).take(40).collect();
    format!("{PREFIX}{safe}.txt")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_lines_and_error_reports_are_collected_once() {
        let dir = tempfile::tempdir().unwrap();
        let mod_log = dir.path().join("mod.log");
        std::fs::write(&mod_log, "old\n").unwrap();
        let mut c = Collector {
            user_dir: dir.path().into(),
            mod_log: mod_log.clone(),
            offset: 4,
            reports: SystemTime::now() - Duration::from_secs(60),
            last: None,
        };
        assert_eq!(c.mod_lines(), None);
        std::fs::write(&mod_log, "old\nnew\nhalf").unwrap();
        assert_eq!(c.mod_lines().as_deref(), Some("new\n"));
        std::fs::write(&mod_log, "old\nnew\nhalf a line\n").unwrap();
        assert_eq!(c.mod_lines().as_deref(), Some("half a line\n"));
        std::fs::write(&mod_log, "over\n").unwrap(); // a new file
        assert_eq!(c.mod_lines().as_deref(), Some("over\n"));
        std::fs::write(dir.path().join("lastException_1.txt"), "Traceback").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "private").unwrap();
        assert_eq!(c.new_reports(), ["[Game error lastException_1.txt]\nTraceback\n"]);
        assert!(c.new_reports().is_empty());
    }

    #[test]
    fn a_running_game_sends_its_lines_from_its_start_on() {
        let dir = tempfile::tempdir().unwrap();
        let mod_log = dir.path().join("mod.log");
        let first = "x [INFO] S4Together-Mod 1 startet (Python 3.7)\nold game\n";
        let second = "y [INFO] Sims4Friends mod 1 starts (Python 3.7)\npacks found\n";
        std::fs::write(&mod_log, format!("{first}{second}")).unwrap();
        let now = SystemTime::now();
        assert_eq!(earlier_start(&mod_log, now), first.len() as u64);
        // a game that stopped long ago: nothing of it
        assert_eq!(earlier_start(&mod_log, now + Duration::from_secs(3600)), (first.len() + second.len()) as u64);
        assert_eq!(earlier_start(&dir.path().join("none.log"), now), 0);
    }

    #[test]
    fn the_host_keeps_one_file_per_player() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = [dir.path().to_path_buf()];
        let mut k = Keeper::default();
        k.add_in(&dirs, "Ben", "a\n");
        k.add_in(&dirs, "../Eve", "x\n");
        k.add_in(&dirs, "Ben", "b\n");
        Keeper::default().add_in(&dirs, "Ben", "c\n"); // the next start keeps what was there
        let read = |n: &str| -> Vec<String> {
            let text = std::fs::read_to_string(dir.path().join(n)).unwrap();
            text.lines().filter(|l| !l.starts_with("====")).map(String::from).collect()
        };
        assert_eq!(read("sims4friends-log-from-Ben.txt"), ["a", "b", "c"]);
        assert_eq!(read("sims4friends-log-from-___Eve.txt"), ["x"]);
    }
}
