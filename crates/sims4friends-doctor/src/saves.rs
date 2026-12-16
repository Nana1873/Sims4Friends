//! Save slots in `<user_dir>/saves` (`Slot_XXXXXXXX.save`, 8 hex digits).

use crate::util::{rename_new, timestamp, with_suffix, write_atomic};
use crate::Install;
use anyhow::{anyhow, bail, Context, Result};
use sims4friends_lang::t;
use serde::{Deserialize, Serialize};
use sims4friends_proto::auth::{sha256_hex, sha256_reader};
use sims4friends_proto::SaveRef;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Imported saves start here, far above the game's own low, sequential slot numbers.
pub const IMPORT_SLOT_BASE: u32 = 0x5A00_0000;

/// One save file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveInfo {
    /// Slot name without extension, e.g. `Slot_0000001a`. This is what goes
    /// into `sims4friends_proto::Session::save_slot`.
    pub slot: String,
    /// Slot number.
    pub number: u32,
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
}

/// Parses `Slot_XXXXXXXX` at the start of a file name; returns the number and the rest.
fn slot_prefix(name: &str) -> Option<(u32, &str)> {
    let rest = name.get(..5).filter(|p| p.eq_ignore_ascii_case("slot_")).and(name.get(5..))?;
    let hex = rest.get(..8)?;
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some((u32::from_str_radix(hex, 16).ok()?, &rest[8..]))
}

/// The slot number if `name` is exactly `Slot_XXXXXXXX.save`.
pub fn slot_number(name: &str) -> Option<u32> {
    match slot_prefix(name) {
        Some((n, rest)) if rest.eq_ignore_ascii_case(".save") => Some(n),
        _ => None,
    }
}

/// Canonical slot name for a number.
pub fn slot_name(number: u32) -> String {
    format!("Slot_{number:08x}")
}

/// All saves, newest first. Backups (`.save.ver0`, foreign `.BACKUP_*` copies) are not listed.
pub fn list(i: &Install) -> Vec<SaveInfo> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(i.saves_dir()) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(number) = slot_number(&name) else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            out.push(SaveInfo {
                slot: name[..name.len() - ".save".len()].to_string(),
                number,
                path: entry.path(),
                size: meta.len(),
                modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            });
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.number.cmp(&a.number)));
    out
}

/// The most recently modified save.
pub fn newest(i: &Install) -> Option<SaveInfo> {
    list(i).into_iter().next()
}

/// Makes the save at `path` the most recently modified one, which is the one
/// the game's "resume" button opens, straight into the played household. Only
/// the file's date changes, never its content, and nothing at all if it is the
/// newest already. Not for use while the game runs.
pub fn bring_to_front(i: &Install, path: &Path) -> Result<()> {
    let all = list(i);
    if !all.iter().any(|s| s.path == path) {
        bail!("{}", t!("The save {path} is missing.", path = path.display()));
    }
    let Some(others) = all.iter().filter(|s| s.path != path).map(|s| s.modified).max() else { return Ok(()) };
    if all.iter().any(|s| s.path == path && s.modified > others) {
        return Ok(());
    }
    // A save of a clock that was ahead may lie in the future. The step is
    // large enough for file systems that only keep even seconds.
    let date = SystemTime::now().max(others + Duration::from_secs(2));
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(date))
        .with_context(|| t!("Could not change the date of the save {path}", path = path.display()))
}

/// Every slot number that is taken by *any* file (`.save`, `.save.ver0`, backups, ...).
fn used_numbers(dir: &Path) -> Vec<u32> {
    let mut used = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            if let Some((n, _)) = slot_prefix(&entry.file_name().to_string_lossy()) {
                used.push(n);
            }
        }
    }
    used
}

/// Name of the file a save is written to before it gets its slot name. The
/// game lists only `Slot_*` files.
const IMPORT_TMP_PREFIX: &str = "Sims4Friends_import.";
const IMPORT_TMP_SUFFIX: &str = ".tmp";

