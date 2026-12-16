use super::*;
use crate::testutil::*;
use sims4friends_proto::auth::sha256_hex;
use std::time::{Duration, SystemTime};

fn ids(f: &[Finding]) -> Vec<&'static str> {
    f.iter().map(|x| x.id).collect()
}

fn find<'a>(f: &'a [Finding], id: &str) -> &'a Finding {
    f.iter().find(|x| x.id == id).unwrap_or_else(|| panic!("finding {id} missing in {:?}", ids(f)))
}

/// Applies the fix of finding `id` and returns the message.
fn fix(fx: &Fixture, ctx: &Ctx, id: &str) -> String {
    let i = fx.install();
    let findings = diagnose(&i, ctx);
    let f = find(&findings, id);
    let fix = f.fix.clone().unwrap_or_else(|| panic!("{id} has no fix"));
    assert!(!fix.describe().is_empty());
    apply(&i, &fix, ctx).unwrap()
}

#[test]
fn healthy_install_has_no_findings() {
    let fx = Fixture::steam("1.130.84.1020");
    let mut ctx = fx.ctx();
    ctx.host_game_version = Some("1.130.84.1020".into());
    assert_eq!(ids(&diagnose(&fx.install(), &ctx)), Vec::<&str>::new());
    let fx = Fixture::ea("1.130.84.1020");
    assert_eq!(ids(&diagnose(&fx.install(), &fx.ctx())), Vec::<&str>::new());
}

#[test]
fn ambiguous_user_dir_is_info() {
    let fx = Fixture::steam("1.0.0.0");
    // stale English folder with only saves, like on a real German install
    std::fs::create_dir_all(fx.user_dir.parent().unwrap().join("The Sims 4").join("saves")).unwrap();
    std::fs::create_dir_all(fx.user_dir.parent().unwrap().join("Other Game")).unwrap();
    let findings = diagnose(&fx.install(), &fx.ctx());
    assert_eq!(ids(&findings), vec!["user_dir.ambiguous"]);
    let f = &findings[0];
    assert_eq!(f.severity, Severity::Info);
    assert!(f.fix.is_none());
    assert!(f.text.contains("“Die Sims 4”") && f.text.contains("“The Sims 4”") && !f.text.contains("Other Game"), "{}", f.text);
}

#[test]
fn options_missing_is_reported_without_fix() {
    let fx = Fixture::steam("1.0.0.0");
    std::fs::remove_file(fx.user_dir.join("Options.ini")).unwrap();
    let findings = diagnose(&fx.install(), &fx.ctx());
    assert_eq!(ids(&findings), vec!["options.missing"]);
    assert!(findings[0].fix.is_none());
}

#[test]
fn options_fixes_edit_with_backup_and_preserve_the_rest() {
    let fx = Fixture::steam("1.0.0.0");
    let original: &[u8] =
        b"[options]\r\nedgescrolling = 1\r\n\r\nscriptmodsenabled = 0\r\nmodsdisabled = 1\r\nlanguage = de-DE\r\nname = M\xfcller\r\n";
    write(&fx.user_dir.join("Options.ini"), original);
    let ctx = fx.ctx();
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["options.script_mods_disabled", "options.mods_disabled"]);
    assert!(findings.iter().all(|f| f.severity == Severity::Blocker && !f.text.contains("overwrites")));

    let msg = fix(&fx, &ctx, "options.script_mods_disabled");
    assert!(msg.contains("scriptmodsenabled = 1") && msg.contains("Options.ini.sims4friends-20261213-180630.bak"), "{msg}");
    let msg = fix(&fx, &ctx, "options.mods_disabled");
    assert!(msg.contains("modsdisabled = 0"), "{msg}");

    let expect: &[u8] =
        b"[options]\r\nedgescrolling = 1\r\n\r\nscriptmodsenabled = 1\r\nmodsdisabled = 0\r\nlanguage = de-DE\r\nname = M\xfcller\r\n";
    assert_eq!(std::fs::read(fx.user_dir.join("Options.ini")).unwrap(), expect);
    // first backup holds the untouched original, second one the intermediate state
    assert_eq!(std::fs::read(fx.user_dir.join("Options.ini.sims4friends-20261213-180630.bak")).unwrap(), original);
    assert!(fx.user_dir.join("Options.ini.sims4friends-20261213-180630.bak-2").is_file());
    assert!(diagnose(&fx.install(), &ctx).is_empty());

    // applying again changes nothing and writes no further backup
    let again = apply(&fx.install(), &Fix::SetOption { key: "scriptmodsenabled".into(), value: "1".into() }, &ctx).unwrap();
    assert!(again.contains("nothing changed"), "{again}");
    assert!(!fx.user_dir.join("Options.ini.sims4friends-20261213-180630.bak-3").exists());
}

