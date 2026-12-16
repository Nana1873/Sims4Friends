//! Finding problems and fixing them.

use crate::sys::{FirewallRule, RealSystem, System, FIREWALL_RULE_NAME};
use crate::util::{backup_file, plain_path, same_path, timestamp, unique_path, write_atomic};
use crate::{
    game_version, gameupdate, last_run_game_version, modinstall, options, selfupdate, steam, user_dir_candidates, Install,
    Platform,
};
use anyhow::{anyhow, bail, Context, Result};
use sims4friends_lang::t;
use serde::{Deserialize, Serialize};
use sims4friends_proto::version::cmp_versions;
use sims4friends_proto::{ModConfig, Role};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Folder below the user folder that receives deactivated conflicting mods.
pub const QUARANTINE_DIR: &str = "Sims4Friends_disabled";
/// Its names up to version 0.4. Next to a Mods folder on another drive it stays.
const OLD_QUARANTINE_DIRS: [&str; 2] = ["S4Together_disabled", "S4Together_deaktiviert"];
/// File inside each quarantine folder that remembers where the entries came from.
const QUARANTINE_MANIFEST: &str = "sims4friends-restore.json";
/// Its name up to version 0.4.
const OLD_QUARANTINE_MANIFEST: &str = "s4together-restore.json";
/// The cache that goes stale after a game update; the game regenerates it.
const THUMB_CACHE: &str = "localthumbcache.package";
/// The `Resource.cfg` the game itself creates.
pub const RESOURCE_CFG: &str = "Priority 500\r\nPackedFile *.package\r\nPackedFile */*.package\r\nPackedFile */*/*.package\r\nPackedFile */*/*/*.package\r\nPackedFile */*/*/*/*.package\r\nPackedFile */*/*/*/*/*.package\r\n";
/// How deep below `Mods` conflicting entries are searched.
const CONFLICT_SCAN_DEPTH: usize = 5;

/// How bad a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Good to know, nothing to do.
    Info,
    /// Should be fixed, play may still work.
    Warn,
    /// Multiplayer will not work until this is fixed.
    Blocker,
}

/// One detected problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Stable identifier, e.g. `options.script_mods_disabled`.
    pub id: &'static str,
    pub severity: Severity,
    /// Description for the user, in the player's language.
    pub text: String,
    /// The automatic fix, if there is one.
    pub fix: Option<Fix>,
}

/// One automatic repair. Each variant is a single action; see [`Fix::describe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// Set a key in `Options.ini` (a timestamped backup is written first).
    SetOption { key: String, value: String },
    /// Create `Mods` with a standard `Resource.cfg`.
    CreateModsFolder,
    /// Create the standard `Resource.cfg` (never overwrites one).
    CreateResourceCfg,
    /// Install the embedded Sims4Friends mod into `Mods/Sims4Friends`.
    InstallMod,
    /// Move conflicting multiplayer-mod entries into the quarantine folder
    /// (undo: [`restore_conflicts`]).
    QuarantineConflicts { entries: Vec<PathBuf> },
    /// Ask Steam / the EA app to update the game.
    UpdateGame,
    /// Delete a regenerated cache file.
    DeleteCache { file: PathBuf },
    /// Add the inbound firewall rule for the launcher (needs elevation).
    AddFirewallRule { program: PathBuf, replace: bool },
    /// Remove leftovers of earlier launcher self-updates.
    RemoveLeftovers { files: Vec<PathBuf> },
}

impl Fix {
    /// `true` for fixes that only ask someone else to act (the store, the
    /// Windows elevation prompt): a successful [`apply`] then means "requested",
    /// not "repaired" - only a later [`diagnose`] can tell.
    pub fn only_requests(&self) -> bool {
        matches!(self, Fix::UpdateGame | Fix::AddFirewallRule { .. })
    }

    /// One line in the player's language: what applying this fix will do.
    pub fn describe(&self) -> String {
        match self {
            Fix::SetOption { key, value } => t!("Set “{key} = {value}” in the Options.ini (a backup is made first).", key, value),
            Fix::CreateModsFolder => t!("Create the Mods folder with a standard Resource.cfg."),
            Fix::CreateResourceCfg => t!("Create the standard Resource.cfg in the Mods folder."),
            Fix::InstallMod => t!("Install the Sims4Friends mod into Mods\\Sims4Friends."),
            Fix::QuarantineConflicts { entries } => t!(
                "Move the entries of the other multiplayer mod ({count}) to {folder} (nothing is deleted; it can be undone).",
                count = entries.len(),
                folder = QUARANTINE_DIR
            ),
            Fix::UpdateGame => t!("Start the game update through Steam or the EA App."),
            Fix::DeleteCache { file } => t!("Delete the cache file {file} (the game makes it anew).", file = file_name_of(file)),
            Fix::AddFirewallRule { program, replace: true } => t!(
                "Replace the inbound firewall rule “{rule}” for {program} (needs administrator rights).",
                rule = FIREWALL_RULE_NAME,
                program = program.display()
            ),
            Fix::AddFirewallRule { program, replace: false } => t!(
                "Add the inbound firewall rule “{rule}” for {program} (needs administrator rights).",
                rule = FIREWALL_RULE_NAME,
                program = program.display()
            ),
            Fix::RemoveLeftovers { files } => t!("Remove the leftovers of earlier launcher updates ({count}).", count = files.len()),
        }
    }
}

