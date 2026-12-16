//! Inventory of a Mods folder for comparing mod sets between players.

use sims4friends_proto::ModEntry;
use std::collections::BTreeMap;
use std::path::Path;

/// Extensions that never matter for compatibility (logs, configs, caches, notes)
/// and Sims4Friends's own unfinished downloads (`*.sims4friends-new`, `*.part`).
pub const SKIP_EXTENSIONS: &[&str] = &["log", "cfg", "cache", "txt", "html", "htm", "sims4friends-new", "s4together-new", "s4together-neu", "part"];

/// Folders deeper than this are ignored (the game itself only looks 5 deep).
const MAX_DEPTH: usize = 8;

/// Result of [`diff`], all lists sorted by path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModDiff {
    /// The host has these, we do not.
    pub missing: Vec<ModEntry>,
    /// We have these, the host does not.
    pub extra: Vec<ModEntry>,
    /// Same path, different content: `(local, host)`.
    pub different: Vec<(ModEntry, ModEntry)>,
}

impl ModDiff {
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty() && self.different.is_empty()
    }
}

/// `true` for entries that are skipped entirely: Sims4Friends's own folder (top level
/// only) and everything of the conflicting multiplayer mod, which must never be opened.
fn skip_entry(name: &str, depth: usize) -> bool {
    let lower = name.to_lowercase();
    (depth == 0 && crate::modinstall::is_own_dir(name)) || lower.starts_with("s4mp")
}

fn skip_file(name: &str) -> bool {
    match name.rsplit_once('.') {
        Some((_, ext)) => SKIP_EXTENSIONS.iter().any(|s| s.eq_ignore_ascii_case(ext)),
        None => false,
    }
}

fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<ModEntry>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if skip_entry(&name, depth) {
            continue;
        }
        let rel_path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            if depth < MAX_DEPTH {
                walk(&entry.path(), &rel_path, depth + 1, out);
            }
        } else if ft.is_file() && !skip_file(&name) {
            let Ok(meta) = entry.metadata() else { continue };
            let Ok(file) = std::fs::File::open(entry.path()) else { continue };
            let Ok(sha256) = sims4friends_proto::auth::sha256_reader(file) else { continue };
            out.push(ModEntry { path: rel_path, size: meta.len(), sha256 });
        }
    }
}

/// All mod files below `mods_dir`, sorted by path. Relative paths use `/`.
pub fn scan(mods_dir: &Path) -> Vec<ModEntry> {
    let mut out = Vec::new();
    walk(mods_dir, "", 0, &mut out);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Compares two inventories. Paths are matched case-insensitively (Windows file systems).
pub fn diff(local: &[ModEntry], host: &[ModEntry]) -> ModDiff {
    let key = |e: &ModEntry| e.path.to_lowercase();
    let local_map: BTreeMap<String, &ModEntry> = local.iter().map(|e| (key(e), e)).collect();
    let host_map: BTreeMap<String, &ModEntry> = host.iter().map(|e| (key(e), e)).collect();
    let mut d = ModDiff::default();
    for (k, h) in &host_map {
        match local_map.get(k) {
            None => d.missing.push((*h).clone()),
            Some(l) if l.sha256 != h.sha256 || l.size != h.size => d.different.push(((*l).clone(), (*h).clone())),
            Some(_) => {}
        }
    }
    for (k, l) in &local_map {
        if !host_map.contains_key(k) {
            d.extra.push((*l).clone());
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::write;
    use sims4friends_proto::auth::sha256_hex;

    #[test]
    fn scan_skips_own_folder_noise_and_conflicting_mod() {
        let dir = tempfile::tempdir().unwrap();
        let m = dir.path();
        write(&m.join("Resource.cfg"), b"cfg");
        write(&m.join("a.package"), b"aaa");
        write(&m.join("mc_cmd_center.ts4script"), b"script");
        write(&m.join("mc_cmd_center.log"), b"log");
        write(&m.join("readme.TXT"), b"txt");
        write(&m.join("page.html"), b"html");
        write(&m.join("x.cache"), b"cache");
        // an interrupted mod sync must not show up as a mod (or be offered to others)
        write(&m.join("a.package.sims4friends-new"), b"half");
        write(&m.join("Sub").join("b.package.sims4friends-new.part"), b"half");
        write(&m.join("Sub").join("Deep").join("b.package"), b"bbbb");
        write(&m.join("Sims4Friends").join("sims4friends.ts4script"), b"own");
        write(&m.join("Sims4Friends").join("sims4friends.json"), b"{}");
        write(&m.join("Sub").join("Sims4Friends").join("c.package"), b"not ours");
        write(&m.join("S4MP_release.ts4script"), b"never opened");
        write(&m.join("S4MP_native").join("lib.dll"), b"never opened");
        write(&m.join("S4MP_logs").join("log.bin"), b"never opened");
        write(&m.join("Sub").join("s4mpconfig.json"), b"never opened");

        let got = scan(m);
        let paths: Vec<&str> = got.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, vec!["Sub/Deep/b.package", "Sub/Sims4Friends/c.package", "a.package", "mc_cmd_center.ts4script"]);
        assert_eq!(got[0].size, 4);
        assert_eq!(got[0].sha256, sha256_hex(b"bbbb"));
        assert_eq!(got[2].sha256, sha256_hex(b"aaa"));
        assert!(scan(&m.join("does-not-exist")).is_empty());
    }

    fn e(path: &str, content: &[u8]) -> ModEntry {
        ModEntry { path: path.into(), size: content.len() as u64, sha256: sha256_hex(content) }
    }

    #[test]
    fn diff_reports_missing_extra_different() {
        let local = vec![e("a.package", b"1"), e("Sub/b.package", b"2"), e("only-local.package", b"3")];
        let host = vec![e("A.package", b"1"), e("sub/b.package", b"CHANGED"), e("only-host.ts4script", b"4")];
        let d = diff(&local, &host);
        assert_eq!(d.missing, vec![e("only-host.ts4script", b"4")]);
        assert_eq!(d.extra, vec![e("only-local.package", b"3")]);
        assert_eq!(d.different, vec![(e("Sub/b.package", b"2"), e("sub/b.package", b"CHANGED"))]);
        assert!(!d.is_empty());
        assert!(diff(&local, &local).is_empty());
        assert!(diff(&[], &[]).is_empty());
    }
}