#[test]
fn missing_script_mods_key_counts_as_disabled_and_is_inserted() {
    let fx = Fixture::steam("1.0.0.0");
    write(&fx.user_dir.join("Options.ini"), b"[options]\r\nedgescrolling = 1\r\n");
    let ctx = fx.ctx();
    assert_eq!(ids(&diagnose(&fx.install(), &ctx)), vec!["options.script_mods_disabled"]);
    fix(&fx, &ctx, "options.script_mods_disabled");
    assert_eq!(
        std::fs::read(fx.user_dir.join("Options.ini")).unwrap(),
        b"[options]\r\nscriptmodsenabled = 1\r\nedgescrolling = 1\r\n"
    );
}

#[test]
fn options_fix_warns_while_game_runs_and_refuses_foreign_keys() {
    let fx = Fixture::steam("1.0.0.0");
    write(&fx.user_dir.join("Options.ini"), b"[options]\r\nscriptmodsenabled = 0\r\nmodsdisabled = 0\r\n");
    *fx.sys.running.lock().unwrap() = true;
    let ctx = fx.ctx();
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["options.script_mods_disabled", "game.running"]);
    assert!(findings[0].text.contains("overwrites the file when it quits"));
    assert_eq!(findings[1].severity, Severity::Blocker);
    let msg = fix(&fx, &ctx, "options.script_mods_disabled");
    assert!(msg.contains("Note:"), "{msg}");

    let err = apply(&fx.install(), &Fix::SetOption { key: "language".into(), value: "x".into() }, &ctx).unwrap_err();
    assert!(err.to_string().contains("does not change"));
}

#[test]
fn mods_folder_and_resource_cfg() {
    let fx = Fixture::steam("1.0.0.0");
    let ctx = fx.ctx();
    std::fs::remove_file(fx.mods().join("Resource.cfg")).unwrap();
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["mods.resource_cfg_missing"]);
    assert_eq!(findings[0].severity, Severity::Warn);
    fix(&fx, &ctx, "mods.resource_cfg_missing");
    assert_eq!(std::fs::read(fx.mods().join("Resource.cfg")).unwrap(), RESOURCE_CFG.as_bytes());
    // never overwrites a user's Resource.cfg
    write(&fx.mods().join("Resource.cfg"), b"custom");
    let msg = apply(&fx.install(), &Fix::CreateResourceCfg, &ctx).unwrap();
    assert!(msg.contains("already there"));
    assert_eq!(std::fs::read(fx.mods().join("Resource.cfg")).unwrap(), b"custom");

    std::fs::remove_dir_all(fx.mods()).unwrap();
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["mods.folder_missing"]);
    assert_eq!(findings[0].severity, Severity::Blocker);
    fix(&fx, &ctx, "mods.folder_missing");
    assert_eq!(std::fs::read(fx.mods().join("Resource.cfg")).unwrap(), RESOURCE_CFG.as_bytes());
    assert!(diagnose(&fx.install(), &ctx).is_empty());
}

#[test]
fn sims4friends_mod_missing_then_outdated() {
    let fx = Fixture::steam("1.0.0.0");
    let mut ctx = fx.ctx();
    // without an embedded mod the check is skipped
    assert!(diagnose(&fx.install(), &ctx).is_empty());
    assert!(apply(&fx.install(), &Fix::InstallMod, &ctx).is_err());

    ctx.embedded_mod = Some(b"script-v1".to_vec());
    ctx.mod_config = Some(ModConfig { ipc_port: 40123, token: "tok".into(), language: String::new() });
    assert_eq!(ids(&diagnose(&fx.install(), &ctx)), vec!["sims4friends_mod.missing"]);
    let msg = fix(&fx, &ctx, "sims4friends_mod.missing");
    assert!(msg.contains("Sims4Friends"), "{msg}");
    let i = fx.install();
    assert_eq!(modinstall::installed_sha256(&i).unwrap(), sha256_hex(b"script-v1"));
    assert_eq!(modinstall::installed_config(&i).unwrap().ipc_port, 40123);
    assert!(diagnose(&i, &ctx).is_empty());

    // new launcher with a new embedded mod; config is kept when none is given
    ctx.embedded_mod = Some(b"script-v2".to_vec());
    ctx.mod_config = None;
    let findings = diagnose(&i, &ctx);
    assert_eq!(ids(&findings), vec!["sims4friends_mod.outdated"]);
    assert_eq!(findings[0].severity, Severity::Blocker);
    fix(&fx, &ctx, "sims4friends_mod.outdated");
    assert_eq!(modinstall::installed_sha256(&i).unwrap(), sha256_hex(b"script-v2"));
    assert_eq!(modinstall::installed_config(&i).unwrap(), ModConfig { ipc_port: 40123, token: "tok".into(), language: String::new() });
    assert!(diagnose(&i, &ctx).is_empty());
}