/// What the caller knows; everything machine-related goes through `system`.
#[derive(Clone)]
pub struct Ctx {
    /// Role this launcher is about to play (affects severities only).
    pub role: Role,
    /// The host's game version, once known (client side).
    pub host_game_version: Option<String>,
    /// The `.ts4script` embedded in the launcher. `None` skips the mod checks.
    pub embedded_mod: Option<Vec<u8>>,
    /// Config to write next to the mod when installing. `None` keeps an existing
    /// config or writes the default port with an empty token.
    pub mod_config: Option<ModConfig>,
    /// The launcher executable (firewall rule, leftovers). `None` = the running executable.
    pub launcher_exe: Option<PathBuf>,
    /// Names of tunnel interfaces (WireGuard, Tailscale, ...) found by the caller.
    pub tunnel_interfaces: Vec<String>,
    /// Only if `true` may a fix start an elevated process (UAC prompt).
    pub allow_elevation: bool,
    /// Probes and side effects; replaced by a fake in tests.
    pub system: Arc<dyn System>,
}

impl Default for Ctx {
    fn default() -> Self {
        Ctx {
            role: Role::Idle,
            host_game_version: None,
            embedded_mod: None,
            mod_config: None,
            launcher_exe: None,
            tunnel_interfaces: Vec::new(),
            allow_elevation: false,
            system: Arc::new(RealSystem),
        }
    }
}

impl std::fmt::Debug for Ctx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctx")
            .field("role", &self.role)
            .field("host_game_version", &self.host_game_version)
            .field("embedded_mod_len", &self.embedded_mod.as_ref().map(|m| m.len()))
            .field("launcher_exe", &self.launcher_exe)
            .field("tunnel_interfaces", &self.tunnel_interfaces)
            .field("allow_elevation", &self.allow_elevation)
            .finish()
    }
}

impl Ctx {
    fn launcher(&self) -> Option<PathBuf> {
        self.launcher_exe.clone().or_else(|| std::env::current_exe().ok())
    }
}

fn file_name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

// ------------------------------------------------------------ conflicting mod

/// `true` if a file or folder name belongs to the conflicting third-party
/// multiplayer mod. Decided by the NAME only; such entries are never opened.
pub fn is_conflict_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n == "s4mp_native" || (n.starts_with("s4mp_release") && n.ends_with(".ts4script")) || n.starts_with("s4mpconfig")
}

fn scan_conflicts(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_conflict_name(&name) {
            out.push(entry.path());
            continue; // never look inside
        }
        // Anything else of that mod (e.g. its log folder) is left alone and not entered.
        if name.to_lowercase().starts_with("s4mp") {
            continue;
        }
        if depth < CONFLICT_SCAN_DEPTH && entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            scan_conflicts(&entry.path(), depth + 1, out);
        }
    }
}

/// Entries of the conflicting multiplayer mod below `mods_dir`, found by name only.
pub fn conflict_entries(mods_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    scan_conflicts(mods_dir, 0, &mut out);
    out.sort();
    out
}

#[derive(Serialize, Deserialize, Default)]
struct QuarantineManifest {
    /// Paths relative to the Mods folder, `/`-separated.
    entries: Vec<String>,
    /// Set when the entries could not be moved into this folder because the
    /// Mods folder lives on another drive: the folder (on that drive) that
    /// holds them instead. Entries are looked for here first, then there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    moved_to: Option<String>,
}

fn rel_to_string(rel: &Path) -> String {
    rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")
}

fn safe_rel(rel: &str) -> Option<PathBuf> {
    let mut p = PathBuf::new();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') || part.contains('\\') {
            return None;
        }
        p.push(part);
    }
    if p.as_os_str().is_empty() {
        None
    } else {
        Some(p)
    }
}