/// Removes what an import that was cut off left in the saves folder.
fn remove_stale_import_tmp(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(IMPORT_TMP_PREFIX) && name.ends_with(IMPORT_TMP_SUFFIX) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Copies `file` into the next free slot (at least [`IMPORT_SLOT_BASE`], above
/// every existing slot) and returns it. The slot appears complete or not at
/// all (temporary file, then rename) and an existing file is never overwritten.
pub fn import(i: &Install, file: &Path) -> Result<SaveInfo> {
    let data = std::fs::read(file).with_context(|| t!("Could not read the save {path}", path = file.display()))?;
    if data.is_empty() {
        bail!("{}", t!("The save {path} is empty.", path = file.display()));
    }
    let dir = i.saves_dir();
    std::fs::create_dir_all(&dir).with_context(|| t!("Could not create the folder {path}", path = dir.display()))?;
    remove_stale_import_tmp(&dir);

    let tmp = dir.join(format!("{IMPORT_TMP_PREFIX}{}{IMPORT_TMP_SUFFIX}", std::process::id()));
    let written = std::fs::File::create(&tmp).and_then(|mut f| f.write_all(&data).and_then(|_| f.sync_all()));
    let placed = match written {
        Ok(()) => place_in_free_slot(&dir, &tmp),
        Err(e) => Err(e).with_context(|| t!("Could not write the save to {path}", path = dir.display())),
    };
    if placed.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    placed
}

/// Renames the finished `tmp` to the next free slot name.
fn place_in_free_slot(dir: &Path, tmp: &Path) -> Result<SaveInfo> {
    let used = used_numbers(dir);
    let above = used.iter().copied().max().and_then(|m| m.checked_add(1));
    let mut number = match above {
        Some(n) => n.max(IMPORT_SLOT_BASE),
        // Empty folder, or the highest slot is 0xffffffff: start at the base and search.
        None => IMPORT_SLOT_BASE,
    };
    for _ in 0..4096 {
        if used.contains(&number) {
            number = number.checked_add(1).unwrap_or(IMPORT_SLOT_BASE);
            continue;
        }
        let path = dir.join(format!("{}.save", slot_name(number)));
        match rename_new(tmp, &path) {
            Ok(()) => {
                let meta = std::fs::metadata(&path)?;
                return Ok(SaveInfo {
                    slot: slot_name(number),
                    number,
                    path,
                    size: meta.len(),
                    modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                number = number.checked_add(1).unwrap_or(IMPORT_SLOT_BASE);
            }
            Err(e) => return Err(e).with_context(|| t!("Could not create {path}", path = path.display())),
        }
    }
    Err(anyhow!("{}", t!("No free save slot found in {path}.", path = dir.display())))
}

// ------------------------------------------------- saves received from a host

/// File in the user folder (not in `saves`) that remembers which slots Sims4Friends
/// itself filled with a host's save, and with what content.
pub const IMPORT_MANIFEST: &str = "Sims4Friends_imports.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ImportRecord {
    slot: String,
    sha256: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ImportManifest {
    #[serde(default)]
    imports: Vec<ImportRecord>,
}

/// Result of [`import_host_save`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostImport {
    pub info: SaveInfo,
    /// `true` if an earlier, untouched import of Sims4Friends was replaced in place
    /// (same slot as before) instead of a new slot being taken.
    pub replaced_previous: bool,
    /// Slots of other earlier imports that are still exactly what Sims4Friends put
    /// there and are now out of date, but could not be removed (the game runs).
    pub superseded: Vec<String>,
    /// Such slots that were removed (the game was not running).
    pub removed: Vec<String>,
}

fn manifest_path(i: &Install) -> PathBuf {
    i.user_dir.join(IMPORT_MANIFEST)
}

/// The recorded imports that still exist and still have exactly the content
/// Sims4Friends wrote. A slot the player has saved into since is theirs: it drops
/// out of the list and is never replaced.
fn untouched_imports(i: &Install) -> Vec<ImportRecord> {
    let manifest: ImportManifest =
        std::fs::read(manifest_path(i)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let dir = i.saves_dir();
    let mut out: Vec<ImportRecord> = Vec::new();
    for rec in manifest.imports {
        // Only names Sims4Friends could have produced; the file is edited by hand at worst.
        if slot_number(&format!("{}.save", rec.slot)).is_none() || out.iter().any(|r| r.slot.eq_ignore_ascii_case(&rec.slot)) {
            continue;
        }
        let same = std::fs::File::open(dir.join(format!("{}.save", rec.slot)))
            .ok()
            .and_then(|f| sha256_reader(f).ok())
            .map(|h| h.eq_ignore_ascii_case(&rec.sha256))
            .unwrap_or(false);
        if same {
            out.push(rec);
        }
    }
    out
}

/// Makes the host's save `file` available in the saves folder.
///
/// A new slot is only taken when needed: with `may_replace` (the game is not
/// running) the newest earlier import that is still byte for byte what Sims4Friends
/// put there is replaced in place, so reconnecting after every save of the
/// host does not fill the folder with near-identical copies. Older imports
/// that are still untouched are out of date then and removed: a new slot was
/// only taken while the game ran. Saves of the player, and imports the player
/// has saved into, are never touched.
pub fn import_host_save(i: &Install, file: &Path, may_replace: bool) -> Result<HostImport> {
    let mut own = untouched_imports(i);
    let mut replaced_previous = false;
    let info = match own.last().cloned() {
        Some(previous) if may_replace => {
            let data =
                std::fs::read(file).with_context(|| t!("Could not read the save {path}", path = file.display()))?;
            if data.is_empty() {
                bail!("{}", t!("The save {path} is empty.", path = file.display()));
            }
            let path = i.saves_dir().join(format!("{}.save", previous.slot));
            write_atomic(&path, &data)?;
            own.pop();
            replaced_previous = true;
            let meta = std::fs::metadata(&path)?;
            SaveInfo {
                number: slot_number(&format!("{}.save", previous.slot)).unwrap_or(0),
                slot: previous.slot,
                path,
                size: meta.len(),
                modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            }
        }
        _ => import(i, file)?,
    };
    let sha256 = sha256_hex(&std::fs::read(&info.path)?);
    let mut removed = Vec::new();
    if may_replace {
        own.retain(|r| match std::fs::remove_file(i.saves_dir().join(format!("{}.save", r.slot))) {
            Ok(()) => {
                removed.push(r.slot.clone());
                false
            }
            Err(e) => {
                log::warn!("out of date copy {} not removed: {e}", r.slot);
                true
            }
        });
    }
    let superseded: Vec<String> = own.iter().map(|r| r.slot.clone()).collect();
    own.push(ImportRecord { slot: info.slot.clone(), sha256 });
    // Losing the manifest only costs the reuse next time; the import itself succeeded.
    match serde_json::to_vec_pretty(&ImportManifest { imports: own }) {
        Ok(json) => {
            if let Err(e) = write_atomic(&manifest_path(i), &json) {
                log::warn!("import manifest not written: {e:#}");
            }
        }
        Err(e) => log::warn!("import manifest not written: {e}"),
    }
    Ok(HostImport { info, replaced_previous, superseded, removed })
}

// ------------------------------------------------------ the shared save slot

/// Folder in the user folder (next to [`IMPORT_MANIFEST`], outside `saves`, so
/// the game never lists its files) that receives the copies made by
/// [`backup_before_pack_change`].
pub const BACKUP_DIR: &str = "Sims4Friends_Backups";

/// Folder in the user folder for mod files that were replaced by the host's.
pub const MOD_BACKUP_DIR: &str = "Sims4Friends_Mod-Backups";

/// Pause between two looks at a save that may be being written.
pub const STABLE_INTERVAL: Duration = Duration::from_secs(2);

/// Counts the bytes that pass through, so size and hash come from one read.
struct CountingReader<R> {
    inner: R,
    count: u64,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.count += n as u64;
        Ok(n)
    }
}

/// Describes the save file at `slot_path` (`slot` is the file name without
/// `.save`, `name` stays empty). Size and hash come from the same read.
pub fn save_ref(slot_path: &Path) -> Result<SaveRef> {
    let file = std::fs::File::open(slot_path)
        .with_context(|| t!("Could not read the save {path}", path = slot_path.display()))?;
    let mut reader = CountingReader { inner: file, count: 0 };
    let sha256 = sha256_reader(&mut reader)
        .with_context(|| t!("Could not read the save {path}", path = slot_path.display()))?;
    if reader.count == 0 {
        bail!("{}", t!("The save {path} is empty.", path = slot_path.display()));
    }
    let file_name = slot_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let slot = match file_name.len().checked_sub(".save".len()) {
        Some(cut) if file_name.is_char_boundary(cut) && file_name[cut..].eq_ignore_ascii_case(".save") => file_name[..cut].to_string(),
        _ => file_name,
    };
    Ok(SaveRef { slot, name: String::new(), size: reader.count, sha256 })
}

/// Size and modification time; `None` if the file is missing, empty or unreadable.
fn file_stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file() && m.len() > 0)?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Watches one save slot for a new state. The game does not write saves
/// atomically, so a change is only reported once size and modification time
/// were the same on two checks in a row; only then is the file hashed.
#[derive(Debug, Clone)]
pub struct SaveWatch {
    path: PathBuf,
    base: SaveRef,
    /// Size and time seen by the previous check.
    last: Option<(u64, SystemTime)>,
    /// Size and time of the file content last hashed (saves hashing it again).
    hashed: Option<(u64, SystemTime)>,
}

impl SaveWatch {
    /// Watches `slot_path` for content other than `base`.
    pub fn new(slot_path: impl Into<PathBuf>, base: SaveRef) -> SaveWatch {
        SaveWatch { path: slot_path.into(), base, last: None, hashed: None }
    }

    /// The state changes are measured against (the last one reported).
    pub fn base(&self) -> &SaveRef {
        &self.base
    }

    /// Measures against `base` from now on and looks at the file afresh. Used
    /// with the earlier base when a reported state could not be used: the
    /// same file content is then reported again.
    pub fn set_base(&mut self, base: SaveRef) {
        self.base = base;
        self.last = None;
        self.hashed = None;
    }

    /// One check. Returns the new state when the file differs from the base
    /// and has not changed since the previous check; that state becomes the
    /// new base, so every change is reported once. A missing, empty or
    /// unreadable file is "not ready", never a change.
    pub fn poll(&mut self) -> Option<SaveRef> {
        let now = file_stamp(&self.path);
        let previous = std::mem::replace(&mut self.last, now);
        let now = now?;
        if previous != Some(now) || self.hashed == Some(now) {
            return None;
        }
        let mut current = save_ref(&self.path).ok()?;
        if file_stamp(&self.path) != Some(now) {
            // Written to while hashing: look again next time.
            self.last = None;
            return None;
        }
        self.hashed = Some(now);
        if current.size == self.base.size && current.sha256.eq_ignore_ascii_case(&self.base.sha256) {
            return None;
        }
        current.slot = self.base.slot.clone();
        current.name = self.base.name.clone();
        self.base = current.clone();
        Some(current)
    }
}

/// A save last written this long ago is not being written now.
const CLEARLY_OLD: Duration = Duration::from_secs(60);
/// Looks [`wait_until_calm`] takes before it gives up.
const CALM_LOOKS: u32 = 15;

/// Waits until the save at `slot_path` stands still: same size and time on
/// two looks `interval` apart. A save that is clearly old needs no wait; a
/// modification time in the future is treated like a fresh one. Fails if the
/// file is missing (or empty) twice in a row or never comes to rest.
pub fn wait_until_calm(slot_path: &Path, interval: Duration, sleep: &mut dyn FnMut(Duration)) -> Result<()> {
    let mut seen = file_stamp(slot_path);
    if seen.and_then(|(_, time)| time.elapsed().ok()).is_some_and(|age| age >= CLEARLY_OLD) {
        return Ok(());
    }
    for _ in 0..CALM_LOOKS {
        sleep(interval);
        let now = file_stamp(slot_path);
        match (seen, now) {
            (None, None) => bail!("{}", t!("The save {path} is missing or empty.", path = slot_path.display())),
            (Some(before), Some(now)) if before == now => return Ok(()),
            _ => seen = now,
        }
    }
    bail!("{}", t!("The save {path} is being written right now. Please try again in a moment.", path = slot_path.display()))
}

/// Copies the shared save into [`BACKUP_DIR`] before the game is started with
/// packs switched off (the game may drop content of missing packs from a save).
/// Never overwrites an existing copy; returns the path of the new one.
pub fn backup_before_pack_change(i: &Install, slot_path: &Path, now: SystemTime) -> Result<PathBuf> {
    let mut src = std::fs::File::open(slot_path)
        .with_context(|| t!("Could not read the save {path}", path = slot_path.display()))?;
    let dir = i.user_dir.join(BACKUP_DIR);
    std::fs::create_dir_all(&dir).with_context(|| t!("Could not create the folder {path}", path = dir.display()))?;
    let file_name = slot_path.file_name().ok_or_else(|| anyhow!("{}", t!("{path} is not a file.", path = slot_path.display())))?;
    let base = with_suffix(&dir.join(file_name), &format!(".sims4friends-{}.bak", timestamp(now)));
    for n in 1..=1000u32 {
        let path = if n == 1 { base.clone() } else { with_suffix(&base, &format!("-{n}")) };
        if path.exists() {
            continue;
        }
        // Under its final name a copy is always complete.
        let part = with_suffix(&path, ".unfinished");
        let mut dst = std::fs::File::create(&part).with_context(|| t!("Could not create {path}", path = part.display()))?;
        let copied = std::io::copy(&mut src, &mut dst).and_then(|_| dst.sync_all());
        drop(dst);
        if let Err(e) = copied.and_then(|()| std::fs::rename(&part, &path)) {
            let _ = std::fs::remove_file(&part);
            return Err(e).with_context(|| t!("Could not make a backup of {path}", path = slot_path.display()));
        }
        return Ok(path);
    }
    Err(anyhow!("{}", t!("No free name for the backup found in {path}.", path = dir.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{write, write_with_mtime, Fixture};
    use std::time::Duration;

    #[test]
    fn names() {
        assert_eq!(slot_number("Slot_00000002.save"), Some(2));
        assert_eq!(slot_number("slot_0000001A.SAVE"), Some(26));
        assert_eq!(slot_number("Slot_87654321.save.BACKUP_BY_X_123"), None);
        assert_eq!(slot_number("Slot_00000002.save.ver0"), None);
        assert_eq!(slot_number("Slot_0000002.save"), None);
        assert_eq!(slot_number("Slot_0000000g.save"), None);
        assert_eq!(slot_number("Slöt_00000002.save"), None);
        assert_eq!(slot_name(26), "Slot_0000001a");
    }

    #[test]
    fn brought_to_front_only_by_date() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        let (a, b) = (i.saves_dir().join("Slot_00000001.save"), i.saves_dir().join("Slot_00000002.save"));
        let t = SystemTime::now();
        write_with_mtime(&a, b"shared", t - Duration::from_secs(500));
        bring_to_front(&i, &a).unwrap();
        assert_eq!(std::fs::metadata(&a).unwrap().modified().unwrap(), newest(&i).unwrap().modified);
        // Even a save dated into the future does not stay in front.
        write_with_mtime(&b, b"other", t + Duration::from_secs(5000));
        assert_eq!(newest(&i).unwrap().path, b);
        bring_to_front(&i, &a).unwrap();
        let first = newest(&i).unwrap();
        assert_eq!((first.path.as_path(), std::fs::read(&a).unwrap()), (a.as_path(), b"shared".to_vec()));
        // In front already: the date stays.
        bring_to_front(&i, &a).unwrap();
        assert_eq!(newest(&i).unwrap(), first);
        assert!(bring_to_front(&i, &i.saves_dir().join("Slot_00000009.save")).is_err());
    }

    #[test]
    fn list_and_newest() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        assert!(list(&i).is_empty());
        assert!(newest(&i).is_none());
        let s = i.saves_dir();
        let t = SystemTime::now();
        write_with_mtime(&s.join("Slot_00000002.save"), b"old", t - Duration::from_secs(500));
        write_with_mtime(&s.join("Slot_00000003.save"), b"newer", t - Duration::from_secs(10));
        write_with_mtime(&s.join("Slot_00000003.save.ver0"), b"bak", t);
        write_with_mtime(&s.join("Slot_87654321.save.BACKUP_BY_S4MP_1"), b"foreign", t);
        write(&s.join("notes.txt"), b"x");
        let l = list(&i);
        assert_eq!(l.iter().map(|x| x.slot.as_str()).collect::<Vec<_>>(), vec!["Slot_00000003", "Slot_00000002"]);
        assert_eq!(l[0].size, 5);
        assert_eq!(newest(&i).unwrap().number, 3);
    }

    #[test]
    fn import_uses_high_free_slot_and_never_overwrites() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        let src = fx.root().join("host.save");
        write(&src, b"host-save-data");
        write(&i.saves_dir().join("Slot_00000002.save"), b"mine");

        let a = import(&i, &src).unwrap();
        assert_eq!(a.slot, "Slot_5a000000");
        assert_eq!(a.path, i.saves_dir().join("Slot_5a000000.save"));
        assert_eq!(std::fs::read(&a.path).unwrap(), b"host-save-data");
        let b = import(&i, &src).unwrap();
        assert_eq!(b.slot, "Slot_5a000001");
        // untouched
        assert_eq!(std::fs::read(i.saves_dir().join("Slot_00000002.save")).unwrap(), b"mine");
        assert_eq!(std::fs::read(&a.path).unwrap(), b"host-save-data");
    }

    #[test]
    fn import_goes_above_existing_high_slots_including_backups() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        let src = fx.root().join("host.save");
        write(&src, b"data");
        write(&i.saves_dir().join("Slot_87654321.save"), b"other");
        write(&i.saves_dir().join("Slot_87654322.save.ver0"), b"backup only");
        let a = import(&i, &src).unwrap();
        assert_eq!(a.slot, "Slot_87654323");
    }

    #[test]
    fn import_wraps_when_top_slot_is_taken() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        let src = fx.root().join("host.save");
        write(&src, b"data");
        write(&i.saves_dir().join("Slot_ffffffff.save"), b"top");
        write(&i.saves_dir().join("Slot_5a000000.save"), b"taken");
        let a = import(&i, &src).unwrap();
        assert_eq!(a.slot, "Slot_5a000001");
        assert_eq!(std::fs::read(i.saves_dir().join("Slot_5a000000.save")).unwrap(), b"taken");
    }

    #[test]
    fn import_errors_name_the_save() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        assert!(import(&i, &fx.root().join("missing.save")).unwrap_err().to_string().contains("save"));
        let empty = fx.root().join("empty.save");
        write(&empty, b"");
        assert!(import(&i, &empty).unwrap_err().to_string().contains("empty"));
    }

    fn save_files(i: &Install) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(i.saves_dir()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// Reconnecting after the host saved again must not pile up copies.
    #[test]
    fn host_save_replaces_sims4friendss_own_untouched_import() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        let src = fx.root().join("host.save");
        write(&i.saves_dir().join("Slot_00000002.save"), b"mine");

        write(&src, b"host save, version 1");
        let a = import_host_save(&i, &src, true).unwrap();
        assert_eq!((a.info.slot.as_str(), a.replaced_previous, a.superseded.len()), ("Slot_5a000000", false, 0));
        assert!(fx.user_dir.join(IMPORT_MANIFEST).is_file());

        for round in 2..6 {
            let content = format!("host save, version {round}, a little longer each time {}", "x".repeat(round));
            write(&src, content.as_bytes());
            let b = import_host_save(&i, &src, true).unwrap();
            assert_eq!((b.info.slot.as_str(), b.replaced_previous), ("Slot_5a000000", true), "round {round}");
            assert_eq!(b.info.size, content.len() as u64);
            assert!(b.superseded.is_empty());
            assert_eq!(std::fs::read(&b.info.path).unwrap(), content.as_bytes());
        }
        assert_eq!(save_files(&i), vec!["Slot_00000002.save", "Slot_5a000000.save"]);
        assert_eq!(std::fs::read(i.saves_dir().join("Slot_00000002.save")).unwrap(), b"mine");
    }

    /// What the player saved into an imported slot is theirs and stays.
    #[test]
    fn host_save_never_replaces_a_slot_the_player_saved_into() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        let src = fx.root().join("host.save");
        write(&src, b"host v1");
        let a = import_host_save(&i, &src, true).unwrap();
        // The player keeps playing in that slot and saves.
        write(&a.info.path, b"my own progress in the imported slot");

        write(&src, b"host v2");
        let b = import_host_save(&i, &src, true).unwrap();
        assert_eq!((b.info.slot.as_str(), b.replaced_previous), ("Slot_5a000001", false));
        assert!(b.superseded.is_empty() && b.removed.is_empty(), "the modified slot is not ours any more: {b:?}");
        assert_eq!(std::fs::read(&a.info.path).unwrap(), b"my own progress in the imported slot");

        // A deleted import and a damaged manifest are no problem either.
        std::fs::remove_file(&b.info.path).unwrap();
        let c = import_host_save(&i, &src, true).unwrap();
        assert!(!c.replaced_previous);
        write(&fx.user_dir.join(IMPORT_MANIFEST), b"{ not json");
        write(&src, b"host v3");
        let d = import_host_save(&i, &src, true).unwrap();
        assert!(!d.replaced_previous);
        assert_eq!(std::fs::read(&a.info.path).unwrap(), b"my own progress in the imported slot");
        // Slots named in a hand-edited manifest are never trusted blindly.
        write(&i.saves_dir().join("Slot_00000002.save"), b"mine");
        let forged = format!(
            r#"{{"imports":[{{"slot":"../Options","sha256":"00"}},{{"slot":"Slot_00000002","sha256":"{}"}}]}}"#,
            sha256_hex(b"something else")
        );
        write(&fx.user_dir.join(IMPORT_MANIFEST), forged.as_bytes());
        let e = import_host_save(&i, &src, true).unwrap();
        assert!(!e.replaced_previous);
        assert_eq!(std::fs::read(i.saves_dir().join("Slot_00000002.save")).unwrap(), b"mine");
    }

    /// While the game runs nothing is replaced; the older imports are named instead.
    #[test]
    fn host_save_takes_a_new_slot_while_the_game_runs() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        let src = fx.root().join("host.save");
        write(&src, b"host v1");
        let a = import_host_save(&i, &src, false).unwrap();
        write(&src, b"host v2");
        let b = import_host_save(&i, &src, false).unwrap();
        assert_eq!((b.info.slot.as_str(), b.replaced_previous), ("Slot_5a000001", false));
        assert_eq!(b.superseded, vec![a.info.slot.clone()]);
        assert_eq!(std::fs::read(&a.info.path).unwrap(), b"host v1");

        // Later, with the game closed, the newest import is reused and the older one removed.
        write(&src, b"host v3");
        let c = import_host_save(&i, &src, true).unwrap();
        assert_eq!((c.info.slot.as_str(), c.replaced_previous), ("Slot_5a000001", true));
        assert!(c.superseded.is_empty());
        assert_eq!(c.removed, vec!["Slot_5a000000".to_string()]);
        assert_eq!(save_files(&i), vec!["Slot_5a000001.save"]);
        // Forgotten as well: nothing is named or removed a second time.
        let d = import_host_save(&i, &src, true).unwrap();
        assert!(d.superseded.is_empty() && d.removed.is_empty());
        assert!(import_host_save(&i, &fx.root().join("missing.save"), true).is_err());
    }

    #[test]
    fn save_ref_describes_the_file() {
        let fx = Fixture::steam("1.0.0.0");
        let path = fx.install().saves_dir().join("Slot_0000001a.save");
        write(&path, b"family save");
        let r = save_ref(&path).unwrap();
        assert_eq!(r, SaveRef { slot: "Slot_0000001a".into(), name: String::new(), size: 11, sha256: sha256_hex(b"family save") });
        let other = fx.root().join("export.SAVE");
        write(&other, b"x");
        assert_eq!(save_ref(&other).unwrap().slot, "export");
        assert!(save_ref(&fx.root().join("missing.save")).unwrap_err().to_string().contains("save"));
        write(&path, b"");
        assert!(save_ref(&path).unwrap_err().to_string().contains("empty"));
    }

    /// The game writes in several steps: a change counts only once the file
    /// stood still between two checks, and each change is reported once.
    #[test]
    fn save_watch_reports_a_change_only_after_two_calm_checks() {
        let fx = Fixture::steam("1.0.0.0");
        let path = fx.install().saves_dir().join("Slot_00000002.save");
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_185_190);
        write_with_mtime(&path, b"state 1", t);
        let mut base = save_ref(&path).unwrap();
        base.name = "Family".into();
        let mut w = SaveWatch::new(&path, base.clone());
        assert_eq!((w.poll(), w.poll(), w.poll()), (None, None, None), "unchanged");

        // The game starts writing: first a part, then more.
        write_with_mtime(&path, b"state", t + Duration::from_secs(10));
        assert_eq!(w.poll(), None);
        write_with_mtime(&path, b"state 2, longer", t + Duration::from_secs(11));
        assert_eq!(w.poll(), None, "changed since the previous check");
        let r = w.poll().expect("calm for two checks");
        assert_eq!(r, SaveRef { slot: "Slot_00000002".into(), name: "Family".into(), size: 15, sha256: sha256_hex(b"state 2, longer") });
        assert_eq!(w.base(), &r);
        assert_eq!((w.poll(), w.poll()), (None, None), "reported once");

        // Same size, new content: only the hash can tell.
        write_with_mtime(&path, b"state 3, longer", t + Duration::from_secs(20));
        assert_eq!(w.poll(), None);
        assert_eq!(w.poll().map(|r| r.sha256), Some(sha256_hex(b"state 3, longer")));

        // Saved again without a change of content: nothing to report.
        write_with_mtime(&path, b"state 3, longer", t + Duration::from_secs(30));
        assert_eq!((w.poll(), w.poll()), (None, None));

        // Gone or emptied while the game rewrites it: not ready, not a change.
        std::fs::remove_file(&path).unwrap();
        assert_eq!((w.poll(), w.poll()), (None, None));
        write_with_mtime(&path, b"", t + Duration::from_secs(40));
        assert_eq!((w.poll(), w.poll()), (None, None));
        write_with_mtime(&path, b"state 4", t + Duration::from_secs(50));
        assert_eq!(w.poll(), None);
        assert_eq!(w.poll().map(|r| r.size), Some(7));
    }

    #[test]
    fn wait_until_calm_takes_two_equal_looks_unless_the_save_is_old() {
        let fx = Fixture::steam("1.0.0.0");
        let path = fx.install().saves_dir().join("Slot_00000002.save");
        let now = SystemTime::now();
        let (hour, second) = (Duration::from_secs(3600), Duration::from_secs(1));
        // Clearly old: no pause at all.
        write_with_mtime(&path, b"state 1", now - hour);
        wait_until_calm(&path, second, &mut |_| panic!("no wait")).unwrap();
        // Fresh, or dated in the future: two looks.
        for mtime in [now, now + hour] {
            write_with_mtime(&path, b"state 1", mtime);
            let mut pauses = Vec::new();
            wait_until_calm(&path, second, &mut |d| pauses.push(d)).unwrap();
            assert_eq!(pauses, vec![second]);
        }
        // Written to during the first two pauses: the third one settles it.
        let mut n = 0;
        wait_until_calm(&path, second, &mut |_| {
            n += 1;
            if n <= 2 {
                write_with_mtime(&path, &vec![b'x'; 10 + n], now);
            }
        })
        .unwrap();
        assert_eq!(n, 3);
        // Never at rest, or gone.
        let mut len = 0;
        let err = wait_until_calm(&path, second, &mut |_| {
            len += 1;
            write(&path, &vec![b'x'; len]);
        })
        .unwrap_err();
        assert!(err.to_string().contains("is being written"), "{err}");
        assert!(wait_until_calm(&fx.root().join("missing.save"), second, &mut |_| {}).unwrap_err().to_string().contains("missing"));
    }

    /// A reported state that could not be used is reported again.
    #[test]
    fn watch_reports_again_after_the_base_was_put_back() {
        let fx = Fixture::steam("1.0.0.0");
        let path = fx.install().saves_dir().join("Slot_00000002.save");
        write(&path, b"state 1");
        let first = save_ref(&path).unwrap();
        let mut watch = SaveWatch::new(&path, first.clone());
        // A modification time in the future does not matter.
        write_with_mtime(&path, b"state 2!", SystemTime::now() + Duration::from_secs(3600));
        assert_eq!(watch.poll(), None);
        let second = watch.poll().expect("calm on the second look");
        assert_eq!(watch.poll(), None);
        watch.set_base(first);
        assert_eq!(watch.poll(), None);
        assert_eq!(watch.poll(), Some(second));
    }

    /// A slot appears complete or not at all, and a name taken in the last
    /// moment is never overwritten.
    #[test]
    fn import_leaves_no_half_written_slot() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        let src = fx.root().join("host.save");
        write(&src, b"host data");
        // Left behind by an import that was cut off.
        write(&i.saves_dir().join("Sims4Friends_import.1.tmp"), b"half");
        let a = import(&i, &src).unwrap();
        assert_eq!(save_files(&i), vec!["Slot_5a000000.save"]);

        let tmp = i.saves_dir().join("Sims4Friends_import.2.tmp");
        write(&tmp, b"new");
        assert_eq!(rename_new(&tmp, &a.path).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&a.path).unwrap(), b"host data");
        assert_eq!(place_in_free_slot(&i.saves_dir(), &tmp).unwrap().slot, "Slot_5a000001");
        assert!(!tmp.exists());
    }

    #[test]
    fn backup_before_pack_change_never_overwrites() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        let slot = i.saves_dir().join("Slot_00000002.save");
        write(&slot, b"before");
        // 2026-12-13 18:06:30 UTC
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_185_190);
        let a = backup_before_pack_change(&i, &slot, now).unwrap();
        assert_eq!(a, fx.user_dir.join(BACKUP_DIR).join("Slot_00000002.save.sims4friends-20261213-180630.bak"));
        assert_eq!(std::fs::read(&a).unwrap(), b"before");

        write(&slot, b"after");
        let b = backup_before_pack_change(&i, &slot, now).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"before", "first copy untouched");
        assert_eq!(std::fs::read(&b).unwrap(), b"after");
        // The copies are invisible to the game and to the slot numbering.
        assert_eq!(list(&i).len(), 1);
        assert_eq!(std::fs::read(&slot).unwrap(), b"after");
        assert!(backup_before_pack_change(&i, &i.saves_dir().join("Slot_00000009.save"), now).is_err());
    }
}