#[test]
fn conflict_names() {
    for n in ["S4MP_release.ts4script", "s4mp_release.TS4SCRIPT", "S4MP_native", "s4mpconfig", "s4mpconfig.json", "S4MP_release_1.2.ts4script"] {
        assert!(is_conflict_name(n), "{n}");
    }
    for n in ["S4MP_logs", "S4MP_native.txt", "sims4friends.ts4script", "mc_cmd_center.ts4script", "S4MP_release.txt", "native"] {
        assert!(!is_conflict_name(n), "{n}");
    }
}

#[test]
fn conflicting_mod_is_moved_and_restored_without_loss() {
    let fx = Fixture::steam("1.0.0.0");
    let ctx = fx.ctx();
    let m = fx.mods();
    write(&m.join("S4MP_release.ts4script"), b"script-bytes");
    write(&m.join("S4MP_native").join("bin").join("native.dll"), b"dll-bytes");
    write(&m.join("S4MP_native").join("s4mpconfig.ini"), b"inner");
    write(&m.join("Sub").join("s4mpconfig.json"), b"cfg-bytes");
    write(&m.join("S4MP_logs").join("log.txt"), b"log");
    write(&m.join("other.package"), b"keep");

    let i = fx.install();
    let findings = diagnose(&i, &ctx);
    assert_eq!(ids(&findings), vec!["conflict.multiplayer_mod"]);
    assert_eq!(findings[0].severity, Severity::Blocker);
    match findings[0].fix.as_ref().unwrap() {
        Fix::QuarantineConflicts { entries } => {
            assert_eq!(entries, &vec![m.join("S4MP_native"), m.join("S4MP_release.ts4script"), m.join("Sub").join("s4mpconfig.json")]);
        }
        other => panic!("{other:?}"),
    }

    let msg = fix(&fx, &ctx, "conflict.multiplayer_mod");
    assert!(msg.contains(": 3.") && msg.contains("Sims4Friends_disabled"), "{msg}");
    let q = fx.user_dir.join("Sims4Friends_disabled").join("20261213-180630");
    assert_eq!(std::fs::read(q.join("S4MP_release.ts4script")).unwrap(), b"script-bytes");
    assert_eq!(std::fs::read(q.join("S4MP_native").join("bin").join("native.dll")).unwrap(), b"dll-bytes");
    assert_eq!(std::fs::read(q.join("Sub").join("s4mpconfig.json")).unwrap(), b"cfg-bytes");
    assert!(!m.join("S4MP_release.ts4script").exists() && !m.join("S4MP_native").exists());
    // untouched: logs and unrelated mods
    assert!(m.join("S4MP_logs").join("log.txt").is_file() && m.join("other.package").is_file() && m.join("Sub").is_dir());
    assert!(diagnose(&i, &ctx).is_empty());

    let msg = restore_conflicts(&i, None).unwrap();
    assert!(msg.contains(": 3."), "{msg}");
    assert_eq!(std::fs::read(m.join("S4MP_release.ts4script")).unwrap(), b"script-bytes");
    assert_eq!(std::fs::read(m.join("S4MP_native").join("bin").join("native.dll")).unwrap(), b"dll-bytes");
    assert_eq!(std::fs::read(m.join("S4MP_native").join("s4mpconfig.ini")).unwrap(), b"inner");
    assert_eq!(std::fs::read(m.join("Sub").join("s4mpconfig.json")).unwrap(), b"cfg-bytes");
    assert!(!fx.user_dir.join("Sims4Friends_disabled").exists(), "empty quarantine is cleaned up");
    assert_eq!(restore_conflicts(&i, None).unwrap(), "There is nothing to restore.");
    assert_eq!(ids(&diagnose(&i, &ctx)), vec!["conflict.multiplayer_mod"]);
}