/// Moves one entry as a whole. Always a rename: the entries of the other mod
/// are never opened, so there is no copy fallback.
/// Renames the folders and files that versions up to 0.4 (called S4Together)
/// and up to 0.3 (German names) kept in the user folder, and takes their mod
/// out of the Mods folder.
pub fn take_over_old_names(i: &Install) {
    use crate::saves::{BACKUP_DIR, IMPORT_MANIFEST, MOD_BACKUP_DIR};
    for (old, new) in [
        (OLD_QUARANTINE_DIRS[0], QUARANTINE_DIR),
        (OLD_QUARANTINE_DIRS[1], QUARANTINE_DIR),
        ("S4Together_Backups", BACKUP_DIR),
        ("S4Together_Sicherungen", BACKUP_DIR),
        ("S4Together_Mod-Backups", MOD_BACKUP_DIR),
        ("S4Together_Mod-Sicherung", MOD_BACKUP_DIR),
        ("S4Together_imports.json", IMPORT_MANIFEST),
        ("S4Together_importe.json", IMPORT_MANIFEST),
    ] {
        crate::util::take_over(&i.user_dir.join(old), &i.user_dir.join(new));
    }
    modinstall::remove_old_mod(i);
}

type Mover<'a> = &'a dyn Fn(&Path, &Path) -> std::io::Result<()>;

fn move_into(mover: Mover, src: &Path, dest: &Path) -> std::io::Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    mover(src, dest)
}

/// Where quarantined entries go when the Mods folder is a link (junction) to
/// another drive, so that a rename into the user folder is impossible: a
/// `Sims4Friends_disabled` folder next to the real Mods folder - same drive, and
/// outside everything the game scans. `None` if Mods is not such a link or is
/// the root of its drive.
fn quarantine_root_near_mods(i: &Install) -> Option<PathBuf> {
    let real_mods = i.mods_dir.canonicalize().ok()?;
    let beside = real_mods.parent()?.to_path_buf();
    let user = i.user_dir.canonicalize().ok()?;
    if beside == user {
        return None;
    }
    Some(plain_path(&beside).join(QUARANTINE_DIR))
}

fn quarantine(i: &Install, entries: &[PathBuf], ctx: &Ctx) -> Result<String> {
    quarantine_with(i, entries, ctx, &|from, to| std::fs::rename(from, to))
}

fn quarantine_with(i: &Install, entries: &[PathBuf], ctx: &Ctx, mover: Mover) -> Result<String> {
    if ctx.system.game_running() {
        bail!("{}", t!("The Sims 4 is still running. Please quit the game, then the other multiplayer mod can be switched off."));
    }
    let mut todo = Vec::new();
    for entry in entries {
        let rel = entry
            .strip_prefix(&i.mods_dir)
            .map_err(|_| anyhow!("{}", t!("{path} is not in the Mods folder and is left alone.", path = entry.display())))?;
        if !is_conflict_name(&file_name_of(entry)) || safe_rel(&rel_to_string(rel)).is_none() {
            bail!("{}", t!("{path} does not belong to the other multiplayer mod and is left alone.", path = entry.display()));
        }
        if std::fs::symlink_metadata(entry).is_ok() {
            todo.push((entry.clone(), rel.to_path_buf()));
        }
    }
    if todo.is_empty() {
        return Ok(t!("There was nothing to move: the other multiplayer mod is already switched off."));
    }
    let stamp = timestamp(ctx.system.now());
    let stamp_dir = unique_path(&i.user_dir.join(QUARANTINE_DIR).join(&stamp));
    std::fs::create_dir_all(&stamp_dir)
        .with_context(|| t!("Could not create the folder {path}", path = stamp_dir.display()))?;

    let mut manifest = QuarantineManifest::default();
    // Created on first need: the folder on the drive of the Mods folder.
    let mut near_mods: Option<PathBuf> = None;
    let mut failure = None;
    for (src, rel) in &todo {
        let mut moved = match &near_mods {
            // Once the user folder turned out to be unreachable, do not try it again.
            Some(dir) => move_into(mover, src, &dir.join(rel)),
            None => move_into(mover, src, &stamp_dir.join(rel)),
        };
        if moved.is_err() && near_mods.is_none() {
            if let Some(root) = quarantine_root_near_mods(i) {
                let dir = unique_path(&root.join(&stamp));
                if move_into(mover, src, &dir.join(rel)).is_ok() {
                    manifest.moved_to = Some(dir.to_string_lossy().into_owned());
                    near_mods = Some(dir);
                    moved = Ok(());
                } else {
                    // Only empty folders we just created.
                    let _ = std::fs::remove_dir_all(&dir);
                    let _ = std::fs::remove_dir(&root);
                }
            }
        }
        match moved {
            Ok(()) => manifest.entries.push(rel_to_string(rel)),
            Err(e) => {
                failure = Some(anyhow!(
                    "{}",
                    t!(
                        "Could not move {path} ({error}). If the Mods folder is on another drive or the file is locked, \
                         please move the entries of the other multiplayer mod out of the Mods folder by hand (do not \
                         delete them).",
                        path = src.display(),
                        error = e
                    )
                ));
                break;
            }
        }
    }
    if manifest.entries.is_empty() {
        let _ = std::fs::remove_dir_all(&stamp_dir); // only empty folders we just created
        let _ = std::fs::remove_dir(i.user_dir.join(QUARANTINE_DIR)); // only succeeds when empty
    } else {
        write_atomic(&stamp_dir.join(QUARANTINE_MANIFEST), &serde_json::to_vec_pretty(&manifest)?)?;
    }
    if let Some(e) = failure {
        return Err(e.context(t!(
            "Could not switch the other multiplayer mod off completely ({moved} of {total} moved)",
            moved = manifest.entries.len(),
            total = todo.len()
        )));
    }
    let place = match &near_mods {
        Some(dir) => t!(
            "{path} (on the drive of the Mods folder, because that is not in the user folder; outside Mods)",
            path = dir.display()
        ),
        None => stamp_dir.display().to_string(),
    };
    Ok(t!(
        "Entries of the other multiplayer mod moved to {place}: {count}. Nothing was deleted; \
         this can be undone at any time.",
        place,
        count = manifest.entries.len()
    ))
}

