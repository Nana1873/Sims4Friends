//! Small helpers shared by the modules: timestamps, atomic writes, backups.

use anyhow::{Context, Result};
use sims4friends_lang::t;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// `YYYYMMDD-HHMMSS` in UTC. Sortable and valid as a file name.
pub fn timestamp(now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant), valid for the whole range we care about.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// Appends `suffix` to the file name (not replacing the extension).
pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

/// Returns `base` if it does not exist, otherwise `base-2`, `base-3`, ...
pub fn unique_path(base: &Path) -> PathBuf {
    if !base.exists() {
        return base.to_path_buf();
    }
    let mut n = 2u32;
    loop {
        let candidate = with_suffix(base, &format!("-{n}"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// Removes the `\\?\` prefix `Path::canonicalize` adds on Windows (kept for
/// UNC paths), so the path can be shown to people and stored.
pub fn plain_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// Writes `data` to a temporary sibling and renames it over `path`.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| t!("Could not create the folder {path}", path = parent.display()))?;
    }
    let tmp = with_suffix(path, ".sims4friends-tmp");
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| t!("Could not write the file {path}", path = path.display()));
    }
    Ok(())
}

/// Renames `from` to `to` (same folder) and fails with `AlreadyExists` instead
/// of replacing a file that is there (`std::fs::rename` would replace it).
#[cfg(windows)]
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    const MOVEFILE_WRITE_THROUGH: u32 = 8;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Renames `from` to `to` (same folder) and fails with `AlreadyExists` instead
/// of replacing a file that is there.
#[cfg(not(windows))]
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::hard_link(from, to)?;
    fs::remove_file(from)
}

/// Takes over what an earlier version kept under the name `old`. Nothing is
/// replaced: what exists under both names stays where it is.
pub fn take_over(old: &Path, new: &Path) {
    let Ok(meta) = fs::symlink_metadata(old) else { return };
    if fs::symlink_metadata(new).is_err() {
        match rename_new(old, new) {
            Ok(()) => log::info!("{} is called {} now", old.display(), new.display()),
            Err(e) => log::warn!("{} could not be renamed: {e}", old.display()),
        }
    } else if meta.is_dir() && new.is_dir() {
        for entry in fs::read_dir(old).into_iter().flatten().flatten() {
            take_over(&entry.path(), &new.join(entry.file_name()));
        }
        let _ = fs::remove_dir(old); // only succeeds when empty
    }
}

/// Copies `path` to `<name>.sims4friends-<stamp>.bak` next to it and returns the backup path.
pub fn backup_file(path: &Path, stamp: &str) -> Result<PathBuf> {
    let backup = unique_path(&with_suffix(path, &format!(".sims4friends-{stamp}.bak")));
    fs::copy(path, &backup).with_context(|| t!("Could not make a backup of {path}", path = path.display()))?;
    Ok(backup)
}

/// Case-insensitive comparison of two paths after cheap normalisation
/// (separators, trailing separators). Good enough for Windows paths.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
        s.trim_end_matches('\\').to_string()
    };
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn timestamp_is_utc_and_sortable() {
        assert_eq!(timestamp(UNIX_EPOCH), "19700101-000000");
        // 2026-12-13 18:06:30 UTC
        assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(1_797_185_190)), "20261213-180630");
        // leap day
        assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(1_709_164_800)), "20240229-000000");
    }

    #[test]
    fn old_names_are_taken_over_without_replacing_anything() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("old"), tmp.path().join("new"));
        take_over(&old, &new);
        assert!(!new.exists());
        write_atomic(&old.join("a").join("1.txt"), b"first").unwrap();
        take_over(&old, &new);
        assert!(!old.exists() && new.join("a").join("1.txt").is_file());
        // An older version ran once more in between.
        write_atomic(&old.join("a").join("1.txt"), b"other").unwrap();
        write_atomic(&old.join("b").join("2.txt"), b"second").unwrap();
        take_over(&old, &new);
        assert_eq!(fs::read(new.join("a").join("1.txt")).unwrap(), b"first");
        assert_eq!(fs::read(new.join("b").join("2.txt")).unwrap(), b"second");
        assert_eq!(fs::read(old.join("a").join("1.txt")).unwrap(), b"other");
        assert!(!old.join("b").exists());
    }

    #[test]
    fn atomic_write_and_backup() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("sub").join("a.txt");
        write_atomic(&f, b"one").unwrap();
        let b1 = backup_file(&f, "x").unwrap();
        write_atomic(&f, b"two").unwrap();
        let b2 = backup_file(&f, "x").unwrap();
        assert_ne!(b1, b2);
        assert_eq!(fs::read(&b1).unwrap(), b"one");
        assert_eq!(fs::read(&b2).unwrap(), b"two");
        assert!(!with_suffix(&f, ".sims4friends-tmp").exists());
    }

    #[test]
    fn same_path_ignores_case_and_trailing_separator() {
        assert!(same_path(Path::new("E:\\Games\\The Sims 4\\"), Path::new("e:/games/the sims 4")));
        assert!(!same_path(Path::new("E:\\A"), Path::new("E:\\B")));
    }
}