#[test]
fn restore_never_overwrites_and_can_target_one_stamp() {
    let fx = Fixture::steam("1.0.0.0");
    let ctx = fx.ctx();
    let i = fx.install();
    let m = fx.mods();
    write(&m.join("S4MP_release.ts4script"), b"first");
    fix(&fx, &ctx, "conflict.multiplayer_mod");
    // the user reinstalled it; quarantine again at the same second -> second folder
    write(&m.join("S4MP_release.ts4script"), b"second");
    fix(&fx, &ctx, "conflict.multiplayer_mod");
    let root = fx.user_dir.join("Sims4Friends_disabled");
    assert_eq!(std::fs::read(root.join("20261213-180630").join("S4MP_release.ts4script")).unwrap(), b"first");
    assert_eq!(std::fs::read(root.join("20261213-180630-2").join("S4MP_release.ts4script")).unwrap(), b"second");

    assert!(restore_conflicts(&i, Some("nope")).is_err());
    assert!(restore_conflicts(&i, Some("../x")).is_err());
    let msg = restore_conflicts(&i, Some("20261213-180630")).unwrap();
    assert!(msg.starts_with("Entries moved back") && msg.contains(": 1."), "{msg}");
    assert_eq!(std::fs::read(m.join("S4MP_release.ts4script")).unwrap(), b"first");

    // restoring the rest must not overwrite what is there now
    let msg = restore_conflicts(&i, None).unwrap();
    assert!(msg.contains("Skipped"), "{msg}");
    assert_eq!(std::fs::read(m.join("S4MP_release.ts4script")).unwrap(), b"first");
    assert_eq!(std::fs::read(root.join("20261213-180630-2").join("S4MP_release.ts4script")).unwrap(), b"second");
}

#[test]
fn quarantine_refuses_foreign_paths_and_running_game() {
    let fx = Fixture::steam("1.0.0.0");
    let ctx = fx.ctx();
    let i = fx.install();
    write(&fx.mods().join("other.package"), b"keep");
    write(&fx.user_dir.join("S4MP_native"), b"outside mods");
    let e = apply(&i, &Fix::QuarantineConflicts { entries: vec![fx.mods().join("other.package")] }, &ctx).unwrap_err();
    assert!(e.to_string().contains("left alone"));
    let e = apply(&i, &Fix::QuarantineConflicts { entries: vec![fx.user_dir.join("S4MP_native")] }, &ctx).unwrap_err();
    assert!(e.to_string().contains("not in the Mods folder"));
    assert!(fx.mods().join("other.package").is_file() && fx.user_dir.join("S4MP_native").is_file());
    assert!(!fx.user_dir.join("Sims4Friends_disabled").exists());

    write(&fx.mods().join("S4MP_release.ts4script"), b"x");
    *fx.sys.running.lock().unwrap() = true;
    let findings = diagnose(&i, &ctx);
    assert_eq!(find(&findings, "game.running").severity, Severity::Blocker);
    let e = apply(&i, find(&findings, "conflict.multiplayer_mod").fix.as_ref().unwrap(), &ctx).unwrap_err();
    assert!(e.to_string().contains("still running"));
    assert!(fx.mods().join("S4MP_release.ts4script").is_file());
}

#[test]
fn game_version_older_than_host_triggers_store_update() {
    let fx = Fixture::steam("1.129.10.1030");
    let mut ctx = fx.ctx();
    ctx.host_game_version = Some("1.130.84.1020".into());
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["game.version_mismatch"]);
    assert_eq!(findings[0].severity, Severity::Blocker);
    assert!(findings[0].text.contains("1.129.10.1030") && findings[0].text.contains("1.130.84.1020"));
    let msg = fix(&fx, &ctx, "game.version_mismatch");
    assert!(msg.contains("Steam"), "{msg}");
    assert_eq!(*fx.sys.urls.lock().unwrap(), vec!["steam://validate/1222670".to_string()]);

    // while the game runs the update is refused and nothing is started
    *fx.sys.running.lock().unwrap() = true;
    let e = apply(&fx.install(), &Fix::UpdateGame, &ctx).unwrap_err();
    assert!(e.to_string().contains("still running"));
    assert_eq!(fx.sys.urls.lock().unwrap().len(), 1);
}

