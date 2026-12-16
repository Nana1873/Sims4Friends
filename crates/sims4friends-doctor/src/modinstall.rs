//! Installing the Sims4Friends script mod into `<mods_dir>/Sims4Friends/`.
//!
//! The game loads `.ts4script` files at most one folder below `Mods`, so the
//! files live exactly in `Mods/Sims4Friends/` and nowhere deeper.

use crate::util::{take_over, write_atomic};
use crate::Install;
use anyhow::{Context, Result};
use sims4friends_lang::t;
use sims4friends_proto::ModConfig;
use std::path::PathBuf;

/// Folder name below `Mods`.
pub const MOD_DIR_NAME: &str = "Sims4Friends";
/// Its name up to version 0.4.
pub const OLD_MOD_DIR_NAME: &str = "S4Together";
/// File name of the script archive.
pub const SCRIPT_NAME: &str = "sims4friends.ts4script";
/// File name of the config the mod reads (`ModConfig` as JSON).
pub const CONFIG_NAME: &str = "sims4friends.json";

/// `<mods_dir>/Sims4Friends`.
pub fn mod_dir(i: &Install) -> PathBuf {
    i.mods_dir.join(MOD_DIR_NAME)
}

/// `<mods_dir>/Sims4Friends/sims4friends.ts4script`.
pub fn script_path(i: &Install) -> PathBuf {
    mod_dir(i).join(SCRIPT_NAME)
}

/// `<mods_dir>/Sims4Friends/sims4friends.json`.
pub fn config_path(i: &Install) -> PathBuf {
    mod_dir(i).join(CONFIG_NAME)
}

/// `true` for the name of our own folder below `Mods`, also of versions up to 0.4.
pub fn is_own_dir(name: &str) -> bool {
    [MOD_DIR_NAME, OLD_MOD_DIR_NAME].iter().any(|own| name.eq_ignore_ascii_case(own))
}

/// Takes the mod of versions up to 0.4 out of the Mods folder: the game would
/// load it next to ours. Its logs and recordings move over, files of the user stay.
pub fn remove_old_mod(i: &Install) {
    let old = i.mods_dir.join(OLD_MOD_DIR_NAME);
    if !old.is_dir() {
        return;
    }
    for name in ["s4together.ts4script", "s4together.json"] {
        match std::fs::remove_file(old.join(name)) {
            Ok(()) => log::info!("removed {name} of an earlier version"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("{name} of an earlier version could not be removed: {e}"),
        }
    }
    for entry in std::fs::read_dir(&old).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(rest) = name.to_str().and_then(|n| n.strip_prefix("s4together")) else { continue };
        // Still there if the running game holds it; never into our folder.
        if !rest.starts_with(".ts4script") && std::fs::create_dir_all(mod_dir(i)).is_ok() {
            take_over(&entry.path(), &mod_dir(i).join(format!("sims4friends{rest}")));
        }
    }
    // Fails harmlessly if the folder is not empty.
    let _ = std::fs::remove_dir(&old);
}

/// Writes the script archive and the config (both atomically) and returns the mod folder.
pub fn install(i: &Install, ts4script: &[u8], cfg: &ModConfig) -> Result<PathBuf> {
    let dir = mod_dir(i);
    std::fs::create_dir_all(&dir).with_context(|| t!("Could not create the mod folder {path}", path = dir.display()))?;
    write_atomic(&script_path(i), ts4script)?;
    write_config(i, cfg)?;
    Ok(dir)
}

/// Rewrites only `sims4friends.json` (e.g. new IPC port / token for this launcher run).
pub fn write_config(i: &Install, cfg: &ModConfig) -> Result<()> {
    let json = serde_json::to_vec_pretty(cfg).context(t!("Could not make the mod configuration"))?;
    write_atomic(&config_path(i), &json)
}

/// The config currently installed, if present and valid.
pub fn installed_config(i: &Install) -> Option<ModConfig> {
    serde_json::from_slice(&std::fs::read(config_path(i)).ok()?).ok()
}

