//! End-to-end tests: the real `sims4friends` binary as child processes on loopback,
//! with fixture game / user folders and a fake in-game mod.

mod common;

use common::*;
use sims4friends_net::host::{Host, HostConfig, HostEvent};
use sims4friends_net::FileProvider;
use sims4friends_proto::{FileKind, Identity, Role, BOOTSTRAP_VERSION, BROADCAST_PEER, HOST_PEER, PROTO_VERSION};
use std::path::Path;
use std::sync::Arc;

const V_NEW: &str = "1.130.84.1020";
const V_OLD: &str = "1.129.10.1030";

fn peer_id(session: &sims4friends_proto::Session, name: &str) -> u16 {
    session.peers.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("{name} not in {session:?}")).id
}

/// (1) Host + 3 clients; the mods exchange game frames host -> all,
/// client -> host -> others; save transfer; leave; host loss.
#[test]
fn host_and_three_clients_exchange_game_frames() {
    let host_fx = Fixture::new(V_NEW);
    let save = noise(300_000, 7);
    write(&host_fx.saves().join("Slot_00000002.save"), &save);
    let (mut host, port) = start_host(&host_fx, "Hosti", "SECRET-42", &[]);
    assert!(host.output().contains("Room code: SECRET-42"), "{}", host.output());
    assert!(host.output().contains("Slot_00000002"), "{}", host.output());
    assert!(host_fx.mods().join("Sims4Friends").join("sims4friends.ts4script").is_file());

    let names = ["Anna", "Ben", "Cleo"];
    let fixtures: Vec<Fixture> = names.iter().map(|_| Fixture::new(V_NEW)).collect();
    // One client already has a save of its own; it must survive untouched.
    write(&fixtures[0].saves().join("Slot_00000001.save"), b"anna's own save");
    let mut clients: Vec<Proc> = names.iter().zip(&fixtures).map(|(n, fx)| start_client(fx, n, "SECRET-42", port, &[])).collect();
    for c in &clients {
        c.wait_line("Joined as player");
        c.wait_line("Save taken over: Slot_5a000000.save");
        c.wait_line("Mods: the same as the host's");
    }
    host.wait_nth(" joined (player", 3);
    for fx in &fixtures {
        assert_eq!(std::fs::read(fx.saves().join("Slot_5a000000.save")).unwrap(), save, "imported save equals the host's");
        assert!(fx.mods().join("Sims4Friends").join("sims4friends.ts4script").is_file());
    }
    assert_eq!(std::fs::read(fixtures[0].saves().join("Slot_00000001.save")).unwrap(), b"anna's own save");
    assert_eq!(
        sha256_file(&host_fx.mods().join("Sims4Friends").join("sims4friends.ts4script")),
        sha256_file(&fixtures[2].mods().join("Sims4Friends").join("sims4friends.ts4script"))
    );

    // The mods connect.
    let mut host_mod = FakeMod::connect(&host_fx);
    let hs = host_mod.wait_session(|s| s.role == Role::Host && s.peers.len() == 4);
    assert_eq!(hs.peer_id, 0);
    assert_eq!(hs.save_slot, "Slot_00000002");
    host.wait_line("The mod in the game is connected");
    let mut mods: Vec<FakeMod> = fixtures.iter().map(FakeMod::connect).collect();
    let mut ids = Vec::new();
    for (m, name) in mods.iter_mut().zip(names) {
        let s = m.wait_session(|s| s.role == Role::Client && s.peers.len() == 4);
        assert_eq!(s.save_slot, "Slot_5a000000");
        assert_eq!(s.peer_id, peer_id(&hs, name));
        ids.push(s.peer_id);
    }
    assert!(ids.iter().all(|id| *id >= 1));

    // host -> all
    host_mod.send_game(BROADCAST_PEER, 1, b"from the host to all");
    for m in mods.iter_mut() {
        let g = m.expect_game();
        assert_eq!((g.peer, g.channel, g.data.as_slice()), (HOST_PEER, 1, &b"from the host to all"[..]));
    }
    // host -> one client
    host_mod.send_game(ids[1], 1, b"only ben");
    assert_eq!(mods[1].expect_game().data, b"only ben");
    mods[0].expect_no_game();
    mods[2].expect_no_game();
    // client -> everyone else, via the host
    mods[0].send_game(BROADCAST_PEER, 4, b"hello from anna");
    for g in [host_mod.expect_game(), mods[1].expect_game(), mods[2].expect_game()] {
        assert_eq!((g.peer, g.channel, g.data.as_slice()), (ids[0], 4, &b"hello from anna"[..]));
    }
    mods[0].expect_no_game();
    // client -> host only
    mods[2].send_game(HOST_PEER, 2, b"command from cleo");
    let g = host_mod.expect_game();
    assert_eq!((g.peer, g.channel, g.data.as_slice()), (ids[2], 2, &b"command from cleo"[..]));
    mods[0].expect_no_game();
    mods[1].expect_no_game();
    // client -> another client
    mods[1].send_game(ids[2], 3, b"ben to cleo");
    let g = mods[2].expect_game();
    assert_eq!((g.peer, g.channel, g.data.as_slice()), (ids[1], 3, &b"ben to cleo"[..]));
    host_mod.expect_no_game();
    // order is kept under a burst
    for i in 0..200u32 {
        host_mod.send_game(BROADCAST_PEER, 1, &i.to_le_bytes());
    }
    for m in mods.iter_mut() {
        for i in 0..200u32 {
            assert_eq!(m.expect_game().data, i.to_le_bytes());
        }
    }

    // The picture of a photo (control message, at most 1 MiB as base64) stays ahead of the command that shows it, and a
    // player who comes back gets 8 MiB of pictures at once without being dropped.
    let picture = noise(1_400_000, 3);
    mods[0].send_game(HOST_PEER, 3, &picture);
    mods[0].send_game(HOST_PEER, 2, b"take photo");
    assert!(host_mod.expect_game().data == picture);
    assert_eq!(host_mod.expect_game().data, b"take photo");
    for _ in 0..8 {
        host_mod.send_game(ids[0], 3, &picture);
    }
    host_mod.send_game(ids[0], 1, b"new photo");
    for _ in 0..8 {
        assert!(mods[0].expect_game().data == picture);
    }
    assert_eq!(mods[0].expect_game().data, b"new photo");

    // One client leaves cleanly.
    let mut cleo = clients.pop().unwrap();
    assert_eq!(cleo.stop(), 0, "{}", cleo.output());
    host.wait_line("Cleo left the session");
    clients[0].wait_line("Cleo left the session");
    host_mod.wait_session(|s| s.peers.len() == 3);
    mods[0].wait_session(|s| s.peers.len() == 3);

    // The host disappears: clients notice and keep trying.
    host.kill();
    for c in &clients {
        c.wait_line("The connection to the host was ended");
        c.wait_line("Trying again in");
    }
    mods[0].wait_session(|s| s.role == Role::Idle);
    for c in clients.iter_mut() {
        assert_eq!(c.stop(), 0, "{}", c.output());
    }
}

/// (2) A client with an older game: the store update is triggered (test hook),
/// the launcher waits for the new version and then joins.
#[test]
fn client_with_older_game_updates_then_joins() {
    let host_fx = Fixture::new(V_NEW);
    let (host, port) = start_host(&host_fx, "Hosti", "code", &["--no-save"]);
    let fx = Fixture::new(V_OLD);
    let before = std::fs::read(fx.default_ini()).unwrap();
    let store = fx.store_updates_to(V_NEW);
    let mut client = start_client(&fx, "Spaeti", "code", port, &[]);
    client.wait_line(&format!("Your game has version {V_OLD}, the host has {V_NEW}"));
    client.wait_line("steam://validate/1222670");
    host.wait_line("Spaeti is updating their game");
    assert!(store.join().unwrap(), "the launcher never asked the store for an update");
    assert!(std::fs::read_to_string(fx.marker()).unwrap().contains("steam://validate/1222670"));
    client.wait_line(&format!("Your game is on version {V_NEW} now"));
    client.wait_line("Joined as player 1");
    host.wait_line("Spaeti joined");
    // The launcher itself never wrote the game file: only the "store" (this test) did.
    assert_ne!(std::fs::read(fx.default_ini()).unwrap(), before);
    assert_eq!(std::fs::read_to_string(fx.default_ini()).unwrap(), default_ini(V_NEW));
    assert_eq!(client.stop(), 0);
}