/// Moves quarantined entries back into the Mods folder. `stamp` selects one
/// quarantine folder (its timestamp name); `None` restores all of them.
/// Existing files in Mods are never overwritten.
pub fn restore_conflicts(i: &Install, stamp: Option<&str>) -> Result<String> {
    let root = i.user_dir.join(QUARANTINE_DIR);
    let mut stamps: Vec<PathBuf> = match stamp {
        Some(s) => {
            let dir = safe_rel(s).map(|p| root.join(p)).filter(|p| p.is_dir());
            vec![dir.ok_or_else(|| anyhow!("{}", t!("There is no folder “{name}” in {path}.", name = s, path = root.display())))?]
        }
        None => std::fs::read_dir(&root)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
            .unwrap_or_default(),
    };
    stamps.sort();
    stamps.reverse();

    let (mut restored, mut skipped) = (0usize, 0usize);
    for dir in &stamps {
        let manifest_path = [QUARANTINE_MANIFEST, OLD_QUARANTINE_MANIFEST]
            .map(|name| dir.join(name))
            .into_iter()
            .find(|p| p.is_file())
            .unwrap_or_else(|| dir.join(QUARANTINE_MANIFEST));
        let manifest: QuarantineManifest = match std::fs::read(&manifest_path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).with_context(|| t!("{path} is damaged", path = manifest_path.display()))?
            }
            // No manifest: treat the top-level entries as the original names.
            Err(_) => QuarantineManifest {
                entries: std::fs::read_dir(dir)
                    .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                    .unwrap_or_default(),
                moved_to: None,
            },
        };
        // The folder on the Mods drive, if the entries had to go there. It is
        // only accepted if it is one Sims4Friends would have created.
        let elsewhere = manifest.moved_to.as_ref().map(PathBuf::from).filter(|p| {
            p.is_absolute()
                && p.parent().and_then(|q| q.file_name()).map(|n| n == QUARANTINE_DIR || OLD_QUARANTINE_DIRS.iter().any(|old| n == *old)).unwrap_or(false)
        });
        let mut left_behind = false;
        for rel in &manifest.entries {
            let Some(rel_path) = safe_rel(rel) else {
                skipped += 1;
                left_behind = true;
                continue;
            };
            let here = dir.join(&rel_path);
            let (holder, src) = match &elsewhere {
                Some(other) if std::fs::symlink_metadata(&here).is_err() => (other.as_path(), other.join(&rel_path)),
                _ => (dir.as_path(), here),
            };
            if std::fs::symlink_metadata(&src).is_err() {
                continue; // already restored earlier
            }
            let dest = i.mods_dir.join(&rel_path);
            if std::fs::symlink_metadata(&dest).is_ok() {
                skipped += 1;
                left_behind = true;
                continue;
            }
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| t!("Could not create the folder {path}", path = parent.display()))?;
            }
            std::fs::rename(&src, &dest).with_context(|| {
                t!(
                    "Could not move {from} back to {to} (another drive? Then please move it by hand)",
                    from = src.display(),
                    to = dest.display()
                )
            })?;
            restored += 1;
            // Remove now-empty helper folders we created inside the quarantine.
            let mut up = src.parent();
            while let Some(p) = up {
                if p == holder || std::fs::remove_dir(p).is_err() {
                    break;
                }
                up = p.parent();
            }
        }
        if !left_behind {
            let _ = std::fs::remove_file(&manifest_path);
            let _ = std::fs::remove_dir(dir); // only succeeds when empty
            if let Some(other) = &elsewhere {
                let _ = std::fs::remove_dir(other); // only succeeds when empty
                if let Some(other_root) = other.parent() {
                    let _ = std::fs::remove_dir(other_root);
                }
            }
        }
    }
    let _ = std::fs::remove_dir(&root); // only succeeds when empty
    if restored == 0 && skipped == 0 {
        return Ok(t!("There is nothing to restore."));
    }
    let mut msg = t!("Entries moved back into the Mods folder: {count}.", count = restored);
    if skipped > 0 {
        msg.push_str(&t!(
            " Skipped because something with the same name is already in the Mods folder: {count}; they stay in {path}.",
            count = skipped,
            path = root.display()
        ));
    }
    Ok(msg)
}