#[test]
fn game_version_on_ea_uses_ea_app() {
    let fx = Fixture::ea("1.129.10.1030");
    *fx.sys.ea_app.lock().unwrap() = Some(fx.root().join("EALauncher.exe"));
    let mut ctx = fx.ctx();
    ctx.host_game_version = Some("1.130.84.1020".into());
    let msg = fix(&fx, &ctx, "game.version_mismatch");
    assert!(msg.contains("EA App"), "{msg}");
    assert_eq!(fx.sys.spawned.lock().unwrap().len(), 1);
    assert!(fx.sys.urls.lock().unwrap().is_empty());
}

#[test]
fn game_newer_than_host_and_unknown_version() {
    let fx = Fixture::steam("1.131.0.1000");
    let mut ctx = fx.ctx();
    ctx.host_game_version = Some("1.130.84.1020".into());
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["game.newer_than_host"]);
    assert!(findings[0].fix.is_none());
    assert!(findings[0].text.contains("The host needs"));

    std::fs::remove_file(fx.game_dir.join("Game").join("Bin").join("Default.ini")).unwrap();
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["game.version_unknown"]);
    assert_eq!(findings[0].severity, Severity::Warn);
}

#[test]
fn unknown_platform_mismatch_has_no_fix() {
    let fx = Fixture::ea("1.0.0.0");
    std::fs::remove_dir(fx.game_dir.join("__Installer")).unwrap();
    let mut ctx = fx.ctx();
    ctx.host_game_version = Some("1.1.0.0".into());
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["game.version_mismatch"]);
    assert!(findings[0].fix.is_none());
    assert!(apply(&fx.install(), &Fix::UpdateGame, &ctx).is_err());
}

#[test]
fn steam_pending_update_variants() {
    let fx = Fixture::steam("1.0.0.0");
    let ctx = fx.ctx();
    fx.set_acf(4, "27241311", "27300000");
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["steam.update_pending"]);
    assert!(findings[0].text.contains("27241311 → 27300000"), "{}", findings[0].text);
    assert_eq!(findings[0].fix, Some(Fix::UpdateGame));

    fx.set_acf(1026, "27241311", "27300000");
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["steam.update_pending"]);
    assert!(findings[0].text.contains("download 25 %"), "{}", findings[0].text);
    fix(&fx, &ctx, "steam.update_pending");
    assert_eq!(fx.sys.urls.lock().unwrap().len(), 1);

    fx.set_acf(4, "27300000", "0");
    assert!(diagnose(&fx.install(), &ctx).is_empty());

    // together with a version mismatch the store update is offered only once
    fx.set_acf(4, "27241311", "27300000");
    let mut ctx = fx.ctx();
    ctx.host_game_version = Some("2.0.0.0".into());
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["game.version_mismatch", "steam.update_pending"]);
    assert_eq!(findings.iter().filter(|f| f.fix == Some(Fix::UpdateGame)).count(), 1);
}

#[test]
fn running_game_is_info_when_nothing_else_is_wrong() {
    let fx = Fixture::steam("1.0.0.0");
    *fx.sys.running.lock().unwrap() = true;
    let findings = diagnose(&fx.install(), &fx.ctx());
    assert_eq!(ids(&findings), vec!["game.running"]);
    assert_eq!(findings[0].severity, Severity::Info);
    assert!(findings[0].fix.is_none());

    // with a pending version mismatch it becomes a blocker
    let mut ctx = fx.ctx();
    ctx.host_game_version = Some("2.0.0.0".into());
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["game.version_mismatch", "game.running"]);
    assert_eq!(findings[1].severity, Severity::Blocker);
}