/// (2b) The host has the older game: the client reports it, the host triggers
/// its own update, and the waiting client gets in afterwards.
#[test]
fn host_with_older_game_updates_when_a_client_is_newer() {
    let host_fx = Fixture::new(V_OLD);
    let (host, port) = start_host(&host_fx, "Hosti", "code", &["--no-save"]);
    let store = host_fx.store_updates_to(V_NEW);
    let fx = Fixture::new(V_NEW);
    let mut client = start_client(&fx, "Neuling", "code", port, &[]);
    client.wait_line("The host has to update");
    host.wait_line(&format!("Neuling has the newer game version {V_NEW}"));
    assert!(store.join().unwrap(), "the host never asked the store for an update");
    host.wait_line(&format!("Your game is on version {V_NEW} now"));
    client.wait_line("Joined as player 1");
    assert_eq!(host.count("has the newer game version"), 1, "update triggered once:\n{}", host.output());
    assert!(!fx.marker().exists(), "the client must not trigger an update of its own");
    assert_eq!(client.stop(), 0);
}

fn modified_copy(dir: &Path) -> std::path::PathBuf {
    let exe = dir.join("launcher").join("sims4friends.exe");
    let mut bytes = std::fs::read(EXE).unwrap();
    bytes.push(0);
    write(&exe, &bytes);
    exe
}

/// Only a debug build reads it; a release build would ask GitHub itself.
const UPDATES: &str = "SIMS4FRIENDS_TEST_UPDATES";

/// (3) A client whose launcher differs fetches the release with the host's
/// version, checks it against the host's program, swaps itself, restarts with
/// the same arguments and joins.
#[test]
fn client_with_different_launcher_updates_itself_and_joins() {
    let host_fx = Fixture::new(V_NEW);
    let (host, port) = start_host(&host_fx, "Hosti", "code", &["--no-save"]);
    let fx = Fixture::new(V_NEW);
    let exe = modified_copy(fx.root());
    let host_sha = sha256_file(Path::new(EXE));
    assert_ne!(sha256_file(&exe), host_sha);
    let updates = Updates::with(&[(env!("CARGO_PKG_VERSION"), &std::fs::read(EXE).unwrap())]);

    let addr = format!("127.0.0.1:{port}");
    let args = ["join", &addr, "--name", "Kopie", "--code", "code"];
    let mut client = Proc::spawn_with(&[(UPDATES, &updates.place)], &exe, "client Kopie", Some(&fx), &args);
    client.wait_line("is loaded from GitHub and started");
    client.wait_line("Sims4Friends was updated and restarts");
    // From here on the output comes from the restarted launcher.
    client.wait_line("Sims4Friends was updated to the host's version and restarted");
    client.wait_line("Joined as player");
    host.wait_line("Kopie is updating Sims4Friends to your version");
    host.wait_line("Kopie joined");
    assert_eq!(sha256_file(&exe), host_sha, "the client's executable is now the host's");
    assert_eq!(client.count("is loaded from GitHub and started"), 1, "no update loop:\n{}", client.output());

    // The restarted launcher is fully wired: its mod bridge answers.
    let mut m = FakeMod::connect(&fx);
    m.wait_session(|s| s.role == Role::Client && s.peers.len() == 2);

    assert_eq!(client.stop(), 0, "{}", client.output());
    assert!(!exe.with_file_name("sims4friends.exe.sims4friends-tmp").exists());
}

/// A host as the net crate makes it, saying it has `version` of the launcher.
fn host_saying(version: &str) -> (Host, std::sync::mpsc::Receiver<HostEvent>) {
    struct NoFiles;
    impl FileProvider for NoFiles {
        fn resolve(&self, _: FileKind, _: &str) -> Option<(std::path::PathBuf, String)> {
            None
        }
    }
    let identity = Identity {
        name: "Hosti".into(),
        bootstrap: BOOTSTRAP_VERSION,
        proto: PROTO_VERSION,
        app_version: version.into(),
        app_sha256: "ab".repeat(32),
        mod_sha256: String::new(),
        game_version: V_NEW.into(),
        game_build: String::new(),
        platform: "steam".into(),
        os: std::env::consts::OS.into(),
    };
    let bind = vec!["127.0.0.1:0".parse().unwrap()];
    Host::start(HostConfig { bind, room_code: "code".into(), identity, files: Arc::new(NoFiles), save: None }).unwrap()
}

/// (3a) A launcher is only replaced by the release the host really runs, and
/// never by an older one: the signature says a release is genuine, not current.
#[test]
fn a_host_cannot_make_a_client_run_anything_else() {
    let other = b"not what the host runs".to_vec();
    type Releases<'a> = &'a [(&'a str, &'a [u8])];
    let cases: [(&str, Releases, &str); 4] = [
        ("0.0.1", &[("0.0.1", &other)], "The host has the older Sims4Friends version 0.0.1"),
        ("999.0.0", &[("999.0.0", &other)], "is not the published one"),
        ("999.0.0", &[], "could not be found on GitHub"),
        ("999.0/../x", &[], "is not a version"),
    ];
    for (version, releases, said) in cases {
        let (host, events) = host_saying(version);
        let updates = Updates::with(releases);
        let fx = Fixture::new(V_NEW);
        let exe = modified_copy(fx.root());
        let sha = sha256_file(&exe);
        let addr = host.local_addrs()[0].to_string();
        let args = ["join", &addr, "--name", "Kopie", "--code", "code"];
        let mut client = Proc::spawn_with(&[(UPDATES, &updates.place)], &exe, "client Kopie", Some(&fx), &args);
        assert_eq!(client.wait_exit(), 1, "{version}: {}", client.output());
        assert!(client.output().contains(said), "{version}: {}", client.output());
        assert_eq!(sha256_file(&exe), sha, "{version}: executable untouched");
        assert!(!updates.asked().iter().any(|path| path.ends_with(".zip")), "{version}: {:?}", updates.asked());
        if !version.starts_with("999.0.0") {
            assert!(updates.asked().is_empty(), "{version}: {:?}", updates.asked());
        }
        if version == "0.0.1" {
            let told = |e| matches!(e, HostEvent::Status { status, .. } if status.detail.contains("has the newer Sims4Friends version"));
            let wait = std::time::Duration::from_secs(10);
            assert!(std::iter::from_fn(|| events.recv_timeout(wait).ok()).any(told), "the host hears that it has to update");
        }
    }
}

/// (3b) The loop guard: a launcher that was just updated and still differs stops.
#[test]
fn self_update_is_not_repeated() {
    let host_fx = Fixture::new(V_NEW);
    let (_host, port) = start_host(&host_fx, "Hosti", "code", &["--no-save"]);
    let fx = Fixture::new(V_NEW);
    let exe = modified_copy(fx.root());
    let sha = sha256_file(&exe);
    let addr = format!("127.0.0.1:{port}");
    let mut client = Proc::spawn_exe(
        &exe,
        "client Schleife",
        Some(&fx),
        &["--updated-from", "00ff", "join", &addr, "--name", "Schleife", "--code", "code"],
    );
    assert_eq!(client.wait_exit(), 1, "{}", client.output());
    assert!(client.output().contains("The automatic update is not repeated"), "{}", client.output());
    assert_eq!(sha256_file(&exe), sha, "executable untouched");
}

/// (4) Wrong room code: clear German error, exit code != 0.
#[test]
fn wrong_room_code_is_a_clear_error() {
    let host_fx = Fixture::new(V_NEW);
    let (host, port) = start_host(&host_fx, "Hosti", "richtig", &["--no-save"]);
    let fx = Fixture::new(V_NEW);
    let mut client = start_client(&fx, "Falschi", "falsch", port, &[]);
    let code = client.wait_exit();
    assert_ne!(code, 0);
    assert!(client.output().contains("Wrong room code"), "{}", client.output());
    assert!(!client.output().contains("Joined"));
    host.wait_line("refused");
    assert_eq!(host.count(" joined (player"), 0);

    // No code at all (and nobody to ask) is an error as well.
    let addr = format!("127.0.0.1:{port}");
    let mut no_code = Proc::spawn("client ohne code", &fx, &["join", &addr, "--name", "X"]);
    assert_ne!(no_code.wait_exit(), 0);
    assert!(no_code.output().contains("asks for a room code"), "{}", no_code.output());

    // A public address is refused without connecting.
    let mut public = Proc::spawn("client public", &fx, &["join", "8.8.8.8", "--name", "X", "--code", "c"]);
    assert_ne!(public.wait_exit(), 0);
    assert!(public.output().contains("is not a private address"), "{}", public.output());

    // Nobody listening.
    let mut nobody = Proc::spawn("client nobody", &fx, &["join", "127.0.0.1:1", "--name", "X", "--code", "c"]);
    assert_ne!(nobody.wait_exit(), 0);
    assert!(nobody.output().contains("cannot be reached"), "{}", nobody.output());
}