// ------------------------------------------------------------------ firewall

/// Address ranges the rule admits: only private / tunnel peers.
const FIREWALL_REMOTE: &str =
    "LocalSubnet,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,100.64.0.0/10,169.254.0.0/16,fe80::/10,fc00::/7";

fn firewall_add_args(program: &Path) -> String {
    format!(
        "advfirewall firewall add rule name=\"{FIREWALL_RULE_NAME}\" dir=in action=allow program=\"{}\" enable=yes profile=any remoteip={FIREWALL_REMOTE}",
        program.display()
    )
}

fn firewall_remove_args() -> String {
    format!("advfirewall firewall delete rule name=\"{FIREWALL_RULE_NAME}\"")
}

/// The exact command (to be run in an administrator console) that adds the
/// inbound rule for `program`, limited to private and tunnel address ranges.
pub fn firewall_add_command(program: &Path) -> String {
    format!("netsh {}", firewall_add_args(program))
}

/// The exact command that removes the rule again.
pub fn firewall_remove_command() -> String {
    format!("netsh {}", firewall_remove_args())
}

// ------------------------------------------------------------------ diagnose

/// Checks the installation and returns everything noteworthy, most fundamental first.
/// Read-only: nothing is changed.
pub fn diagnose(i: &Install, ctx: &Ctx) -> Vec<Finding> {
    let mut out = Vec::new();
    let running = ctx.system.game_running();

    // --- user folder ambiguity
    if let Some(parent) = i.user_dir.parent() {
        let others: Vec<String> = user_dir_candidates(parent)
            .into_iter()
            .filter(|c| !same_path(&c.path, &i.user_dir))
            .map(|c| t!("“{name}”", name = file_name_of(&c.path)))
            .collect();
        if !others.is_empty() {
            out.push(Finding {
                id: "user_dir.ambiguous",
                severity: Severity::Info,
                text: t!(
                    "There are several user folders of The Sims 4. Using “{used}” (the one the game used last); ignored: {others}.",
                    used = file_name_of(&i.user_dir),
                    others = others.join(", ")
                ),
                fix: None,
            });
        }
    }

    // --- Options.ini
    match std::fs::read(i.options_ini()) {
        Err(_) => out.push(Finding {
            id: "options.missing",
            severity: Severity::Warn,
            text: t!(
                "The Options.ini is missing in {path}. Please start the game once and quit it again so that it gets made.",
                path = i.user_dir.display()
            ),
            fix: None,
        }),
        Ok(data) => {
            let hint = if running {
                t!(" Note: the game is running right now and overwrites the file when it quits, so close the game first.")
            } else {
                String::new()
            };
            if options::get(&data, options::KEY_SCRIPT_MODS).as_deref() != Some("1") {
                out.push(Finding {
                    id: "options.script_mods_disabled",
                    severity: Severity::Blocker,
                    text: t!("Script mods are switched off in the game options; Sims4Friends does not load without them.{hint}", hint),
                    fix: Some(Fix::SetOption { key: options::KEY_SCRIPT_MODS.into(), value: "1".into() }),
                });
            }
            if options::get(&data, options::KEY_MODS_DISABLED).map(|v| v != "0").unwrap_or(false) {
                out.push(Finding {
                    id: "options.mods_disabled",
                    severity: Severity::Blocker,
                    text: t!(
                        "Mods are switched off completely in the game options (the game does this by itself after updates).{hint}",
                        hint
                    ),
                    fix: Some(Fix::SetOption { key: options::KEY_MODS_DISABLED.into(), value: "0".into() }),
                });
            }
        }
    }

    // --- Mods folder
    if !i.mods_dir.is_dir() {
        out.push(Finding {
            id: "mods.folder_missing",
            severity: Severity::Blocker,
            text: t!("The Mods folder {path} is missing.", path = i.mods_dir.display()),
            fix: Some(Fix::CreateModsFolder),
        });
    } else if !i.mods_dir.join("Resource.cfg").is_file() {
        out.push(Finding {
            id: "mods.resource_cfg_missing",
            severity: Severity::Warn,
            text: t!("The Resource.cfg is missing in the Mods folder; without it the game loads no mods from subfolders."),
            fix: Some(Fix::CreateResourceCfg),
        });
    }

    // --- Sims4Friends mod
    if let Some(embedded) = &ctx.embedded_mod {
        let want = sims4friends_proto::auth::sha256_hex(embedded);
        match modinstall::installed_sha256(i) {
            None => out.push(Finding {
                id: "sims4friends_mod.missing",
                severity: Severity::Blocker,
                text: t!("The Sims4Friends mod is not installed in the Mods folder."),
                fix: Some(Fix::InstallMod),
            }),
            Some(have) if have != want => out.push(Finding {
                id: "sims4friends_mod.outdated",
                severity: Severity::Blocker,
                text: t!("The installed Sims4Friends mod does not match this launcher (different version)."),
                fix: Some(Fix::InstallMod),
            }),
            Some(_) => {}
        }
    }

    // --- conflicting multiplayer mod (by file name only)
    let conflicts = conflict_entries(&i.mods_dir);
    if !conflicts.is_empty() {
        let names: Vec<String> = conflicts.iter().map(|p| file_name_of(p)).collect();
        out.push(Finding {
            id: "conflict.multiplayer_mod",
            severity: Severity::Blocker,
            text: t!(
                "Another multiplayer mod is installed ({names}). Two multiplayer mods at the same time get in each other's way.",
                names = names.join(", ")
            ),
            fix: Some(Fix::QuarantineConflicts { entries: conflicts }),
        });
    }

    // --- game version
    let local_version = game_version(i);
    match (&local_version, &ctx.host_game_version) {
        (None, _) => out.push(Finding {
            id: "game.version_unknown",
            severity: Severity::Warn,
            text: t!(
                "Could not read the game version ({path}). Is the game folder right?",
                path = i.game_dir.join("Game").join("Bin").join("Default.ini").display()
            ),
            fix: None,
        }),
        (Some(local), Some(host)) if !host.trim().is_empty() => match cmp_versions(local, host) {
            Ordering::Less => out.push(Finding {
                id: "game.version_mismatch",
                severity: Severity::Blocker,
                text: t!("Your game has version {local}, the host has {host}. Your game needs to be updated.", local, host),
                fix: if i.platform == Platform::Unknown { None } else { Some(Fix::UpdateGame) },
            }),
            Ordering::Greater => out.push(Finding {
                id: "game.newer_than_host",
                severity: Severity::Blocker,
                text: t!(
                    "Your game has version {local}, the host has the older version {host}. The host needs to update their game.",
                    local,
                    host
                ),
                fix: None,
            }),
            Ordering::Equal => {}
        },
        _ => {}
    }

    // --- Steam: pending / incomplete update
    if let Platform::Steam { library, appid } = &i.platform {
        if let Some(m) = steam::read_manifest(library, *appid) {
            if m.update_pending() {
                let detail = if m.state_flags != Some(4) {
                    match m.download_percent() {
                        Some(percent) => t!("Steam is in the middle of an update (download {percent} %).", percent),
                        None => t!("Steam is in the middle of an update, or the game is not completely installed."),
                    }
                } else {
                    t!("Steam knows a newer update (build {from} → {to}).", from = m.buildid, to = m.target_buildid)
                };
                out.push(Finding {
                    id: "steam.update_pending",
                    severity: Severity::Warn,
                    text: t!("{detail} The game can only start once Steam has finished.", detail),
                    // Offer the store update only once per diagnosis.
                    fix: if out.iter().any(|f| f.fix == Some(Fix::UpdateGame)) { None } else { Some(Fix::UpdateGame) },
                });
            }
        }
    }

    // --- stale cache after a version change
    let thumb = i.user_dir.join(THUMB_CACHE);
    if let (Some(installed), Some(last_run)) = (&local_version, last_run_game_version(i)) {
        if cmp_versions(installed, &last_run) != Ordering::Equal && thumb.is_file() {
            out.push(Finding {
                id: "cache.stale",
                severity: Severity::Info,
                text: t!(
                    "The game has not been started since the change from version {old} to {new}; \
                     the thumbnail cache ({file}) is from the old version and can cause display errors.",
                    old = last_run,
                    new = installed,
                    file = THUMB_CACHE
                ),
                fix: Some(Fix::DeleteCache { file: thumb }),
            });
        }
    }

    // --- running game
    if running {
        let hindered = out.iter().any(|f| {
            f.fix.is_some()
                && (f.id.starts_with("options.")
                    || f.id.starts_with("sims4friends_mod.")
                    || f.id.starts_with("conflict.")
                    || f.id.starts_with("mods.")
                    || f.id == "game.version_mismatch"
                    || f.id == "steam.update_pending")
        });
        if hindered {
            out.push(Finding {
                id: "game.running",
                severity: Severity::Blocker,
                text: t!(
                    "The Sims 4 is running right now. Please quit the game: the fixes only work after the game starts again, \
                     and updates are not possible while it runs. Sims4Friends does not quit the game itself."
                ),
                fix: None,
            });
        } else {
            out.push(Finding {
                id: "game.running",
                severity: Severity::Info,
                text: t!("The Sims 4 is running right now."),
                fix: None,
            });
        }
    }

    // --- firewall + leftovers (need the launcher path)
    if let Some(exe) = ctx.launcher() {
        let state = ctx.system.firewall_rule(FIREWALL_RULE_NAME, &exe);
        if matches!(state, FirewallRule::Absent | FirewallRule::OtherProgram) {
            let replace = state == FirewallRule::OtherProgram;
            let why = if replace {
                t!("The firewall rule “{rule}” belongs to another program file (the launcher was moved).", rule = FIREWALL_RULE_NAME)
            } else {
                t!("There is no inbound firewall rule “{rule}” for the launcher.", rule = FIREWALL_RULE_NAME)
            };
            let effect = match ctx.role {
                Role::Host => t!("Players may not be able to connect then."),
                _ => t!("As a player this is usually not a problem; only hosting and the automatic search in the LAN need it."),
            };
            out.push(Finding {
                id: if replace { "firewall.rule_other_program" } else { "firewall.rule_missing" },
                severity: if ctx.role == Role::Host { Severity::Warn } else { Severity::Info },
                text: format!("{why} {effect}"),
                fix: Some(Fix::AddFirewallRule { program: exe.clone(), replace }),
            });
        }

        let leftovers = selfupdate::leftovers(&exe);
        if !leftovers.is_empty() {
            out.push(Finding {
                id: "launcher.leftovers",
                severity: Severity::Info,
                text: t!(
                    "There are leftovers of an earlier self-update next to the launcher ({files}).",
                    files = leftovers.iter().map(|p| file_name_of(p)).collect::<Vec<_>>().join(", ")
                ),
                fix: Some(Fix::RemoveLeftovers { files: leftovers }),
            });
        }
    }

    // --- tunnel
    if !ctx.tunnel_interfaces.is_empty() {
        out.push(Finding {
            id: "net.tunnel",
            severity: Severity::Info,
            text: t!(
                "Tunnel interface found ({names}). If the search does not find the host, \
                 enter its tunnel IP. If connections hang or drop: \
                 set the MTU of the tunnel to 1280 for all players.",
                names = ctx.tunnel_interfaces.join(", ")
            ),
            fix: None,
        });
    }

    out
}