/// Lowercase hex SHA-256 of the installed `sims4friends.ts4script`; `None` if not installed.
pub fn installed_sha256(i: &Install) -> Option<String> {
    let f = std::fs::File::open(script_path(i)).ok()?;
    sims4friends_proto::auth::sha256_reader(f).ok()
}

/// Removes Sims4Friends's own two files and the folder if it is empty afterwards.
/// Anything else a user put into the folder is left alone.
pub fn uninstall(i: &Install) -> Result<()> {
    remove_old_mod(i);
    for path in [script_path(i), config_path(i)] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| t!("Could not remove {path}", path = path.display())),
        }
    }
    // Fails harmlessly if the folder is missing or not empty.
    let _ = std::fs::remove_dir(mod_dir(i));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Fixture;

    #[test]
    fn install_hash_reinstall_uninstall() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        assert_eq!(installed_sha256(&i), None);
        let cfg = ModConfig { ipc_port: 27462, token: "abc".into(), language: String::new() };
        let dir = install(&i, b"PK-script-v1", &cfg).unwrap();
        assert_eq!(dir, fx.mods().join("Sims4Friends"));
        // exactly one folder deep
        assert_eq!(script_path(&i), fx.mods().join("Sims4Friends").join("sims4friends.ts4script"));
        assert_eq!(std::fs::read(script_path(&i)).unwrap(), b"PK-script-v1");
        assert_eq!(installed_sha256(&i).unwrap(), sims4friends_proto::auth::sha256_hex(b"PK-script-v1"));
        assert_eq!(installed_config(&i), Some(cfg.clone()));

        // overwrite with a new version, no temp files left behind
        let cfg2 = ModConfig { ipc_port: 40000, token: "xyz".into(), language: String::new() };
        install(&i, b"PK-script-v2", &cfg2).unwrap();
        assert_eq!(installed_sha256(&i).unwrap(), sims4friends_proto::auth::sha256_hex(b"PK-script-v2"));
        assert_eq!(installed_config(&i), Some(cfg2));
        let names: Vec<String> =
            std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 2, "{names:?}");

        uninstall(&i).unwrap();
        assert!(!dir.exists());
        assert_eq!(installed_sha256(&i), None);
        uninstall(&i).unwrap(); // idempotent
    }

    /// Otherwise the game would load both mods.
    #[test]
    fn the_mod_of_an_earlier_version_is_removed() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        let old = fx.mods().join("S4Together");
        std::fs::create_dir_all(&old).unwrap();
        for name in ["s4together.ts4script", "s4together.json", "s4together_mod.log", "s4together_mod.log.1"] {
            std::fs::write(old.join(name), b"old").unwrap();
        }
        assert!(crate::modlist::scan(&fx.mods()).is_empty(), "not offered to others");
        remove_old_mod(&i);
        assert!(!old.exists());
        let mut moved: Vec<_> = std::fs::read_dir(mod_dir(&i)).unwrap().map(|e| e.unwrap().file_name()).collect();
        moved.sort();
        assert_eq!(moved, ["sims4friends_mod.log", "sims4friends_mod.log.1"]);
        // What the user put there stays.
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("s4together.ts4script"), b"old").unwrap();
        std::fs::write(old.join("notes.txt"), b"mine").unwrap();
        remove_old_mod(&i);
        assert!(old.join("notes.txt").is_file() && !old.join("s4together.ts4script").exists());
    }

    #[test]
    fn uninstall_keeps_foreign_files() {
        let fx = Fixture::steam("1.0.0.0");
        let i = fx.install();
        install(&i, b"x", &ModConfig { ipc_port: 1, token: String::new(), language: String::new() }).unwrap();
        std::fs::write(mod_dir(&i).join("notes.txt"), b"mine").unwrap();
        uninstall(&i).unwrap();
        assert!(mod_dir(&i).join("notes.txt").exists());
        assert!(!script_path(&i).exists());
    }

    #[test]
    fn install_creates_missing_mods_folder() {
        let fx = Fixture::steam("1.0.0.0");
        std::fs::remove_dir_all(fx.mods()).unwrap();
        let i = fx.install();
        install(&i, b"x", &ModConfig { ipc_port: 1, token: String::new(), language: String::new() }).unwrap();
        assert!(script_path(&i).is_file());
    }
}