/// (5) `doctor --fix --yes` repairs a broken installation; `restore-mods` undoes the mod move.
#[test]
fn doctor_repairs_a_broken_fixture() {
    let fx = Fixture::new(V_NEW);
    write(&fx.user_dir.join("Options.ini"), OPTIONS_BROKEN);
    std::fs::remove_file(fx.mods().join("Resource.cfg")).unwrap();
    // Dummy stand-ins named like the other multiplayer mod (detected by name only).
    write(&fx.mods().join("S4MP_release.ts4script"), b"dummy");
    write(&fx.mods().join("S4MP_native").join("x.bin"), b"dummy");
    write(&fx.mods().join("s4mpconfig"), b"dummy");
    write(&fx.mods().join("Andere").join("frisur.package"), b"bleibt");

    // Report only: nothing changes, exit code 1.
    let mut report = Proc::spawn("doctor", &fx, &["doctor"]);
    assert_eq!(report.wait_exit(), 1, "{}", report.output());
    let out = report.output();
    for needle in ["Script mods are switched off", "switched off completely", "Resource.cfg", "The Sims4Friends mod is not installed", "Another multiplayer mod", "Can be fixed"] {
        assert!(out.contains(needle), "missing {needle:?} in:\n{out}");
    }
    assert_eq!(std::fs::read(fx.user_dir.join("Options.ini")).unwrap(), OPTIONS_BROKEN);
    assert!(fx.mods().join("S4MP_release.ts4script").is_file());
    assert!(!fx.mods().join("Sims4Friends").exists());

    // Fix everything.
    let mut fix = Proc::spawn("doctor --fix", &fx, &["doctor", "--fix", "--yes"]);
    assert_eq!(fix.wait_exit(), 0, "{}", fix.output());
    assert!(fix.output().contains("ready for Sims4Friends"), "{}", fix.output());
    let options = std::fs::read_to_string(fx.user_dir.join("Options.ini")).unwrap();
    assert!(options.contains("scriptmodsenabled = 1") && options.contains("modsdisabled = 0"), "{options}");
    assert!(options.contains("language = de-DE"));
    let backups: Vec<_> = std::fs::read_dir(&fx.user_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("Options.ini.sims4friends-"))
        .collect();
    assert!(!backups.is_empty(), "Options.ini backup written");
    assert_eq!(std::fs::read(backups[0].path()).unwrap(), OPTIONS_BROKEN);
    assert!(fx.mods().join("Resource.cfg").is_file());
    assert!(fx.mods().join("Sims4Friends").join("sims4friends.ts4script").is_file());
    assert!(fx.mods().join("Sims4Friends").join("sims4friends.json").is_file());
    for gone in ["S4MP_release.ts4script", "S4MP_native", "s4mpconfig"] {
        assert!(!fx.mods().join(gone).exists(), "{gone} moved away");
    }
    assert!(fx.user_dir.join("Sims4Friends_disabled").is_dir());
    assert_eq!(std::fs::read(fx.mods().join("Andere").join("frisur.package")).unwrap(), b"bleibt");

    // A second run finds nothing to do.
    let mut again = Proc::spawn("doctor again", &fx, &["doctor"]);
    assert_eq!(again.wait_exit(), 0, "{}", again.output());

    // Undo the move.
    let mut restore = Proc::spawn("restore-mods", &fx, &["restore-mods"]);
    assert_eq!(restore.wait_exit(), 0, "{}", restore.output());
    assert_eq!(std::fs::read(fx.mods().join("S4MP_release.ts4script")).unwrap(), b"dummy");
    assert_eq!(std::fs::read(fx.mods().join("S4MP_native").join("x.bin")).unwrap(), b"dummy");
    assert!(fx.mods().join("s4mpconfig").is_file());

    // Mod install / uninstall round trip.
    let mut un = Proc::spawn("uninstall-mod", &fx, &["uninstall-mod"]);
    assert_eq!(un.wait_exit(), 0, "{}", un.output());
    assert!(!fx.mods().join("Sims4Friends").join("sims4friends.ts4script").exists());
    let mut inst = Proc::spawn("install-mod", &fx, &["install-mod"]);
    assert_eq!(inst.wait_exit(), 0, "{}", inst.output());
    assert!(fx.mods().join("Sims4Friends").join("sims4friends.ts4script").is_file());
}

/// A missing Mods folder is created by the host flow itself (safe fix), and
/// the embedded mod archive has the expected layout.
#[test]
fn host_creates_missing_mods_folder_and_installs_the_mod() {
    let fx = Fixture::new(V_NEW);
    std::fs::remove_dir_all(fx.mods()).unwrap();
    write(&fx.user_dir.join("Options.ini"), OPTIONS_BROKEN);
    let (mut host, _port) = start_host(&fx, "Hosti", "code", &[]);
    assert!(host.output().contains("No save was found"), "{}", host.output());
    let script = std::fs::read(fx.mods().join("Sims4Friends").join("sims4friends.ts4script")).unwrap();
    assert!(fx.mods().join("Resource.cfg").is_file());
    assert!(std::fs::read_to_string(fx.user_dir.join("Options.ini")).unwrap().contains("scriptmodsenabled = 1"));
    let cfg = fx.mod_config().expect("sims4friends.json");
    assert_ne!(cfg.ipc_port, 0);
    assert_eq!(cfg.token.len(), 64);
    // Stored zip: the entry names are visible in the raw bytes.
    let has = |name: &str| script.windows(name.len()).any(|w| w == name.as_bytes());
    assert!(script.starts_with(b"PK"));
    for name in ["sims4friends_mod/__init__.py", "sims4friends_mod/_autoload.pyc", "sims4friends_mod/runtime.py"] {
        assert!(has(name), "{name} in archive");
    }
    assert!(!has("__pycache__"));
    assert_eq!(host.stop(), 0, "{}", host.output());
    assert!(host.output().contains("Ended."));
}

/// Mod comparison and opt-in copying: missing and different files come from
/// the host, local files are never deleted, unsafe names are never written.
#[test]
fn mod_lists_are_compared_and_synced_on_request() {
    let host_fx = Fixture::new(V_NEW);
    let big = noise(400_000, 3);
    write(&host_fx.mods().join("Kleidung").join("kleid.package"), &big);
    write(&host_fx.mods().join("skript.ts4script"), b"host skript");
    write(&host_fx.mods().join("gleich.package"), b"gleich");
    write(&host_fx.mods().join("anders.package"), b"version des hosts");
    write(&host_fx.mods().join("notiz.txt"), b"ignored");
    write(&host_fx.mods().join("S4MP_release.ts4script"), b"dummy, never served");
    let (host, port) = start_host(&host_fx, "Hosti", "code", &["--no-save"]);
    assert!(host.output().contains("Another multiplayer mod"), "{}", host.output());

    // Without --sync-mods: only a report.
    let plain_fx = Fixture::new(V_NEW);
    write(&plain_fx.mods().join("gleich.package"), b"gleich");
    let mut plain = start_client(&plain_fx, "Nurlesen", "code", port, &[]);
    plain.wait_line("Missing here (3)");
    plain.wait_line("--sync-mods");
    assert!(!plain_fx.mods().join("skript.ts4script").exists());
    assert_eq!(plain.stop(), 0);

    // With --sync-mods.
    let fx = Fixture::new(V_NEW);
    write(&fx.mods().join("gleich.package"), b"gleich");
    write(&fx.mods().join("anders.package"), b"meine version");
    write(&fx.mods().join("meins.package"), b"only mine");
    let mut client = start_client(&fx, "Sync", "code", port, &["--sync-mods"]);
    client.wait_line("Other content than at the host (1)");
    client.wait_line("Only here (1)");
    client.wait_line("3 file(s) copied from the host, 0 skipped");
    assert_eq!(std::fs::read(fx.mods().join("Kleidung").join("kleid.package")).unwrap(), big);
    assert_eq!(std::fs::read(fx.mods().join("skript.ts4script")).unwrap(), b"host skript");
    assert_eq!(std::fs::read(fx.mods().join("anders.package")).unwrap(), b"version des hosts");
    assert_eq!(std::fs::read(fx.mods().join("meins.package")).unwrap(), b"only mine");
    assert!(!fx.mods().join("notiz.txt").exists());
    assert!(!fx.mods().join("S4MP_release.ts4script").exists());
    // The replaced file was kept.
    let backup_root = fx.user_dir.join("Sims4Friends_Mod-Backups");
    let stamp = std::fs::read_dir(&backup_root).unwrap().flatten().next().expect("backup folder").path();
    assert_eq!(std::fs::read(stamp.join("anders.package")).unwrap(), b"meine version");
    // No temp files left in Mods.
    let leftovers: Vec<_> = std::fs::read_dir(fx.mods())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".sims4friends-new") || n.ends_with(".part"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert_eq!(client.stop(), 0);
}

