//! Comparing two peers and deciding what has to be fixed before play.

use crate::Identity;
use std::cmp::Ordering;

/// One difference between the local peer and the host. The host is always
/// authoritative for launcher and mod; for the game, the *newer* side wins
/// (nobody can downgrade through Steam / EA).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    /// Bootstrap differs: no automatic fix possible, the launcher must be replaced by hand.
    Bootstrap { local: u16, host: u16 },
    /// Launcher binary differs (covers protocol and mod differences too,
    /// because the mod is embedded in the launcher). Fix: fetch the host's launcher.
    Launcher { local: String, host: String },
    /// Launcher is the same but the installed mod differs. Fix: reinstall / fetch the mod.
    Mod,
    /// Operating systems differ and the launchers differ, so the launcher cannot be copied.
    LauncherOtherOs { local_os: String, host_os: String },
    /// Game versions differ. `local_older` says who has to update.
    Game { local: String, host: String, local_older: bool },
    /// One side could not determine its game version.
    GameUnknown,
}

/// Compares dotted numeric versions (`1.130.84.1020`). Missing parts count as 0;
/// non-numeric parts compare as 0.
pub fn cmp_versions(a: &str, b: &str) -> Ordering {
    let parse = |s: &str| -> Vec<u64> { s.trim().split('.').map(|p| p.trim().parse().unwrap_or(0)).collect() };
    let (a, b) = (parse(a), parse(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x.cmp(&y);
        }
    }
    Ordering::Equal
}

/// Everything that differs, in the order it should be fixed.
pub fn compare(local: &Identity, host: &Identity) -> Vec<Mismatch> {
    let mut out = Vec::new();
    if local.bootstrap != host.bootstrap {
        out.push(Mismatch::Bootstrap { local: local.bootstrap, host: host.bootstrap });
        return out;
    }
    if local.app_sha256 != host.app_sha256 {
        if local.os == host.os {
            out.push(Mismatch::Launcher { local: local.app_version.clone(), host: host.app_version.clone() });
        } else if local.proto != host.proto || local.app_version != host.app_version {
            out.push(Mismatch::LauncherOtherOs { local_os: local.os.clone(), host_os: host.os.clone() });
        }
    }
    if local.mod_sha256 != host.mod_sha256 && !out.iter().any(|m| matches!(m, Mismatch::Launcher { .. })) {
        out.push(Mismatch::Mod);
    }
    if local.game_version.is_empty() || host.game_version.is_empty() {
        out.push(Mismatch::GameUnknown);
    } else {
        match cmp_versions(&local.game_version, &host.game_version) {
            Ordering::Equal => {}
            o => out.push(Mismatch::Game {
                local: local.game_version.clone(),
                host: host.game_version.clone(),
                local_older: o == Ordering::Less,
            }),
        }
    }
    out
}

/// `true` when the host may admit this client (`Ready` is acceptable).
pub fn compatible(client: &Identity, host: &Identity) -> bool {
    client.bootstrap == host.bootstrap
        && client.proto == host.proto
        && client.mod_sha256 == host.mod_sha256
        && !client.game_version.is_empty()
        && cmp_versions(&client.game_version, &host.game_version) == Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> Identity {
        Identity {
            name: "a".into(),
            bootstrap: 1,
            proto: 1,
            app_version: "0.1.0".into(),
            app_sha256: "aa".into(),
            mod_sha256: "mm".into(),
            game_version: "1.130.84.1020".into(),
            game_build: String::new(),
            platform: "steam".into(),
            os: "windows".into(),
        }
    }

    #[test]
    fn versions() {
        assert_eq!(cmp_versions("1.130.84.1020", "1.130.84.1020"), Ordering::Equal);
        assert_eq!(cmp_versions("1.129.99.1020", "1.130.84.1020"), Ordering::Less);
        assert_eq!(cmp_versions("1.130.84.1030", "1.130.84.1020"), Ordering::Greater);
        assert_eq!(cmp_versions("1.130", "1.130.0.0"), Ordering::Equal);
    }

    #[test]
    fn equal_peers_are_compatible() {
        assert!(compare(&id(), &id()).is_empty());
        assert!(compatible(&id(), &id()));
    }

    #[test]
    fn launcher_mismatch_hides_mod_mismatch() {
        let mut l = id();
        l.app_sha256 = "bb".into();
        l.mod_sha256 = "nn".into();
        l.app_version = "0.0.9".into();
        assert_eq!(compare(&l, &id()), vec![Mismatch::Launcher { local: "0.0.9".into(), host: "0.1.0".into() }]);
        assert!(!compatible(&l, &id()));
    }

    #[test]
    fn game_mismatch_direction() {
        let mut l = id();
        l.game_version = "1.129.0.1020".into();
        assert!(matches!(compare(&l, &id())[0], Mismatch::Game { local_older: true, .. }));
        assert!(matches!(compare(&id(), &l)[0], Mismatch::Game { local_older: false, .. }));
        l.game_version.clear();
        assert_eq!(compare(&l, &id()), vec![Mismatch::GameUnknown]);
    }

    #[test]
    fn other_os_same_version_is_fine() {
        let mut l = id();
        l.os = "macos".into();
        l.app_sha256 = "cc".into();
        assert!(compare(&l, &id()).is_empty());
        l.app_version = "0.0.1".into();
        assert!(matches!(compare(&l, &id())[0], Mismatch::LauncherOtherOs { .. }));
    }
}
