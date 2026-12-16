//! Replacing the running launcher with a newer one and restarting it.
//!
//! Windows cannot overwrite a running executable but can rename it, so the
//! running file is parked as `<name>.old`, the new file takes its place and is
//! started with the same arguments. Parked files are removed on a later start.
//!
//! If `<name>.old` itself is still in use (an earlier self-update left its old
//! process waiting as the parent of the new one), the running file is parked
//! as `<name>.old-2`, `<name>.old-3`, ... instead.

use crate::util::with_suffix;
use anyhow::{anyhow, bail, Context, Result};
use sims4friends_lang::t;
use std::convert::Infallible;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Suffix of the parked previous executable.
pub const OLD_SUFFIX: &str = ".old";
/// Suffix of a downloaded, not yet installed executable.
pub const TMP_SUFFIX: &str = ".sims4friends-tmp";
/// Highest number used for `<exe>.old-N`.
const MAX_PARKED: u32 = 99;

/// `<exe>.old`
pub fn old_path(exe: &Path) -> PathBuf {
    with_suffix(exe, OLD_SUFFIX)
}

/// `<exe>.old` for 1, `<exe>.old-N` above.
fn parked_path(exe: &Path, n: u32) -> PathBuf {
    if n <= 1 {
        old_path(exe)
    } else {
        with_suffix(exe, &format!("{OLD_SUFFIX}-{n}"))
    }
}

/// If `name` is `<base>.old` or `<base>.old-N` (N = 2..=99), returns `<base>`.
fn parked_base(name: &str) -> Option<&str> {
    if let Some(base) = name.strip_suffix(OLD_SUFFIX) {
        return (!base.is_empty()).then_some(base);
    }
    let (base, number) = name.rsplit_once("-")?;
    let base = base.strip_suffix(OLD_SUFFIX)?;
    let ok = !base.is_empty()
        && !number.starts_with('0')
        && number.parse::<u32>().map(|n| (2..=MAX_PARKED).contains(&n)).unwrap_or(false);
    ok.then_some(base)
}

/// `true` if `path` is a parked previous version of exactly `exe`.
fn is_parked_of(exe: &Path, path: &Path) -> bool {
    let (Some(exe_name), Some(name)) = (exe.file_name().and_then(|n| n.to_str()), path.file_name().and_then(|n| n.to_str()))
    else {
        return false;
    };
    path.parent() == exe.parent() && parked_base(name) == Some(exe_name)
}

fn file_sha256(path: &Path) -> Result<String> {
    let f = std::fs::File::open(path).with_context(|| t!("Could not open {path}", path = path.display()))?;
    sims4friends_proto::auth::sha256_reader(f).with_context(|| t!("Could not read {path}", path = path.display()))
}

/// Moves `from` to `to`; falls back to copy + remove across volumes.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(from, to)?;
            let _ = std::fs::remove_file(from);
            Ok(())
        }
    }
}

/// Picks the name the running executable is parked under: `<exe>.old` if that
/// name is free or can be freed, else the first usable `<exe>.old-N`. A parked
/// file that cannot be removed is still being executed and is left alone.
fn free_parking_name(current: &Path) -> Result<PathBuf> {
    for n in 1..=MAX_PARKED {
        let candidate = parked_path(current, n);
        if std::fs::symlink_metadata(&candidate).is_err() || std::fs::remove_file(&candidate).is_ok() {
            return Ok(candidate);
        }
    }
    bail!(
        "{}",
        t!(
            "There are too many locked old versions next to {path} (….old, ….old-2, …). Please close all Sims4Friends windows and start again.",
            path = current.display()
        )
    )
}

/// Verifies `new_exe` against `expect_sha256`, parks `current` as
/// `<current>.old` (or `.old-N`, see the module text) and moves `new_exe`
/// into its place. On any failure the original file is put back. Returns the
/// path of the parked old executable.
///
/// The new file is first brought next to `current` (same volume), so the
/// moment in which no file has the original name is just the gap between two
/// renames. Should the process die exactly there, the parked file started
/// under its `.old` name repairs it (see [`recover_interrupted_swap_at`]).
pub fn swap(current: &Path, new_exe: &Path, expect_sha256: &str) -> Result<PathBuf> {
    let actual = file_sha256(new_exe)?;
    if !actual.eq_ignore_ascii_case(expect_sha256.trim()) {
        bail!(
            "{}",
            t!(
                "The downloaded program file is damaged or was tampered with (SHA-256 {actual}, expected {expected}). Nothing was changed.",
                actual,
                expected = expect_sha256.trim()
            )
        );
    }
    if !current.is_file() {
        bail!("{}", t!("The running program file {path} was not found.", path = current.display()));
    }
    // Everything slow (a copy across volumes) happens before the original is touched.
    let staged = with_suffix(current, TMP_SUFFIX);
    if staged != new_exe {
        move_file(new_exe, &staged).with_context(|| {
            t!("Could not put the new program file next to {path}. Nothing was changed.", path = current.display())
        })?;
    }
    let old = match free_parking_name(current) {
        Ok(old) => old,
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            return Err(e);
        }
    };
    if let Err(e) = std::fs::rename(current, &old) {
        let _ = std::fs::remove_file(&staged);
        return Err(e).with_context(|| t!("Could not rename {path}", path = current.display()));
    }
    if let Err(e) = std::fs::rename(&staged, current) {
        // Roll back: put the original back under its name.
        let back = std::fs::rename(&old, current);
        let _ = std::fs::remove_file(&staged);
        let after = if back.is_ok() { t!("The old version was put back.") } else { manual_recovery_hint(current, &old) };
        return Err(anyhow!(
            "{}",
            t!("Could not move the new program file to {path} ({error}). {after}", path = current.display(), error = e, after)
        ));
    }
    Ok(old)
}