// --------------------------------------------------------------------- apply

/// Applies one fix and returns a sentence in the player's language saying what was done.
pub fn apply(i: &Install, fix: &Fix, ctx: &Ctx) -> Result<String> {
    match fix {
        Fix::SetOption { key, value } => {
            if key != options::KEY_SCRIPT_MODS && key != options::KEY_MODS_DISABLED {
                bail!("{}", t!("Sims4Friends does not change the option “{key}”.", key));
            }
            let path = i.options_ini();
            let data = std::fs::read(&path).with_context(|| t!("Could not read {path}", path = path.display()))?;
            let note = if ctx.system.game_running() {
                t!(" Note: the game is running and overwrites the file when it quits; please check again afterwards.")
            } else {
                String::new()
            };
            if options::get(&data, key).as_deref() == Some(value.as_str()) {
                return Ok(t!("The Options.ini already has “{key} = {value}”; nothing changed.{note}", key, value, note));
            }
            let backup = backup_file(&path, &timestamp(ctx.system.now()))?;
            write_atomic(&path, &options::set(&data, key, value))?;
            Ok(t!("Set “{key} = {value}” in the Options.ini (backup: {backup}).{note}", key, value, backup = file_name_of(&backup), note))
        }
        Fix::CreateModsFolder => {
            std::fs::create_dir_all(&i.mods_dir)
                .with_context(|| t!("Could not create the Mods folder {path}", path = i.mods_dir.display()))?;
            let cfg = i.mods_dir.join("Resource.cfg");
            if !cfg.exists() {
                write_atomic(&cfg, RESOURCE_CFG.as_bytes())?;
            }
            Ok(t!("Created the Mods folder {path} with a standard Resource.cfg.", path = i.mods_dir.display()))
        }
        Fix::CreateResourceCfg => {
            let cfg = i.mods_dir.join("Resource.cfg");
            if cfg.exists() {
                return Ok(t!("The Resource.cfg is already there; nothing changed."));
            }
            write_atomic(&cfg, RESOURCE_CFG.as_bytes())?;
            Ok(t!("Created the standard Resource.cfg in the Mods folder."))
        }
        Fix::InstallMod => {
            let script = ctx.embedded_mod.as_ref().ok_or_else(|| {
                anyhow!("{}", t!("Cannot install the Sims4Friends mod: the launcher did not pass an embedded mod."))
            })?;
            let cfg = ctx
                .mod_config
                .clone()
                .or_else(|| modinstall::installed_config(i))
                .unwrap_or(ModConfig { ipc_port: sims4friends_proto::DEFAULT_IPC_PORT, token: String::new(), language: sims4friends_lang::current().code().into() });
            let dir = modinstall::install(i, script, &cfg)?;
            let note = if ctx.system.game_running() { t!(" It is only loaded after the game starts again.") } else { String::new() };
            Ok(t!("Installed the Sims4Friends mod into {path}.{note}", path = dir.display(), note))
        }
        Fix::QuarantineConflicts { entries } => quarantine(i, entries, ctx),
        Fix::UpdateGame => {
            if ctx.system.game_running() {
                bail!("{}", t!("The Sims 4 is still running. Please quit the game, then the update can start."));
            }
            gameupdate::trigger_with(i, ctx.system.as_ref())
        }
        Fix::DeleteCache { file } => {
            if !same_path(file, &i.user_dir.join(THUMB_CACHE)) {
                bail!("{}", t!("{path} is not a cache file that Sims4Friends may delete.", path = file.display()));
            }
            if ctx.system.game_running() {
                bail!("{}", t!("The Sims 4 is still running. The cache can only be deleted once the game has quit."));
            }
            match std::fs::remove_file(file) {
                Ok(()) => Ok(t!("Deleted the cache file {file}; the game makes it anew at the next start.", file = THUMB_CACHE)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    Ok(t!("The cache file {file} was already deleted.", file = THUMB_CACHE))
                }
                Err(e) => Err(e).with_context(|| t!("Could not delete {path}", path = file.display())),
            }
        }
        Fix::AddFirewallRule { program, replace } => {
            let add = firewall_add_command(program);
            let command = if *replace { format!("{} & {add}", firewall_remove_command()) } else { add };
            if !ctx.allow_elevation {
                return Ok(t!(
                    "The firewall was not changed. Please run this command in a command prompt opened “as administrator”: \
                     {command}",
                    command
                ));
            }
            let started = if *replace {
                ctx.system.spawn_elevated("cmd.exe", &format!("/C \"{command}\""))
            } else {
                ctx.system.spawn_elevated("netsh", &firewall_add_args(program))
            };
            started.map_err(|e| {
                anyhow!(
                    "{}",
                    t!("Could not add the firewall rule with administrator rights ({error}). Run it by hand: {command}", error = e, command)
                )
            })?;
            Ok(t!(
                "The firewall rule “{rule}” is being added with administrator rights; please confirm the Windows prompt. \
                 To remove it again: {command}",
                rule = FIREWALL_RULE_NAME,
                command = firewall_remove_command()
            ))
        }
        Fix::RemoveLeftovers { files } => {
            let exe = ctx.launcher().ok_or_else(|| anyhow!("{}", t!("The path of the launcher is unknown.")))?;
            let (mut removed, mut locked) = (0usize, 0usize);
            for f in files {
                if !selfupdate::is_leftover_of(&exe, f) {
                    bail!("{}", t!("{path} is not a leftover of the launcher and is not deleted.", path = f.display()));
                }
                match std::fs::remove_file(f) {
                    Ok(()) => removed += 1,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => locked += 1,
                }
            }
            let mut msg = t!("Leftovers of earlier launcher updates removed: {count}.", count = removed);
            if locked > 0 {
                msg.push_str(&t!(" Still locked, removed at the next start: {count}.", count = locked));
            }
            Ok(msg)
        }
    }
}

#[cfg(test)]
#[path = "diagnose_tests.rs"]
mod tests;