/// The sandbox refuses to run without both folder overrides, so a test can
/// never end up in the real Sims folders by accident.
#[test]
fn sandbox_requires_folder_overrides() {
    let mut p = Proc::spawn_exe(Path::new(EXE), "no overrides", None, &["doctor"]);
    assert_eq!(p.wait_exit(), 1);
    assert!(p.output().contains("--game-dir and --user-dir"), "{}", p.output());
}

fn guided(fx: &Fixture, answers: &str) -> (i32, String) {
    use std::io::Write;
    let mut child = std::process::Command::new(EXE)
        .env("SIMS4FRIENDS_TEST_SANDBOX", "1")
        .env("SIMS4FRIENDS_LANG", "en")
        .env("SIMS4FRIENDS_CONFIG", fx.root().join("sims4friends-settings.json"))
        .arg("--game-dir")
        .arg(&fx.game_dir)
        .arg("--user-dir")
        .arg(&fx.user_dir)
        .args(["--ipc-port", "0"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(answers.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap_or(-1), text)
}

/// The guided mode with piped answers: asks, checks answers, remembers them.
#[test]
fn guided_mode_asks_and_remembers() {
    let fx = Fixture::new(V_NEW);
    // Doctor branch: a wrong answer, then 3, then "n" (report only).
    let (code, text) = guided(&fx, "nonsense\n3\nn\n");
    assert!(text.contains("What would you like to do?"), "{text}");
    assert!(text.contains("Please type 1, 2 or 3."), "{text}");
    assert!(text.contains("Game version:"), "{text}");
    assert!(text.contains("The Sims4Friends mod is not installed"), "{text}");
    assert_eq!(code, 1, "{text}");
    assert!(!fx.mods().join("Sims4Friends").exists(), "report only");

    // Join branch: name, a bad address, an address where nobody listens, no mod sync.
    let (code, text) = guided(&fx, "2\nGretel\nno address !\n127.0.0.1:1\nn\n");
    assert!(text.contains("That is not a valid address"), "{text}");
    assert!(text.contains("joining as “Gretel” at 127.0.0.1:1"), "{text}");
    assert!(text.contains("cannot be reached"), "{text}");
    assert_eq!(code, 1, "{text}");
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fx.root().join("sims4friends-settings.json")).unwrap()).unwrap();
    assert_eq!(settings["mode"], "join");
    assert_eq!(settings["name"], "Gretel");
    assert_eq!(settings["join_addr"], "127.0.0.1:1");

    // Next time the remembered answers are the defaults: only empty lines are needed.
    let (code, text) = guided(&fx, "\n\n\n\n");
    assert!(text.contains("Choice (1/2/3) [2]"), "{text}");
    assert!(text.contains("Your name [Gretel]"), "{text}");
    assert!(text.contains("joining as “Gretel” at 127.0.0.1:1"), "{text}");
    assert_eq!(code, 1, "{text}");
}

/// Command line mistakes are explained in the player's language with exit code 2.
#[test]
fn command_line_mistakes_are_explained() {
    for (args, needle) in [
        (&["join"][..], "Something is missing"),
        (&["dance"][..], "Unknown command “dance”"),
        (&["host", "--nonsense"][..], "Unknown option “--nonsense”"),
        (&["host", "--port", "abc"][..], "Invalid value “abc”"),
        (&["host", "--save", "x", "--no-save"][..], "cannot be combined"),
    ] {
        let out = std::process::Command::new(EXE).env("SIMS4FRIENDS_TEST_SANDBOX", "1").env("SIMS4FRIENDS_LANG", "en").args(args).output().unwrap();
        let text = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {text}");
        assert!(text.contains(needle) && text.contains("Help: sims4friends --help"), "{args:?}: {text}");
    }
    let out = std::process::Command::new(EXE).env("SIMS4FRIENDS_LANG", "en").arg("--help").output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Commands:"));
}

/// The same launcher speaks German when asked to: the report of the doctor,
/// with texts of the launcher and of the checks.
#[test]
fn doctor_reports_in_german_when_asked() {
    let fx = Fixture::new(V_NEW);
    write(&fx.user_dir.join("Options.ini"), OPTIONS_BROKEN);
    let mut report = Proc::spawn_in("de", Path::new(EXE), "doctor de", Some(&fx), &["doctor"]);
    assert_eq!(report.wait_exit(), 1, "{}", report.output());
    let out = report.output();
    for needle in ["Spielversion:", "Skript-Mods sind in den Spieloptionen ausgeschaltet", "Korrektur möglich", "Ergebnis: "] {
        assert!(out.contains(needle), "missing {needle:?} in:\n{out}");
    }
    assert!(!out.contains("Game version:"), "{out}");
}

/// A German host and an English player: what one sends about itself reaches
/// the other in its own language.
#[test]
fn lobby_details_arrive_in_the_language_of_each_side() {
    let host_fx = Fixture::new(V_NEW);
    let args = ["host", "--name", "Hosti", "--code", "code", "--port", "0", "--bind", "127.0.0.1", "--no-discovery", "--no-save"];
    let mut host = Proc::spawn_in("de", Path::new(EXE), "host de", Some(&host_fx), &args);
    host.wait_line("Bereit.");
    let port = host_port(&host);
    let fx = Fixture::new(V_NEW);
    let mut anna = start_client(&fx, "Anna", "code", port, &[]);
    anna.wait_line("Joined as player 1");
    // Neither side has heard from its game yet: both packs are guesses.
    let settings = |f: &Fixture| std::fs::read_to_string(f.mods().join("Sims4Friends").join("sims4friends.json")).unwrap().replace(' ', "");
    assert!(settings(&host_fx).contains("\"language\":\"de\"") && settings(&fx).contains("\"language\":\"en\""));
    host.wait_all(&["  Anna  ", "bereit – Packs nur aus den Ordnern geschätzt"]);
    anna.wait_all(&["Hosti (host)", "ready – Packs only guessed from the folders"]);
    // The German command works for the German host, and the English player
    // reads the locked lobby in English.
    host.send_line("sperren");
    host.wait_line("Die Lobby ist gesperrt:");
    anna.wait_line("Lobby (locked)");
    assert_eq!(anna.stop(), 0, "{}", anna.output());
    assert_eq!(host.stop(), 0, "{}", host.output());
    assert!(host.output().contains("Beendet."), "{}", host.output());
}

/// The host goes away and comes back on the same port: the client reconnects
/// by itself and does not import the save a second time.
#[test]
fn client_reconnects_when_the_host_returns() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let port_text = port.to_string();
    let host_args = ["host", "--name", "Hosti", "--code", "code", "--bind", "127.0.0.1", "--no-discovery", "--port", port_text.as_str()];
    let host_fx = Fixture::new(V_NEW);
    write(&host_fx.saves().join("Slot_0000000a.save"), &noise(50_000, 11));
    let mut host = Proc::spawn("host 1", &host_fx, &host_args);
    host.wait_line("Ready.");

    let fx = Fixture::new(V_NEW);
    let mut client = start_client(&fx, "Treu", "code", port, &[]);
    client.wait_line("Joined as player 1");
    client.wait_line("Save taken over: Slot_5a000000.save");
    let mut m = FakeMod::connect(&fx);
    m.wait_session(|s| s.role == Role::Client && s.peers.len() == 2);

    host.kill();
    client.wait_line("The connection to the host was ended");
    m.wait_session(|s| s.role == Role::Idle);

    let host2 = Proc::spawn("host 2", &host_fx, &host_args);
    host2.wait_line("Ready.");
    client.wait_nth("Joined as player 1", 2);
    client.wait_line("The host's save is unchanged: going on with Slot_5a000000.save");
    host2.wait_line("Treu joined");
    // The mod link survived and gets the new session.
    m.wait_session(|s| s.role == Role::Client && s.peers.len() == 2 && s.save_slot == "Slot_5a000000");
    assert_eq!(client.count("Save taken over"), 1);
    let imported = std::fs::read_dir(fx.saves()).unwrap().count();
    assert_eq!(imported, 1, "exactly one imported save");
    assert_eq!(client.stop(), 0, "{}", client.output());
}