fn manual_recovery_hint(current: &Path, parked: &Path) -> String {
    t!(
        "The old version is next to it as {parked}; please rename this file back to {name} by hand.",
        parked = file_name(parked),
        name = file_name(current)
    )
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Undoes [`swap`]: removes the new executable and renames `parked` (the path
/// `swap` returned) back to `current`.
pub fn rollback(current: &Path, parked: &Path) -> Result<()> {
    if !is_parked_of(current, parked) || !parked.is_file() {
        bail!("{}", t!("There is no old version at {path}.", path = parked.display()));
    }
    if current.exists() {
        std::fs::remove_file(current).with_context(|| t!("Could not remove {path}", path = current.display()))?;
    }
    std::fs::rename(parked, current).with_context(|| t!("Could not restore {path}", path = parked.display()))
}

/// [`swap`] followed by starting the new executable through `spawn`. If the
/// start fails, the swap is rolled back and an error is returned.
pub fn swap_and_spawn(
    current: &Path,
    new_exe: &Path,
    expect_sha256: &str,
    args: &[OsString],
    spawn: &dyn Fn(&Path, &[OsString]) -> std::io::Result<()>,
) -> Result<()> {
    let parked = swap(current, new_exe, expect_sha256)?;
    if let Err(e) = spawn(current, args) {
        let restored = rollback(current, &parked);
        let after = if restored.is_ok() { t!("The old version was put back.") } else { manual_recovery_hint(current, &parked) };
        bail!("{}", t!("Could not start the new version ({error}). {after}", error = e, after));
    }
    Ok(())
}

/// Replaces the running executable with `new_exe` (after checking its SHA-256),
/// starts it with `args` and exits this process. Only returns on failure, in
/// which case the old executable is back in place.
pub fn replace_and_restart(new_exe: &Path, expect_sha256: &str, args: &[OsString]) -> Result<Infallible> {
    let current = std::env::current_exe().context(t!("Could not find the path of the running program"))?;
    swap_and_spawn(&current, new_exe, expect_sha256, args, &|exe, args| {
        std::process::Command::new(exe).args(args).spawn().map(|_| ())
    })?;
    std::process::exit(0)
}

/// Repairs a self-update that was interrupted between its two renames: if
/// `running` is a parked executable (`<exe>.old`, `<exe>.old-N`) and `<exe>`
/// does not exist, a copy of `running` is put there. Returns the restored
/// path. Nothing happens in every other case.
///
/// (A copy, not a rename: the running process keeps using its own file.)
pub fn recover_interrupted_swap_at(running: &Path) -> Option<PathBuf> {
    let name = running.file_name()?.to_str()?;
    let base = running.with_file_name(parked_base(name)?);
    if std::fs::symlink_metadata(&base).is_ok() || !running.is_file() {
        return None;
    }
    let part = with_suffix(&base, ".sims4friends-restore");
    let copied = std::fs::copy(running, &part).and_then(|_| std::fs::rename(&part, &base));
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
        return None;
    }
    Some(base)
}

/// [`recover_interrupted_swap_at`] for the running executable. Call at startup.
pub fn recover_interrupted_swap() -> Option<PathBuf> {
    recover_interrupted_swap_at(&std::env::current_exe().ok()?)
}

/// Leftovers of earlier self-updates next to `exe`: `<exe>.old`, `<exe>.old-N`
/// and a stale `<exe>.sims4friends-tmp`. Sorted by name.
pub fn leftovers(exe: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let dir = match exe.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            let path = exe.with_file_name(entry.file_name());
            if is_leftover_of(exe, &path) && path.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// `true` if `path` is one of the names [`leftovers`] can return for `exe`.
pub fn is_leftover_of(exe: &Path, path: &Path) -> bool {
    with_suffix(exe, TMP_SUFFIX) == path || is_parked_of(exe, path)
}

/// Removes the leftovers next to `exe`; returns what was removed. A file that
/// is still locked (the old process is still running) is silently kept for next time.
pub fn cleanup_old_at(exe: &Path) -> Vec<PathBuf> {
    leftovers(exe).into_iter().filter(|p| std::fs::remove_file(p).is_ok()).collect()
}

/// Removes the leftovers of the running executable. Call once at startup.
pub fn cleanup_old() {
    if let Ok(exe) = std::env::current_exe() {
        for p in cleanup_old_at(&exe) {
            log::debug!("removed leftover {}", p.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sims4friends_proto::auth::sha256_hex;
    use std::cell::RefCell;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("sims4friends.exe");
        let new = dir.path().join("download").join("sims4friends.exe.part");
        std::fs::write(&current, b"old-version").unwrap();
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, b"new-version").unwrap();
        (dir, current, new)
    }

    #[test]
    fn swap_replaces_and_keeps_old() {
        let (_d, current, new) = setup();
        // stale .old from an earlier update is replaced
        std::fs::write(old_path(&current), b"ancient").unwrap();
        let old = swap(&current, &new, &sha256_hex(b"new-version").to_uppercase()).unwrap();
        assert_eq!(old, old_path(&current));
        assert_eq!(std::fs::read(&current).unwrap(), b"new-version");
        assert_eq!(std::fs::read(&old).unwrap(), b"old-version");
        assert!(!new.exists());
    }

    #[test]
    fn swap_rejects_wrong_hash_without_touching_anything() {
        let (_d, current, new) = setup();
        let err = swap(&current, &new, &sha256_hex(b"something else")).unwrap_err().to_string();
        assert!(err.contains("SHA-256"), "{err}");
        assert_eq!(std::fs::read(&current).unwrap(), b"old-version");
        assert_eq!(std::fs::read(&new).unwrap(), b"new-version");
        assert!(!old_path(&current).exists());
    }

    #[test]
    fn swap_missing_new_file_or_current() {
        let (d, current, new) = setup();
        assert!(swap(&current, &d.path().join("nope.exe"), "00").is_err());
        assert_eq!(std::fs::read(&current).unwrap(), b"old-version");
        std::fs::remove_file(&current).unwrap();
        let err = swap(&current, &new, &sha256_hex(b"new-version")).unwrap_err().to_string();
        assert!(err.contains("not found"), "{err}");
        assert!(new.exists());
    }

    #[test]
    fn spawn_gets_same_args_and_new_binary() {
        let (_d, current, new) = setup();
        let seen = RefCell::new(None);
        let args = vec![OsString::from("join"), OsString::from("192.168.1.5")];
        swap_and_spawn(&current, &new, &sha256_hex(b"new-version"), &args, &|exe, a| {
            *seen.borrow_mut() = Some((exe.to_path_buf(), a.to_vec(), std::fs::read(exe).unwrap()));
            Ok(())
        })
        .unwrap();
        let (exe, a, content) = seen.into_inner().unwrap();
        assert_eq!(exe, current);
        assert_eq!(a, args);
        assert_eq!(content, b"new-version");
        assert!(old_path(&current).exists());
    }

    #[test]
    fn failed_spawn_rolls_back() {
        let (_d, current, new) = setup();
        let err = swap_and_spawn(&current, &new, &sha256_hex(b"new-version"), &[], &|_, _| {
            Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "blocked"))
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("put back"), "{err}");
        assert_eq!(std::fs::read(&current).unwrap(), b"old-version");
        assert!(!old_path(&current).exists());
    }

    #[test]
    fn cleanup_removes_only_own_leftovers() {
        let (d, current, new) = setup();
        swap(&current, &new, &sha256_hex(b"new-version")).unwrap();
        let other = d.path().join("other.old");
        std::fs::write(&other, b"not ours").unwrap();
        std::fs::write(with_suffix(&current, ".sims4friends-tmp"), b"partial").unwrap();
        assert_eq!(leftovers(&current).len(), 2);
        assert!(is_leftover_of(&current, &old_path(&current)));
        assert!(!is_leftover_of(&current, &other));
        let removed = cleanup_old_at(&current);
        assert_eq!(removed.len(), 2);
        assert!(other.exists());
        assert!(current.exists());
        assert!(leftovers(&current).is_empty());
        assert!(cleanup_old_at(&current).is_empty());
    }

    /// Keeps `path` open the way a running executable is held: readable by
    /// others, but neither deletable nor writable.
    #[cfg(windows)]
    fn hold(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(1).open(path).unwrap()
    }

    /// The old process of an earlier self-update still runs from `.old`
    /// (thin parent): a second update must park under another name.
    #[cfg(windows)]
    #[test]
    fn second_swap_works_while_the_first_old_file_is_locked() {
        let (d, current, new) = setup();
        swap(&current, &new, &sha256_hex(b"new-version")).unwrap();
        let first_old = old_path(&current);
        let lock = hold(&first_old);
        assert!(std::fs::remove_file(&first_old).is_err(), "test precondition: .old is locked");

        let newer = d.path().join("download").join("newer");
        std::fs::write(&newer, b"third-version").unwrap();
        let parked = swap(&current, &newer, &sha256_hex(b"third-version")).unwrap();
        assert_eq!(parked, with_suffix(&current, ".old-2"));
        assert_eq!(std::fs::read(&current).unwrap(), b"third-version");
        assert_eq!(std::fs::read(&parked).unwrap(), b"new-version");
        assert_eq!(std::fs::read(&first_old).unwrap(), b"old-version");

        // Both parked files are known leftovers; the locked one survives a cleanup.
        assert_eq!(leftovers(&current), vec![first_old.clone(), parked.clone()]);
        assert_eq!(cleanup_old_at(&current), vec![parked.clone()]);
        drop(lock);
        assert_eq!(cleanup_old_at(&current), vec![first_old]);
        assert!(leftovers(&current).is_empty());
    }

    /// A failed start after such a second swap restores the right file.
    #[cfg(windows)]
    #[test]
    fn failed_spawn_rolls_back_to_the_file_that_was_parked() {
        let (d, current, new) = setup();
        swap(&current, &new, &sha256_hex(b"new-version")).unwrap();
        let _lock = hold(&old_path(&current));
        let newer = d.path().join("download").join("newer");
        std::fs::write(&newer, b"third-version").unwrap();
        let err = swap_and_spawn(&current, &newer, &sha256_hex(b"third-version"), &[], &|_, _| {
            Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "blocked"))
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("put back"), "{err}");
        assert_eq!(std::fs::read(&current).unwrap(), b"new-version");
        assert_eq!(std::fs::read(old_path(&current)).unwrap(), b"old-version");
        assert!(!with_suffix(&current, ".old-2").exists());
    }

    #[test]
    fn parked_names_are_matched_strictly() {
        let exe = Path::new("dir").join("sims4friends.exe");
        for ok in ["sims4friends.exe.old", "sims4friends.exe.old-2", "sims4friends.exe.old-99", "sims4friends.exe.sims4friends-tmp"] {
            assert!(is_leftover_of(&exe, &exe.with_file_name(ok)), "{ok}");
        }
        for bad in [
            "sims4friends.exe",
            "notes.old",
            "sims4friends.exe.old-1",
            "sims4friends.exe.old-02",
            "sims4friends.exe.old-100",
            "sims4friends.exe.old-x",
            "sims4friends.exe.older",
            "other.exe.old-2",
            ".old",
        ] {
            assert!(!is_leftover_of(&exe, &exe.with_file_name(bad)), "{bad}");
        }
        assert!(!is_leftover_of(&exe, &Path::new("elsewhere").join("sims4friends.exe.old")));
    }

    #[test]
    fn swap_takes_the_new_file_from_next_to_the_exe_and_leaves_nothing() {
        let (_d, current, _new) = setup();
        let staged = with_suffix(&current, TMP_SUFFIX);
        std::fs::write(&staged, b"new-version").unwrap();
        let parked = swap(&current, &staged, &sha256_hex(b"new-version")).unwrap();
        assert_eq!(std::fs::read(&current).unwrap(), b"new-version");
        assert_eq!(leftovers(&current), vec![parked]);
    }

    /// The window between the two renames: only `.old` (and the staged new
    /// file) exist. Started under its parked name, Sims4Friends restores the exe.
    #[test]
    fn interrupted_swap_is_repaired_by_the_parked_executable() {
        let (_d, current, _new) = setup();
        let parked = with_suffix(&current, ".old-2");
        std::fs::rename(&current, &parked).unwrap();
        std::fs::write(with_suffix(&current, TMP_SUFFIX), b"half an update").unwrap();

        assert_eq!(recover_interrupted_swap_at(&parked), Some(current.clone()));
        assert_eq!(std::fs::read(&current).unwrap(), b"old-version");
        assert_eq!(std::fs::read(&parked).unwrap(), b"old-version", "the running file stays");
        // Nothing to do when the exe exists or when started under a normal name.
        assert_eq!(recover_interrupted_swap_at(&parked), None);
        assert_eq!(recover_interrupted_swap_at(&current), None);
        std::fs::write(&current, b"changed").unwrap();
        assert_eq!(recover_interrupted_swap_at(&old_path(&current)), None, "no such parked file");
        assert_eq!(std::fs::read(&current).unwrap(), b"changed");
    }
}