#[test]
fn stale_cache_after_version_change() {
    let fx = Fixture::steam("1.130.84.1020");
    let ctx = fx.ctx();
    let cache = fx.user_dir.join("localthumbcache.package");
    write(&cache, b"cache");
    write(&fx.user_dir.join("localsimtexturecache.package"), b"other cache");
    // same version: cache is fine
    assert!(diagnose(&fx.install(), &ctx).is_empty());
    // game was updated but not started since (binary GameVersion.txt still old)
    write(&fx.user_dir.join("GameVersion.txt"), &game_version_txt("1.129.10.1030"));
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["cache.stale"]);
    assert_eq!(findings[0].severity, Severity::Info);
    assert!(findings[0].text.contains("1.129.10.1030"));

    // refuses while running, refuses any other file
    *fx.sys.running.lock().unwrap() = true;
    assert!(apply(&fx.install(), findings[0].fix.as_ref().unwrap(), &ctx).is_err());
    *fx.sys.running.lock().unwrap() = false;
    let other = Fix::DeleteCache { file: fx.user_dir.join("Options.ini") };
    assert!(apply(&fx.install(), &other, &ctx).unwrap_err().to_string().contains("not a cache file"));
    let other = Fix::DeleteCache { file: fx.mods().join("localthumbcache.package") };
    assert!(apply(&fx.install(), &other, &ctx).is_err());
    assert!(cache.is_file() && fx.user_dir.join("Options.ini").is_file());

    let msg = fix(&fx, &ctx, "cache.stale");
    assert!(msg.contains("Deleted"), "{msg}");
    assert!(!cache.exists());
    assert!(fx.user_dir.join("localsimtexturecache.package").is_file(), "only the one cache file is deleted");
    assert!(diagnose(&fx.install(), &ctx).is_empty());
}

#[test]
fn firewall_rule_missing_returns_command_and_elevates_only_when_allowed() {
    let fx = Fixture::steam("1.0.0.0");
    *fx.sys.firewall.lock().unwrap() = FirewallRule::Absent;
    let mut ctx = fx.ctx();
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["firewall.rule_missing"]);
    assert_eq!(findings[0].severity, Severity::Info);
    ctx.role = Role::Host;
    assert_eq!(diagnose(&fx.install(), &ctx)[0].severity, Severity::Warn);

    let expected = format!(
        "netsh advfirewall firewall add rule name=\"Sims4Friends\" dir=in action=allow program=\"{}\" enable=yes profile=any remoteip=LocalSubnet,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,100.64.0.0/10,169.254.0.0/16,fe80::/10,fc00::/7",
        fx.launcher.display()
    );
    assert_eq!(firewall_add_command(&fx.launcher), expected);
    assert_eq!(firewall_remove_command(), "netsh advfirewall firewall delete rule name=\"Sims4Friends\"");

    // not allowed: only the command is returned, nothing is started
    let msg = fix(&fx, &ctx, "firewall.rule_missing");
    assert!(msg.contains(&expected) && msg.contains("not changed"), "{msg}");
    assert!(fx.sys.elevated.lock().unwrap().is_empty());

    // allowed: exactly one elevated netsh call
    ctx.allow_elevation = true;
    let msg = fix(&fx, &ctx, "firewall.rule_missing");
    assert!(msg.contains("administrator rights"), "{msg}");
    let calls = fx.sys.elevated.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "netsh");
    assert_eq!(format!("netsh {}", calls[0].1), expected);
}

#[test]
fn firewall_rule_for_other_program_is_replaced() {
    let fx = Fixture::steam("1.0.0.0");
    *fx.sys.firewall.lock().unwrap() = FirewallRule::OtherProgram;
    let mut ctx = fx.ctx();
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["firewall.rule_other_program"]);
    let msg = fix(&fx, &ctx, "firewall.rule_other_program");
    assert!(msg.contains("delete rule name=\"Sims4Friends\" & netsh advfirewall firewall add rule"), "{msg}");
    ctx.allow_elevation = true;
    fix(&fx, &ctx, "firewall.rule_other_program");
    let calls = fx.sys.elevated.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "cmd.exe");
    assert!(calls[0].1.starts_with("/C \"netsh advfirewall firewall delete rule"), "{}", calls[0].1);

    // unknown state (e.g. not Windows) produces no finding
    *fx.sys.firewall.lock().unwrap() = FirewallRule::Unknown;
    assert!(diagnose(&fx.install(), &ctx).is_empty());
}

#[test]
fn tunnel_interface_gives_mtu_hint() {
    let fx = Fixture::steam("1.0.0.0");
    let mut ctx = fx.ctx();
    ctx.tunnel_interfaces = vec!["wg0".into(), "Tailscale".into()];
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["net.tunnel"]);
    assert_eq!(findings[0].severity, Severity::Info);
    assert!(findings[0].text.contains("wg0, Tailscale") && findings[0].text.contains("MTU"), "{}", findings[0].text);
    assert!(findings[0].fix.is_none());
}