/// The host saved between two connects: the client's earlier, untouched copy
/// is replaced in the same slot instead of one more slot being filled.
#[test]
fn reconnect_after_a_host_save_reuses_the_imported_slot() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let port_text = port.to_string();
    let host_args = ["host", "--name", "Hosti", "--code", "code", "--bind", "127.0.0.1", "--no-discovery", "--port", port_text.as_str()];
    let host_fx = Fixture::new(V_NEW);
    write(&host_fx.saves().join("Slot_0000000a.save"), &noise(50_000, 11));
    let mut host = Proc::spawn("host 1", &host_fx, &host_args);
    host.wait_line("Ready.");

    let fx = Fixture::new(V_NEW);
    write(&fx.saves().join("Slot_00000001.save"), b"my own save");
    let mut client = start_client(&fx, "Treu", "code", port, &[]);
    client.wait_line("Save taken over: Slot_5a000000.save");
    host.kill();
    client.wait_line("The connection to the host was ended");

    // The host's game saved in the meantime.
    let newer = noise(60_000, 12);
    write(&host_fx.saves().join("Slot_0000000a.save"), &newer);
    let host2 = Proc::spawn("host 2", &host_fx, &host_args);
    host2.wait_line("Ready.");
    client.wait_line("Save updated: Slot_5a000000.save");
    assert_eq!(std::fs::read(fx.saves().join("Slot_5a000000.save")).unwrap(), newer);
    assert_eq!(std::fs::read(fx.saves().join("Slot_00000001.save")).unwrap(), b"my own save");
    let mut names: Vec<String> =
        std::fs::read_dir(fx.saves()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, vec!["Slot_00000001.save", "Slot_5a000000.save"], "no further slot was filled");
    assert_eq!(client.count("Save taken over"), 1);
    assert_eq!(client.stop(), 0, "{}", client.output());
}

/// Nothing in the Mods folder is replaced while the game runs; the copying
/// starts by itself once the game is closed.
#[test]
fn mod_sync_waits_until_the_game_is_closed() {
    let host_fx = Fixture::new(V_NEW);
    write(&host_fx.mods().join("anders.package"), b"version des hosts");
    write(&host_fx.mods().join("neu.package"), b"neu vom host");
    let (_host, port) = start_host(&host_fx, "Hosti", "code", &["--no-save"]);

    let fx = Fixture::new(V_NEW);
    write(&fx.mods().join("anders.package"), b"meine version");
    // Left behind by an interrupted earlier run.
    write(&fx.mods().join("alt.package.sims4friends-new"), b"half a download");
    // First connect installs the Sims4Friends mod with the game closed.
    let mut first = start_client(&fx, "Sync", "code", port, &[]);
    first.wait_line("Other content than at the host (1)");
    assert_eq!(first.stop(), 0);

    write(&fx.game_running_flag(), b"1");
    let mut client = start_client(&fx, "Sync", "code", port, &["--sync-mods"]);
    client.wait_line("Mods: The Sims 4 is running. The 2 file(s) from the host are copied only once the game is closed");
    client.wait_line("Joined as player");
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(std::fs::read(fx.mods().join("anders.package")).unwrap(), b"meine version");
    assert!(!fx.mods().join("neu.package").exists());
    assert_eq!(client.count("copied from the host"), 0, "{}", client.output());

    std::fs::remove_file(fx.game_running_flag()).unwrap();
    client.wait_line("2 file(s) copied from the host, 0 skipped");
    client.wait_line("Replaced files are kept as a backup in");
    assert_eq!(std::fs::read(fx.mods().join("anders.package")).unwrap(), b"version des hosts");
    assert_eq!(std::fs::read(fx.mods().join("neu.package")).unwrap(), b"neu vom host");
    assert!(!fx.mods().join("alt.package.sims4friends-new").exists(), "stale download removed");
    assert!(!client.output().contains("could not be compared"), "{}", client.output());
    assert_eq!(client.stop(), 0);
}

/// `Options.ini` is not rewritten under a running game (the game would
/// overwrite it on exit, and every start would add another backup file).
#[test]
fn options_are_left_alone_while_the_game_runs() {
    let fx = Fixture::new(V_NEW);
    write(&fx.user_dir.join("Options.ini"), OPTIONS_BROKEN);
    write(&fx.game_running_flag(), b"1");
    let mut fix = Proc::spawn("doctor --fix", &fx, &["doctor", "--fix", "--yes"]);
    assert_ne!(fix.wait_exit(), 0, "{}", fix.output());
    let out = fix.output();
    assert!(out.contains("Not changed while The Sims 4 is running"), "{out}");
    assert!(!out.contains("ready for Sims4Friends"), "{out}");
    assert_eq!(std::fs::read(fx.user_dir.join("Options.ini")).unwrap(), OPTIONS_BROKEN);
    let backups =
        std::fs::read_dir(&fx.user_dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".sims4friends-")).count();
    assert_eq!(backups, 0, "no backup files pile up");

    // With the game closed the same command repairs it.
    std::fs::remove_file(fx.game_running_flag()).unwrap();
    let mut fix = Proc::spawn("doctor --fix", &fx, &["doctor", "--fix", "--yes"]);
    assert_eq!(fix.wait_exit(), 0, "{}", fix.output());
    assert!(fix.output().contains("Fixed"), "{}", fix.output());
}

/// A pending store update is only *asked for* by the doctor, and says so.
#[test]
fn doctor_does_not_call_a_requested_update_fixed() {
    let fx = Fixture::new(V_NEW);
    let acf = fx.root().join("SteamLibrary").join("steamapps").join("appmanifest_1222670.acf");
    let pending = std::fs::read_to_string(&acf).unwrap().replace("\"StateFlags\"\t\t\"4\"", "\"StateFlags\"\t\t\"6\"");
    write(&acf, pending.as_bytes());
    let mut fix = Proc::spawn("doctor --fix", &fx, &["doctor", "--fix", "--yes"]);
    fix.wait_exit();
    let out = fix.output();
    if out.contains("steam://") {
        assert!(out.contains("Started (not done yet): "), "{out}");
        assert!(!out.contains("Fixed: Steam"), "{out}");
    } else {
        panic!("the fixture did not produce a pending-update finding:\n{out}");
    }
}


