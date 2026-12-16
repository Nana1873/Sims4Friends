//! What the host hands out to clients, and the rules for mod file paths.

use sims4friends_doctor::{modinstall, modlist, Install};
use sims4friends_net::FileProvider;
use sims4friends_proto::{FileKind, ModEntry};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Only these kinds of files are ever copied between Mods folders.
const SYNC_EXTENSIONS: &[&str] = &["package", "ts4script"];

/// `true` if `rel` (a `/`-separated path below Mods) may be served or written
/// by mod sync: a plain relative path, not Sims4Friends's own folder, nothing of the
/// other multiplayer mod (by name), and a mod file extension.
pub fn is_syncable_mod_path(rel: &str) -> bool {
    if !sims4friends_net::host::is_safe_relative_name(rel) {
        return false;
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() > 9 || parts.iter().any(|p| p.to_lowercase().starts_with("s4mp")) {
        return false;
    }
    if modinstall::is_own_dir(parts[0]) {
        return false;
    }
    match parts[parts.len() - 1].rsplit_once('.') {
        Some((stem, ext)) => !stem.is_empty() && SYNC_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)),
        None => false,
    }
}

/// Joins `rel` onto `mods_dir` and makes sure the existing part of the result
/// really lies inside the Mods folder (no links leading elsewhere).
pub fn mod_path_inside(mods_dir: &Path, rel: &str) -> Option<PathBuf> {
    if !is_syncable_mod_path(rel) {
        return None;
    }
    let root = mods_dir.canonicalize().ok()?;
    let mut full = root.clone();
    for part in rel.split('/') {
        full.push(part);
    }
    // Check the deepest ancestor that exists.
    let mut probe = full.clone();
    while !probe.exists() {
        probe = probe.parent()?.to_path_buf();
    }
    if probe.canonicalize().ok()?.starts_with(&root) {
        Some(full)
    } else {
        None
    }
}

struct ModListCache {
    paths: HashSet<String>,
}

/// The host's [`FileProvider`].
pub struct HostFiles {
    install: Install,
    exe: PathBuf,
    work: PathBuf,
    save: Mutex<Option<PathBuf>>,
    modlist: Mutex<Option<ModListCache>>,
}

impl HostFiles {
    pub fn new(install: Install, exe: PathBuf, work: PathBuf) -> HostFiles {
        HostFiles { install, exe, work, save: Mutex::new(None), modlist: Mutex::new(None) }
    }

    /// Sets the (snapshot of the) save that is handed out.
    pub fn set_save(&self, path: Option<PathBuf>) {
        *self.save.lock().unwrap_or_else(|e| e.into_inner()) = path;
    }

    fn modlist_file(&self) -> PathBuf {
        self.work.join("modlist.json")
    }

    /// Makes sure the mod list file exists. The Mods folder is scanned (and
    /// hashed) once per launcher run; the host calls this from a background
    /// thread at start so requests are answered immediately.
    pub fn refresh_modlist(&self) -> bool {
        let mut cache = self.modlist.lock().unwrap_or_else(|e| e.into_inner());
        if cache.is_some() && self.modlist_file().is_file() {
            return true;
        }
        let entries: Vec<ModEntry> = modlist::scan(&self.install.mods_dir);
        let Ok(json) = serde_json::to_vec(&entries) else { return false };
        if std::fs::write(self.modlist_file(), json).is_err() {
            return false;
        }
        *cache = Some(ModListCache { paths: entries.into_iter().map(|e| e.path).collect() });
        true
    }

    fn listed(&self, name: &str) -> bool {
        if !self.refresh_modlist() {
            return false;
        }
        self.modlist.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| c.paths.contains(name)).unwrap_or(false)
    }
}

impl FileProvider for HostFiles {
    fn resolve(&self, what: FileKind, name: &str) -> Option<(PathBuf, String)> {
        match what {
            FileKind::Launcher => {
                let shown = self.exe.file_name()?.to_string_lossy().into_owned();
                Some((self.exe.clone(), shown))
            }
            FileKind::Mod => {
                let path = modinstall::script_path(&self.install);
                path.is_file().then(|| (path, modinstall::SCRIPT_NAME.to_string()))
            }
            FileKind::Save => {
                let path = self.save.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
                let shown = path.file_name()?.to_string_lossy().into_owned();
                path.is_file().then_some((path, shown))
            }
            FileKind::ModList => self.refresh_modlist().then(|| (self.modlist_file(), "modlist.json".to_string())),
            FileKind::ModFile => {
                // Only files that are in the list we hand out, and only by safe names.
                if !is_syncable_mod_path(name) || !self.listed(name) {
                    return None;
                }
                let path = mod_path_inside(&self.install.mods_dir, name)?;
                path.is_file().then(|| (path, name.to_string()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syncable_paths() {
        for ok in ["a.package", "Folder/Sub folder/b.ts4script", "x/Y.PACKAGE"] {
            assert!(is_syncable_mod_path(ok), "{ok}");
        }
        for bad in [
            "",
            "../a.package",
            "a/../b.package",
            "/a.package",
            "C:/a.package",
            "a\\b.package",
            "Sims4Friends/sims4friends.ts4script",
            "sims4friends/x.package",
            "S4Together/s4together.ts4script",
            "S4MP_release.ts4script",
            "x/s4mp_native/y.package",
            "readme.txt",
            "tool.exe",
            ".package",
            "noext",
        ] {
            assert!(!is_syncable_mod_path(bad), "{bad}");
        }
    }

    #[test]
    fn path_stays_inside_mods() {
        let dir = std::env::temp_dir().join(format!("sims4friends-files-test-{}", std::process::id()));
        let mods = dir.join("Mods");
        std::fs::create_dir_all(mods.join("sub")).unwrap();
        let p = mod_path_inside(&mods, "sub/new/a.package").unwrap();
        assert!(p.starts_with(mods.canonicalize().unwrap()));
        assert!(mod_path_inside(&mods, "../a.package").is_none());
        assert!(mod_path_inside(&dir.join("missing"), "a.package").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