#[test]
fn launcher_leftovers_are_removed_but_nothing_else() {
    let fx = Fixture::steam("1.0.0.0");
    let ctx = fx.ctx();
    let old = selfupdate::old_path(&fx.launcher);
    write(&old, b"previous launcher");
    let unrelated = fx.launcher.with_file_name("notes.old");
    write(&unrelated, b"not ours");
    let findings = diagnose(&fx.install(), &ctx);
    assert_eq!(ids(&findings), vec!["launcher.leftovers"]);
    assert!(findings[0].text.contains("sims4friends.exe.old"));

    let e = apply(&fx.install(), &Fix::RemoveLeftovers { files: vec![unrelated.clone()] }, &ctx).unwrap_err();
    assert!(e.to_string().contains("not a leftover"));
    let e = apply(&fx.install(), &Fix::RemoveLeftovers { files: vec![fx.launcher.clone()] }, &ctx);
    assert!(e.is_err());

    let msg = fix(&fx, &ctx, "launcher.leftovers");
    assert!(msg.starts_with("Leftovers") && msg.contains(": 1."), "{msg}");
    assert!(!old.exists() && unrelated.is_file() && fx.launcher.is_file());
    assert!(diagnose(&fx.install(), &ctx).is_empty());
}

#[test]
fn everything_wrong_at_once_can_be_fixed_in_one_pass() {
    let fx = Fixture::steam("1.129.0.1000");
    write(&fx.user_dir.join("Options.ini"), b"[options]\r\nscriptmodsenabled = 0\r\nmodsdisabled = 1\r\n");
    std::fs::remove_dir_all(fx.mods()).unwrap();
    write(&fx.user_dir.join("GameVersion.txt"), &game_version_txt("1.128.0.1000"));
    write_with_mtime(&fx.user_dir.join("localthumbcache.package"), b"c", SystemTime::now() - Duration::from_secs(5));
    write(&selfupdate::old_path(&fx.launcher), b"old");
    *fx.sys.firewall.lock().unwrap() = FirewallRule::Absent;
    let mut ctx = fx.ctx();
    ctx.role = Role::Client;
    ctx.host_game_version = Some("1.130.84.1020".into());
    ctx.embedded_mod = Some(b"script".to_vec());
    ctx.tunnel_interfaces = vec!["wg0".into()];

    let i = fx.install();
    let findings = diagnose(&i, &ctx);
    assert_eq!(
        ids(&findings),
        vec![
            "options.script_mods_disabled",
            "options.mods_disabled",
            "mods.folder_missing",
            "sims4friends_mod.missing",
            "game.version_mismatch",
            "cache.stale",
            "firewall.rule_missing",
            "launcher.leftovers",
            "net.tunnel",
        ]
    );
    for f in &findings {
        assert!(!f.text.is_empty());
        if let Some(fix) = &f.fix {
            let msg = apply(&i, fix, &ctx).unwrap();
            assert!(msg.ends_with('.') || msg.contains("netsh"), "{msg}");
        }
    }
    // what remains needs the store (simulated here) or the user's consent
    assert_eq!(ids(&diagnose(&i, &ctx)), vec!["game.version_mismatch", "firewall.rule_missing", "net.tunnel"]);
    fx.set_game_version("1.130.84.1020");
    *fx.sys.firewall.lock().unwrap() = FirewallRule::Present;
    assert_eq!(ids(&diagnose(&i, &ctx)), vec!["net.tunnel"]);
}