fn codes(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn in_world(packs: &[&str]) -> sims4friends_proto::ModState {
    sims4friends_proto::ModState { in_world: true, slot_name: "Gemeinsam".into(), packs: Some(codes(packs)), loading: None, ..Default::default() }
}

/// The program of a logged game start is the fixture's stand-in Steam client.
fn assert_started_through_steam(fx: &Fixture, launch: &[String], extra: &[&str]) {
    let program = std::path::Path::new(&launch[0]);
    assert_eq!(program.canonicalize().unwrap(), fx.steam_exe().canonicalize().unwrap(), "{launch:?}");
    let mut want = vec!["-applaunch".to_string(), "1222670".to_string()];
    want.extend(codes(extra));
    assert_eq!(&launch[1..], &want[..]);
}

/// The whole round: host and two clients meet in the lobby, the host locks by
/// itself once both are ready and starts; every launcher starts the game with
/// exactly the packs nobody else lacks switched off (after backing up the
/// save), and the host's mod waits until everybody is in the world.
#[test]
fn lobby_locks_and_starts_everybody_with_the_common_packs() {
    let host_fx = Fixture::new(V_NEW);
    host_fx.add_packs(&["EP01", "GP02", "SP03"]);
    let save = noise(80_000, 21);
    let shared = host_fx.saves().join("Slot_00000002.save");
    write(&shared, &save);
    // The host played something else since: the game would go on with that.
    let other = host_fx.saves().join("Slot_00000003.save");
    write(&other, b"newer");
    let date = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
    std::fs::OpenOptions::new().write(true).open(&shared).unwrap().set_modified(date(&other) - std::time::Duration::from_secs(90)).unwrap();
    let (host, port) =
        start_host(&host_fx, "Hosti", "code", &["--auto-lock", "2", "--auto-start", "--save", "Slot_00000002"]);
    host.wait_all(&["Hosti (host, you)", "ready – Packs only guessed from the folders", "Save: yes"]);
    let mut host_mod = FakeMod::connect(&host_fx);
    host_mod.wait_session(|s| s.role == Role::Host && !s.locked && s.expected.is_empty());

    let anna_fx = Fixture::new(V_NEW);
    anna_fx.add_packs(&["EP01", "GP02"]);
    let anna = start_client(&anna_fx, "Anna", "code", port, &[]);
    anna.wait_line("Save taken over: Slot_5a000000.save");
    host.wait_all(&["  Anna  ", "ready", "Save: yes"]);
    anna.wait_line("Lobby (open) · save Slot_00000002 · 2 packs for everybody");
    assert_eq!(host.count("the lobby is being locked"), 0, "one of two is not enough:\n{}", host.output());

    let ben_fx = Fixture::new(V_NEW);
    ben_fx.add_packs(&["EP01", "FP01", "GP02", "SP03"]);
    let ben = start_client(&ben_fx, "Ben", "code", port, &[]);
    host.wait_line("2 players are ready – the lobby is being locked (--auto-lock).");
    host.wait_line("Lobby (locked) · save Slot_00000002 · 2 packs for everybody");
    host_mod.wait_session(|s| s.locked && s.expected == vec![1, 2]);

    // Everybody starts; the plan keeps EP01 and GP02.
    host.wait_line("Start! All players get the start signal now.");
    host.wait_line("The Sims 4 is being started through Steam. These packs stay off: SP03.");
    host.wait_line("Steam may ask about the launch options: click “Continue” there.");
    host.wait_line("click “Resume Game”, that opens your household directly: Slot_00000002.save");
    anna.wait_line("The host starts the game.");
    anna.wait_line("The Sims 4 is being started through Steam.");
    anna.wait_line("click “Resume Game”, that opens your household directly: Slot_5a000000.save");
    ben.wait_line("For this round 2 pack(s) stay off for you that not everybody has: FP01, SP03.");
    ben.wait_line("The Sims 4 is being started through Steam. These packs stay off: FP01, SP03.");
    ben.wait_line("click “Resume Game”, that opens your household directly: Slot_5a000000.save");

    let launches = host_fx.launches();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert_started_through_steam(&host_fx, &launches[0], &["-disablepacks:SP03"]);
    assert!(date(&shared) > date(&other), "the game goes on with the shared save");
    let launches = anna_fx.launches();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert_started_through_steam(&anna_fx, &launches[0], &[]);
    let launches = ben_fx.launches();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert_started_through_steam(&ben_fx, &launches[0], &["-disablepacks:FP01,SP03"]);

    // A backup of the shared save exists wherever packs are switched off, and only there.
    let backups = host_fx.save_backups();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert!(backups[0].file_name().unwrap().to_string_lossy().starts_with("Slot_00000002.save.sims4friends-"));
    assert_eq!(std::fs::read(&backups[0]).unwrap(), save);
    let backups = ben_fx.save_backups();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert!(backups[0].file_name().unwrap().to_string_lossy().starts_with("Slot_5a000000.save.sims4friends-"));
    assert_eq!(std::fs::read(&backups[0]).unwrap(), save);
    assert!(anna_fx.save_backups().is_empty());

    // In the game: the host's mod waits until both clients are in the world.
    host.wait_all(&["  Anna  ", "starting the game"]);
    let anna_mod = FakeMod::connect(&anna_fx);
    anna.wait_line("The mod in the game is connected");
    host.wait_all(&["  Anna  ", "not in the household yet"]);
    anna_mod.send_state(&in_world(&["EP01", "GP02"]));
    host_mod.wait_session(|s| s.locked && s.expected == vec![2]);
    let ben_mod = FakeMod::connect(&ben_fx);
    // Started without FP01 and SP03, Ben's game reports only the rest.
    let failed_mods = codes(&["old.ts4script"]);
    ben_mod.send_state(&sims4friends_proto::ModState { failed_mods, ..in_world(&["EP01", "GP02"]) });
    host_mod.wait_session(|s| s.locked && s.expected.is_empty());
    host.wait_all(&["  Ben  ", "playing", "1 mod did not load"]);
    ben.wait_line("Mods the game could not load: old.ts4script");
    host_mod.send_state(&sims4friends_proto::ModState { failed_mods: codes(&["a.ts4script", "b.ts4script"]), ..in_world(&["EP01", "GP02"]) });
    anna.wait_all(&["  Hosti (host)  ", "2 mods did not load"]);
    // Ben still owns what was only switched off for this start, but FP01 and
    // SP03 were never confirmed by his game.
    let cache = ben_fx.pack_cache().expect("pack cache");
    assert_eq!(cache["packs"], serde_json::json!(["EP01", "GP02"]));
    assert_eq!(cache["guessed"], serde_json::json!(["FP01", "SP03"]));
    host.wait_all(&["  Ben  ", "playing", "Packs: 2 stay off (FP01, SP03)"]);
}

/// "speichern" offers the host's newer save; a client fetches it while
/// connected, replaces its own earlier copy (or, under a running game, takes
/// a new slot) and is told to reload.
#[test]
fn a_newer_save_reaches_the_clients_while_playing() {
    let host_fx = Fixture::new(V_NEW);
    write(&host_fx.saves().join("Slot_00000002.save"), &noise(60_000, 31));
    let (mut host, port) = start_host(&host_fx, "Hosti", "code", &[]);
    let fx = Fixture::new(V_NEW);
    let client = start_client(&fx, "Treu", "code", port, &[]);
    client.wait_line("Save taken over: Slot_5a000000.save");
    let mut m = FakeMod::connect(&fx);
    client.wait_line("The mod in the game is connected");
    m.send_state(&in_world(&[]));
    host.wait_all(&["  Treu  ", "playing", "Save: yes"]);

    host.send_line("save");
    host.wait_line("The save is unchanged; there is nothing new to hand out.");

    // The host's game saved.
    let second = noise(70_000, 32);
    write(&host_fx.saves().join("Slot_00000002.save"), &second);
    let before = host.mark();
    host.send_line("save");
    host.wait_line("New state of the save Slot_00000002");
    host.wait_all_from(before, &["  Treu  ", "Save: no"]);
    let offered = host.mark();
    client.wait_line("The host offers a newer save; fetching it.");
    client.wait_line("Save updated: Slot_5a000000.save");
    client.wait_line("The host saved anew. Please go to the main menu without saving and load the save Slot_5a000000.save again.");
    assert_eq!(std::fs::read(fx.saves().join("Slot_5a000000.save")).unwrap(), second);
    host.wait_all_from(offered, &["  Treu  ", "playing", "Save: yes"]);

    // Under a running game nothing in the saves folder is replaced: a new slot.
    write(&fx.game_running_flag(), b"1");
    let third = noise(75_000, 33);
    write(&host_fx.saves().join("Slot_00000002.save"), &third);
    host.send_line("save");
    host.wait_nth("New state of the save Slot_00000002", 2);
    client.wait_line("load the save Slot_5a000001.save again");
    assert_eq!(std::fs::read(fx.saves().join("Slot_5a000001.save")).unwrap(), third);
    assert_eq!(std::fs::read(fx.saves().join("Slot_5a000000.save")).unwrap(), second);
    m.wait_session(|s| s.role == Role::Client && s.save_slot == "Slot_5a000001");

    host.send_line("nonsense");
    host.wait_line("Unknown command “nonsense”.");
    host.wait_line("  save        hand out the current state of the save to everybody again");
    assert_eq!(host.stop(), 0, "{}", host.output());
}

/// Somebody closes the game in the middle of the round: nothing restarts
/// alone; once every game is closed, the newest save goes out, the round ends
/// and the host's next start starts everybody with it.
#[test]
fn closing_the_game_mid_round_loads_everybody_anew() {
    let host_fx = Fixture::new(V_NEW);
    let shared = host_fx.saves().join("Slot_00000002.save");
    write(&shared, &noise(60_000, 41));
    let (mut host, port) = start_host(&host_fx, "Hosti", "code", &["--auto-lock", "1", "--auto-start", "--save", "Slot_00000002"]);
    let mut host_mod = FakeMod::connect(&host_fx);
    let anna_fx = Fixture::new(V_NEW);
    let mut anna = start_client(&anna_fx, "Anna", "code", port, &[]);
    host.wait_line("Start! All players get the start signal now.");
    anna.wait_line("The host starts the game.");
    // Before anybody is in the world, no game counts as closed.
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(host.count("left the round. Loading anew"), 0, "{}", host.output());
    host_mod.send_state(&in_world(&[]));
    let anna_mod = FakeMod::connect(&anna_fx);
    anna.wait_line("The mod in the game is connected");
    anna_mod.send_state(&in_world(&[]));
    host_mod.wait_session(|s| s.locked && s.expected.is_empty());

    // Anna closes her game: everybody is told, she cannot restart alone.
    drop(anna_mod);
    host.wait_line("Anna left the round. Loading anew: please save in the game and close it.");
    assert!(host_mod.notices(std::time::Duration::from_secs(2)).iter().any(|n| n.starts_with("Anna left the round.")));
    anna.wait_line("Host: Anna left the round. To load anew together");
    anna.send_line("nochmal");
    anna.wait_line("In the middle of the round a restart loads the old state.");

    // The host saves and closes his game: the save goes out, the round ends.
    let newer = noise(70_000, 42);
    write(&shared, &newer);
    drop(host_mod);
    host.wait_line("Loading anew: the game is closed for everybody, reading in the save");
    anna.wait_line("Save updated: Slot_5a000000.save");
    host.wait_line("The game is closed for everybody and the newest save is handed out. Type “start” to go on.");
    anna.wait_line("The host starts again in a moment.");
    // Between two rounds she is ready, not "Game not running", and cannot start before the host.
    let between = host.mark();
    host.send_line("lobby");
    host.wait_all_from(between, &["  Anna  ", "ready"]);
    let between = host.mark();
    anna.send_line("again");
    std::thread::sleep(std::time::Duration::from_secs(2));
    host.send_line("lobby");
    host.wait_all_from(between, &["  Anna  ", "ready"]);
    assert_eq!(std::fs::read(anna_fx.saves().join("Slot_5a000000.save")).unwrap(), newer);
    assert_eq!(host_fx.launches().len(), 1, "nothing starts by itself: {}", host.output());
    assert_eq!(anna_fx.launches().len(), 1, "{}", anna.output());

    // The host starts again; Anna's game is still closing: her start waits.
    write(&anna_fx.game_running_flag(), b"1");
    host.send_line("start");
    host.wait_nth("Start! All players get the start signal now.", 2);
    anna.wait_nth("The host starts the game.", 2);
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(anna_fx.launches().len(), 1, "{}", anna.output());
    std::fs::remove_file(anna_fx.game_running_flag()).unwrap();
    anna.wait_nth("The Sims 4 is being started through Steam.", 2);
    assert_eq!(anna.count("Please go to the main menu without saving"), 0, "{}", anna.output());
    assert_eq!(anna.count("started already"), 0, "{}", anna.output());
    assert_eq!(host_fx.launches().len(), 2, "{}", host.output());
    assert_eq!(anna_fx.launches().len(), 2, "{}", anna.output());
}

/// A player loses the connection in the middle of the round: it does not get
/// back into the running world; everybody loads anew, as when a game is closed.
#[test]
fn a_lost_connection_mid_round_loads_everybody_anew() {
    let host_fx = Fixture::new(V_NEW);
    let shared = host_fx.saves().join("Slot_00000002.save");
    write(&shared, &noise(60_000, 43));
    let (mut host, port) = start_host(&host_fx, "Hosti", "code", &["--auto-lock", "1", "--auto-start", "--save", "Slot_00000002"]);
    let mut host_mod = FakeMod::connect(&host_fx);
    let px = Proxy::new(port);
    let anna_fx = Fixture::new(V_NEW);
    let mut anna = start_client(&anna_fx, "Anna", "code", px.port, &[]);
    host.wait_line("Start! All players get the start signal now.");
    anna.wait_line("The host starts the game.");
    host_mod.send_state(&in_world(&[]));
    let anna_mod = FakeMod::connect(&anna_fx);
    anna.wait_line("The mod in the game is connected");
    anna_mod.send_state(&in_world(&[]));
    host_mod.wait_session(|s| s.locked && s.expected.is_empty());

    px.cut();
    host.wait_line("Anna left the round. Loading anew: please save in the game and close it.");
    // Back while the round still runs: refused, her launcher keeps trying.
    px.restore();
    anna.wait_line("The connection was lost during the round. Please close the game without saving");
    drop(anna_mod);
    let newer = noise(70_000, 44);
    write(&shared, &newer);
    drop(host_mod);
    host.wait_line("The game is closed for everybody and the newest save is handed out. Type “start” to go on.");

    // Once the round is over she gets in, with the newest save.
    anna.wait_line("Save updated: Slot_5a000000.save");
    assert_eq!(std::fs::read(anna_fx.saves().join("Slot_5a000000.save")).unwrap(), newer);
    assert_eq!(anna.stop(), 0, "{}", anna.output());
    assert_eq!(host.stop(), 0, "{}", host.output());
}

/// A player loses the connection while still loading: its world is not out of
/// step, so the host's game stays paused for it and nobody loads anew.
#[test]
fn a_connection_lost_while_loading_is_waited_for() {
    let host_fx = Fixture::new(V_NEW);
    write(&host_fx.saves().join("Slot_00000002.save"), &noise(60_000, 46));
    let (mut host, port) = start_host(&host_fx, "Hosti", "code", &["--auto-lock", "1", "--auto-start", "--save", "Slot_00000002"]);
    let mut host_mod = FakeMod::connect(&host_fx);
    let px = Proxy::new(port);
    let anna_fx = Fixture::new(V_NEW);
    let mut anna = start_client(&anna_fx, "Anna", "code", px.port, &[]);
    anna.wait_line("The host starts the game.");
    host_mod.send_state(&in_world(&[]));
    let anna_mod = FakeMod::connect(&anna_fx);
    host.wait_all(&["  Anna  ", "not in the household yet"]);
    host_mod.wait_session(|s| s.locked && s.expected == vec![1]);

    px.cut();
    host.wait_all(&["  Anna  ", "Connection lost"]);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < end {
        let _ = host_mod.notices(std::time::Duration::from_millis(100));
        let s = host_mod.last_session.as_ref().unwrap();
        assert!(s.expected == vec![1] && s.left.is_empty(), "{s:?}");
    }
    px.restore();
    anna.wait_nth("Joined as player 1", 2);
    anna_mod.send_state(&in_world(&[]));
    host_mod.wait_session(|s| s.locked && s.expected.is_empty());
    assert_eq!(host.count("left the round"), 0, "{}", host.output());
    assert_eq!(anna_fx.launches().len(), 1, "{}", anna.output());
    assert_eq!(anna.stop(), 0, "{}", anna.output());
    assert_eq!(host.stop(), 0, "{}", host.output());
}

/// Back to the main menu in the middle of the round counts like a closed game
/// (user, 17.12.): nobody waits for the player, everybody loads anew. A travel
/// (out of the world without `left_world`) does not.
#[test]
fn the_main_menu_mid_round_loads_everybody_anew() {
    let host_fx = Fixture::new(V_NEW);
    let shared = host_fx.saves().join("Slot_00000002.save");
    write(&shared, &noise(60_000, 45));
    let (mut host, port) = start_host(&host_fx, "Hosti", "code", &["--auto-lock", "1", "--auto-start", "--save", "Slot_00000002"]);
    let mut host_mod = FakeMod::connect(&host_fx);
    let anna_fx = Fixture::new(V_NEW);
    let mut anna = start_client(&anna_fx, "Anna", "code", port, &[]);
    host.wait_line("Start! All players get the start signal now.");
    anna.wait_line("The host starts the game.");
    host_mod.send_state(&in_world(&[]));
    let anna_mod = FakeMod::connect(&anna_fx);
    anna.wait_line("The mod in the game is connected");
    anna_mod.send_state(&in_world(&[]));
    host_mod.wait_session(|s| s.locked && s.expected.is_empty());

    // A travel: out of the world for a moment, waited for, no reload.
    anna_mod.send_state(&sims4friends_proto::ModState { in_world: false, travelling: true, ..in_world(&[]) });
    host_mod.wait_session(|s| s.expected == vec![1]);
    anna_mod.send_state(&in_world(&[]));
    host_mod.wait_session(|s| s.expected.is_empty());

    // The main menu: not waited for, everybody loads anew.
    anna_mod.send_state(&sims4friends_proto::ModState { in_world: false, left_world: true, ..in_world(&[]) });
    host.wait_line("Anna left the round. Loading anew: please save in the game and close it.");
    host_mod.wait_session(|s| s.expected.is_empty() && s.left == vec![1]);   // not even waited for after a travel
    assert!(!host.output().contains("Hosti left the round"), "{}", host.output());
    drop(anna_mod);
    drop(host_mod);
    host.wait_line("The game is closed for everybody and the newest save is handed out. Type “start” to go on.");
    assert_eq!(anna.stop(), 0, "{}", anna.output());
    assert_eq!(host.stop(), 0, "{}", host.output());
}

/// A locked lobby lets nobody new in, but a player who was there and lost the
/// connection gets back in under the same id. A start is not repeated while
/// the game runs, `--no-launch` starts nothing, and packs switched off for the
/// running game stay owned across a launcher restart and a second start.
#[test]
fn locked_lobby_takes_back_its_players_and_refuses_strangers() {
    let host_fx = Fixture::new(V_NEW);
    host_fx.add_packs(&["EP01"]);
    write(&host_fx.saves().join("Slot_00000002.save"), &noise(40_000, 41));
    let (mut host, port) = start_host(&host_fx, "Hosti", "code", &["--no-launch"]);
    let mut host_mod = FakeMod::connect(&host_fx);
    let fx = Fixture::new(V_NEW);
    fx.add_packs(&["EP01", "GP02"]);
    let mut anna = start_client(&fx, "Anna", "code", port, &[]);
    anna.wait_line("Joined as player 1");
    host.wait_all(&["  Anna  ", "ready", "Save: yes"]);

    host.send_line("start");
    host.wait_line("The lobby is not locked. Lock it first, then start.");
    host.send_line("lock");
    host.wait_line("The lobby is locked: nobody new joins");
    host_mod.wait_session(|s| s.locked && s.expected == vec![1]);
    host.send_line("start");
    host.wait_line("The game is not started automatically (--no-launch). Please start The Sims 4 yourself through Steam now.");
    anna.wait_line("The Sims 4 is being started through Steam. These packs stay off: GP02.");
    assert!(host_fx.launches().is_empty(), "--no-launch starts nothing");
    assert_eq!(fx.launches().len(), 1);
    assert_started_through_steam(&fx, &fx.launches()[0], &["-disablepacks:GP02"]);

    // A stranger is refused.
    let stranger_fx = Fixture::new(V_NEW);
    let mut stranger = start_client(&stranger_fx, "Fremd", "code", port, &[]);
    assert_eq!(stranger.wait_exit(), 1, "{}", stranger.output());
    assert!(stranger.output().contains("The lobby is locked."), "{}", stranger.output());
    host.wait_line("refused: Fremd: The lobby is locked.");
    // So is a second "Anna" while the first one is still connected.
    let twin_fx = Fixture::new(V_NEW);
    let mut twin = start_client(&twin_fx, "Anna", "code", port, &[]);
    assert_eq!(twin.wait_exit(), 1, "{}", twin.output());
    assert!(twin.output().contains("is already connected"), "{}", twin.output());

    // Anna's launcher dies; her line stays and the game keeps waiting for her.
    anna.kill();
    host.wait_all(&["  Anna  ", "Connection lost"]);
    host_mod.wait_session(|s| s.locked && s.expected == vec![1]);
    // She comes back while her game still runs.
    write(&fx.game_running_flag(), b"1");
    let anna = start_client(&fx, "Anna", "code", port, &[]);
    anna.wait_line("Joined as player 1");
    anna.wait_line("The Sims 4 is running already – Sims4Friends does not start it again.");
    assert_eq!(fx.launches().len(), 1, "no second start");
    let mark = host.mark();
    let mod_again = FakeMod::connect(&fx);
    // The game still runs without GP02 and reports only EP01.
    mod_again.send_state(&in_world(&["EP01"]));
    host_mod.wait_session(|s| s.locked && s.expected.is_empty());
    host.wait_all_from(mark, &["  Anna  ", "playing", "Packs: 1 stays off (GP02)"]);
    assert_eq!(fx.pack_cache().expect("pack cache"), serde_json::json!({"packs": ["EP01"], "guessed": ["GP02"]}));
    assert_eq!(host.count("Anna joined"), 2, "{}", host.output());

    host.send_line("unlock");
    host.wait_line("The lobby is open again");
    host_mod.wait_session(|s| !s.locked && s.expected.is_empty());
    // A new round while Anna's game runs: nothing is started, nothing forgotten.
    host.send_line("lock");
    host.wait_nth("The lobby is locked: nobody new joins", 2);
    host.send_line("start");
    anna.wait_nth("The Sims 4 is running already – Sims4Friends does not start it again.", 2);
    anna.wait_nth("These packs are switched off for the round already: GP02.", 2);
    assert_eq!(anna.count("would have to be off"), 0, "{}", anna.output());
    let mark = host.mark();
    mod_again.send_state(&sims4friends_proto::ModState { in_world: false, slot_name: String::new(), packs: Some(codes(&["EP01"])), loading: None, ..Default::default() });
    host.wait_all_from(mark, &["  Anna  ", "not in the household yet", "Packs: 1 stays off (GP02)"]);
    assert_eq!(fx.pack_cache().expect("pack cache"), serde_json::json!({"packs": ["EP01"], "guessed": ["GP02"]}));
    assert_eq!(fx.launches().len(), 1, "still only the first start");
    assert_eq!(host.stop(), 0, "{}", host.output());
}

/// What versions 0.3 (German names) and 0.4 kept as S4Together is found again.
#[test]
fn files_of_earlier_versions_are_taken_over() {
    let v3 = [
        ("s4together-einstellungen.json", "s4together-packs-aus.json", "s4together-protokoll-von-Ben.txt"),
        ("S4Together_importe.json", "S4Together_Sicherungen", "S4Together_Mod-Sicherung"),
    ];
    let v4 = [
        ("s4together-settings.json", "s4together-packs-off.json", "s4together-log-from-Ben.txt"),
        ("S4Together_imports.json", "S4Together_Backups", "S4Together_Mod-Backups"),
    ];
    for ([(settings, packs, log), (imports, backups, mod_backups)], aside) in
        [(v3, "S4Together_deaktiviert"), (v4, "S4Together_disabled")]
    {
        let fx = Fixture::new(V_NEW);
        for (name, text) in [(settings, "{\"name\": \"Anna\"}"), (packs, "{}"), (log, "log")] {
            write(&fx.root().join(name), text.as_bytes());
        }
        write(&fx.user_dir.join(imports), b"{}");
        write(&fx.user_dir.join(backups).join("a.bak"), b"1");
        write(&fx.user_dir.join(mod_backups).join("stamp").join("b.package"), b"2");
        // Two mods in one game would get in each other's way.
        write(&fx.mods().join("S4Together").join("s4together.ts4script"), b"old");
        write(&fx.mods().join("S4Together").join("s4together.json"), b"{}");
        // Moved aside by the earlier version, brought back by this one.
        let stamp = fx.user_dir.join(aside).join("20261213-180630");
        write(&stamp.join("Sub").join("S4MP_native").join("x.dll"), b"3");
        write(&stamp.join("s4together-restore.json"), br#"{"entries": ["Sub/S4MP_native"]}"#);
        let mut restore = Proc::spawn("restore", &fx, &["restore-mods"]);
        assert_eq!(restore.wait_exit(), 0, "{}", restore.output());
        assert!(fx.mods().join("Sub").join("S4MP_native").join("x.dll").is_file(), "{}", restore.output());
        for new in ["sims4friends-settings.json", "sims4friends-packs-off.json", "sims4friends-log-from-Ben.txt"] {
            assert!(fx.root().join(new).is_file(), "{new}");
        }
        assert!(fx.user_dir.join("Sims4Friends_imports.json").is_file());
        assert!(fx.user_dir.join("Sims4Friends_Backups").join("a.bak").is_file());
        assert!(fx.user_dir.join("Sims4Friends_Mod-Backups").join("stamp").join("b.package").is_file());
        let names = |dir: &Path| -> Vec<String> {
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
        };
        for dir in [fx.user_dir.clone(), fx.mods(), fx.root().to_path_buf()] {
            let left = names(&dir);
            assert!(!left.iter().any(|n| n.to_lowercase().starts_with("s4together")), "{left:?}");
        }
    }
}

/// The launcher speaks one language, the game another: its button is called
/// by the name it has there.
#[test]
fn buttons_of_the_game_are_named_in_its_language() {
    let fx = Fixture::new(V_NEW);
    let acf = fx.root().join("SteamLibrary").join("steamapps").join("appmanifest_1222670.acf");
    let text = std::fs::read_to_string(&acf).unwrap();
    let end = text.rfind('}').unwrap();
    write(&acf, format!("{}\t\"UserConfig\"\n\t{{\n\t\t\"language\"\t\t\"german\"\n\t}}\n}}\n", &text[..end]).as_bytes());
    write(&fx.saves().join("Slot_00000002.save"), &noise(5_000, 1));
    let args = ["host", "--name", "Hosti", "--code", "code", "--port", "0", "--bind", "127.0.0.1", "--no-discovery"];
    let mut host = Proc::spawn("host", &fx, &args);
    host.wait_line("Ready.");
    host.send_line("lock");
    host.wait_line("The lobby is locked:");
    host.send_line("start");
    host.wait_line("“Spiel fortsetzen”");
    assert_eq!(host.stop(), 0, "{}", host.output());
}

/// A game folder without the game is refused before the lobby: there are no
/// pack folders there, which would count as the base game only.
#[test]
fn a_game_folder_without_the_game_is_refused() {
    let fx = Fixture::new(V_NEW);
    std::fs::remove_file(fx.default_ini()).unwrap();
    let args = ["host", "--name", "Hosti", "--code", "code", "--port", "0", "--bind", "127.0.0.1", "--no-discovery", "--no-save"];
    let mut host = Proc::spawn("host", &fx, &args);
    assert_ne!(host.wait_exit(), 0, "{}", host.output());
    assert!(host.output().contains("The game version could not be read"), "{}", host.output());
}