/// The Mods folder is a link to another drive (here: a folder outside the
/// user folder, with renames into the user folder failing like they do across
/// volumes): the entries go next to the real Mods folder and come back.
#[test]
fn conflicting_mod_on_another_drive_is_parked_next_to_the_mods_folder() {
    let fx = Fixture::steam("1.0.0.0");
    let ctx = fx.ctx();
    let mut i = fx.install();
    let drive_d = fx.root().join("LaufwerkD");
    i.mods_dir = drive_d.join("SimsMods");
    let m = i.mods_dir.clone();
    write(&m.join("Resource.cfg"), RESOURCE_CFG_FIXTURE);
    write(&m.join("S4MP_release.ts4script"), b"script-bytes");
    write(&m.join("S4MP_native").join("bin").join("native.dll"), b"dll-bytes");
    write(&m.join("Sub").join("s4mpconfig.json"), b"cfg-bytes");
    write(&m.join("other.package"), b"keep");
    let entries = conflict_entries(&m);
    assert_eq!(entries.len(), 3);

    let user_dir = fx.user_dir.clone();
    let tried_user_dir = std::cell::Cell::new(0usize);
    let cross_volume = |from: &Path, to: &Path| -> std::io::Result<()> {
        if to.starts_with(&user_dir) {
            tried_user_dir.set(tried_user_dir.get() + 1);
            return Err(std::io::Error::new(std::io::ErrorKind::CrossesDevices, "not the same device"));
        }
        std::fs::rename(from, to)
    };
    let msg = super::quarantine_with(&i, &entries, &ctx, &cross_volume).unwrap();
    assert!(msg.contains(": 3.") && msg.contains("drive of the Mods folder"), "{msg}");
    assert!(!msg.contains(r"\\?\"), "{msg}");
    assert_eq!(tried_user_dir.get(), 1, "the user folder is not tried again for every entry");

    let parked = drive_d.join("Sims4Friends_disabled").join("20261213-180630");
    assert_eq!(std::fs::read(parked.join("S4MP_release.ts4script")).unwrap(), b"script-bytes");
    assert_eq!(std::fs::read(parked.join("S4MP_native").join("bin").join("native.dll")).unwrap(), b"dll-bytes");
    assert_eq!(std::fs::read(parked.join("Sub").join("s4mpconfig.json")).unwrap(), b"cfg-bytes");
    assert!(conflict_entries(&m).is_empty());
    assert!(m.join("other.package").is_file());
    // Not inside anything the game scans.
    assert!(!parked.starts_with(&m));
    // The user folder remembers where they went.
    let manifest = fx.user_dir.join("Sims4Friends_disabled").join("20261213-180630").join("sims4friends-restore.json");
    assert!(std::fs::read_to_string(&manifest).unwrap().contains("moved_to"));

    let msg = restore_conflicts(&i, None).unwrap();
    assert!(msg.contains(": 3."), "{msg}");
    assert_eq!(std::fs::read(m.join("S4MP_release.ts4script")).unwrap(), b"script-bytes");
    assert_eq!(std::fs::read(m.join("S4MP_native").join("bin").join("native.dll")).unwrap(), b"dll-bytes");
    assert_eq!(std::fs::read(m.join("Sub").join("s4mpconfig.json")).unwrap(), b"cfg-bytes");
    assert!(!drive_d.join("Sims4Friends_disabled").exists(), "empty folders are cleaned up");
    assert!(!fx.user_dir.join("Sims4Friends_disabled").exists());
    assert_eq!(restore_conflicts(&i, None).unwrap(), "There is nothing to restore.");
}

/// If nothing can be moved at all, nothing is left behind and the message
/// says what to do by hand.
#[test]
fn quarantine_that_cannot_move_anything_explains_and_leaves_no_folders() {
    let fx = Fixture::steam("1.0.0.0");
    let ctx = fx.ctx();
    let i = fx.install();
    write(&fx.mods().join("S4MP_release.ts4script"), b"x");
    let never = |_: &Path, _: &Path| -> std::io::Result<()> { Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "locked")) };
    let err = format!("{:#}", super::quarantine_with(&i, &conflict_entries(&fx.mods()), &ctx, &never).unwrap_err());
    assert!(err.contains("0 of 1") && err.contains("by hand"), "{err}");
    assert!(fx.mods().join("S4MP_release.ts4script").is_file());
    assert!(!fx.user_dir.join("Sims4Friends_disabled").exists());

    // A manifest pointing somewhere Sims4Friends would never have used is ignored.
    let stamp = fx.user_dir.join("Sims4Friends_disabled").join("20200101-000000");
    let outside = fx.root().join("Fremd");
    write(&outside.join("S4MP_release.ts4script"), b"not ours to move");
    std::fs::remove_file(fx.mods().join("S4MP_release.ts4script")).unwrap();
    let forged = serde_json::json!({ "entries": ["S4MP_release.ts4script"], "moved_to": outside.to_string_lossy() });
    write(&stamp.join("sims4friends-restore.json"), forged.to_string().as_bytes());
    assert_eq!(restore_conflicts(&i, None).unwrap(), "There is nothing to restore.");
    assert!(outside.join("S4MP_release.ts4script").is_file());
    assert!(!fx.mods().join("S4MP_release.ts4script").exists());
}
