//! End-to-end tests for the awkward moments of a round: saves that change or
//! cannot be fetched, broken connections, restarted launchers, and starts
//! with packs switched off. Same setup as `integration.rs`.

mod common;

use common::*;
use std::time::Duration;

const V: &str = "1.130.84.1020";
const SLOT: &str = "Slot_00000002.save";
const COPY: &str = "Slot_5a000000.save";

fn codes(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn state(in_world: bool, packs: &[&str]) -> sims4friends_proto::ModState {
    sims4friends_proto::ModState { in_world, slot_name: "Gemeinsam".into(), packs: Some(codes(packs)), loading: None, ..Default::default() }
}

fn nap(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// A fixture with a save in the host's slot and the given pack folders.
fn host_fixture(save: &[u8], packs: &[&str]) -> Fixture {
    let fx = Fixture::new(V);
    fx.add_packs(packs);
    write(&fx.saves().join(SLOT), save);
    fx
}

fn lock(host: &mut Proc) {
    let mark = host.mark();
    host.send_line("lock");
    host.wait_all_from(mark, &["The lobby is locked: nobody"]);
}

/// The arguments of the n-th logged game start after `-applaunch <id>`.
fn launch_args(fx: &Fixture, n: usize) -> Vec<String> {
    fx.launches()[n][3..].to_vec()
}

fn state_file(fx: &Fixture) -> String {
    std::fs::read_to_string(fx.root().join("sims4friends-packs-off.json")).unwrap_or_default()
}

/// The folder of the host's n-th copy of its save (the first one exists).
fn snapshot_dir(fx: &Fixture, n: u32) -> std::path::PathBuf {
    let work = std::fs::read_dir(fx.root().join("tmp")).unwrap().flatten().map(|e| e.path()).find(|p| p.join("save-1").is_dir());
    work.expect("the host's work folder").join(format!("save-{n}"))
}

// ------------------------------------------------------------------- saves

/// The copy of an earlier save is only reused while the slot still holds it.
#[test]
fn a_slot_is_checked_before_it_is_reused() {
    let (a, b) = (noise(60_000, 1), noise(61_000, 2));
    let h = host_fixture(&a, &[]);
    let (mut host, port) = start_host(&h, "Hosti", "code", &[]);
    let px = Proxy::new(port);
    let fx = Fixture::new(V);
    let client = start_client(&fx, "Anna", "code", px.port, &[]);
    client.wait_line("Save taken over: Slot_5a000000.save");
    write(&h.saves().join(SLOT), &b);
    host.send_line("save");
    client.wait_line("Save updated: Slot_5a000000.save");
    host.wait_all(&["  Anna", "Save: yes"]);
    // Back to the first save: the slot holds the second one now.
    write(&h.saves().join(SLOT), &a);
    host.send_line("save");
    client.wait_nth("Save updated: Slot_5a000000.save", 2);
    assert_eq!(std::fs::read(fx.saves().join(COPY)).unwrap(), a);

    // The player's own game wrote into the slot; then the connection breaks.
    write(&fx.saves().join(COPY), b"changed by the player's own game");
    px.cut();
    host.wait_line("left the session");
    px.restore();
    client.wait_line("Save taken over: Slot_5a000001.save");
    assert_eq!(std::fs::read(fx.saves().join("Slot_5a000001.save")).unwrap(), a);
    assert_eq!(std::fs::read(fx.saves().join(COPY)).unwrap(), b"changed by the player's own game");
    // Untouched, it is reused.
    let mark = client.mark();
    px.cut();
    host.wait_nth("left the session", 2);
    px.restore();
    client.wait_all_from(mark, &["unchanged: going on with Slot_5a000001.save"]);
}

/// Unlocking takes back a start that still waits for the newer save.
#[test]
fn unlocking_cancels_a_start_that_is_held_back() {
    let h = host_fixture(&noise(50_000, 1), &[]);
    let (mut host, port) = start_host(&h, "Hosti", "code", &["--no-launch"]);
    let px = Proxy::new(port);
    let fx = Fixture::new(V);
    let client = start_client(&fx, "Anna", "code", px.port, &[]);
    host.wait_all(&["  Anna", "Save: yes"]);
    lock(&mut host);
    client.wait_line("Lobby (locked)");
    px.set_rate(400_000);
    write(&h.saves().join(SLOT), &noise(4_000_000, 2));
    host.send_line("save");
    client.wait_line("The host offers a newer save; fetching it.");
    host.send_line("start");
    client.wait_line("First the host's newest save is fetched");
    let mark = client.mark();
    host.send_line("unlock");
    client.wait_all_from(mark, &["Lobby (open)"]);
    px.set_rate(0);
    client.wait_line("Save updated");
    nap(1000);
    assert!(fx.launches().is_empty(), "started although the host unlocked:\n{}", client.output());
}

/// A player in the world learns of a newer save that was fetched by a
/// reconnect, not only of one that arrives while connected.
#[test]
fn a_newer_save_is_announced_after_a_reconnect() {
    let h = host_fixture(&noise(50_000, 1), &[]);
    let (mut host, port) = start_host(&h, "Hosti", "code", &[]);
    let px = Proxy::new(port);
    let fx = Fixture::new(V);
    let client = start_client(&fx, "Anna", "code", px.port, &[]);
    client.wait_line("Save taken over: Slot_5a000000.save");
    write(&fx.game_running_flag(), b"1");
    let mut m = FakeMod::connect(&fx);
    m.send_state(&state(true, &[]));
    host.wait_all(&["  Anna", "playing"]);
    // Nothing to say to somebody who has the save.
    assert_eq!(m.notices(Duration::from_millis(500)), Vec::<String>::new());
    px.cut();
    host.wait_line("left the session");
    px.restore();
    client.wait_line("unchanged: going on with Slot_5a000000.save");
    assert_eq!(m.notices(Duration::from_millis(500)).iter().filter(|t| t.contains("load the save")).count(), 0);

    px.cut();
    host.wait_nth("left the session", 2);
    write(&h.saves().join(SLOT), &noise(60_000, 2));
    host.send_line("save");
    host.wait_line("New state of the save");
    px.restore();
    client.wait_line("load the save Slot_5a000001.save again");
    let notes = m.notices(Duration::from_secs(1));
    assert_eq!(notes.iter().filter(|t| t.contains("Slot_5a000001.save again")).count(), 1, "{notes:?}");
}

/// The start named one slot, a newer save then took another one while the
/// game was starting: the game is told as soon as its mod connects.
#[test]
fn a_newer_save_is_announced_when_the_mod_connects() {
    let h = host_fixture(&noise(50_000, 1), &[]);
    let (mut host, port) = start_host(&h, "Hosti", "code", &["--no-launch"]);
    let fx = Fixture::new(V);
    let client = start_client(&fx, "Anna", "code", port, &[]);
    host.wait_all(&["  Anna", "Save: yes"]);
    lock(&mut host);
    host.send_line("start");
    client.wait_line("opens your household directly: Slot_5a000000.save");
    write(&fx.game_running_flag(), b"1");
    write(&h.saves().join(SLOT), &noise(60_000, 2));
    host.send_line("save");
    client.wait_line("Save taken over: Slot_5a000001.save");
    let mut m = FakeMod::connect(&fx);
    let notes = m.notices(Duration::from_secs(2));
    assert_eq!(notes.iter().filter(|t| t.contains("Slot_5a000001.save again")).count(), 1, "{notes:?}");
}

/// While the first copy of the save is loading, the launcher already follows
/// the game: before the round starts nobody can leave it, so the host waits
/// during the outage and goes on waiting when the game was closed meanwhile. Ctrl+C works in that phase as well.
#[test]
fn the_first_fetch_does_not_block_the_session() {
    let h = host_fixture(&noise(50_000, 1), &[]);
    let (mut host, port) = start_host(&h, "Hosti", "code", &["--no-launch"]);
    let mut host_mod = FakeMod::connect(&h);
    let px = Proxy::new(port);
    let fx = Fixture::new(V);
    let mut client = start_client(&fx, "Anna", "code", px.port, &[]);
    host.wait_all(&["  Anna", "Save: yes"]);
    lock(&mut host);
    host_mod.wait_session(|s| s.expected == vec![1]);
    let m = FakeMod::connect(&fx);
    m.send_state(&state(true, &[]));
    host_mod.wait_session(|s| s.locked && s.expected.is_empty());
    px.cut();
    host_mod.wait_session(|s| s.locked && s.expected == vec![1]);
    drop(m); // the game ends during the outage
    client.wait_line("The connection to the host was ended");
    write(&h.saves().join(SLOT), &noise(20_000_000, 2));
    host.send_line("save");
    host.wait_line("New state of the save");
    px.set_rate(500_000);
    px.restore();
    let mark = host.mark();
    host.wait_all_from(mark, &["  Anna", "loading data"]);
    let end = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < end {
        let _ = host_mod.notices(Duration::from_millis(100));
        assert_eq!(host_mod.last_session.as_ref().unwrap().expected, vec![1], "the host goes on waiting");
    }
    let _m = FakeMod::connect(&fx);
    client.wait_nth("The mod in the game is connected", 2);
    assert_eq!(client.count("Save updated"), 0, "still loading");
    let begun = std::time::Instant::now();
    assert_eq!(client.stop(), 0);
    assert!(begun.elapsed() < Duration::from_secs(8), "{:?}", begun.elapsed());
}

/// The host's file cannot be handed out for a while: some attempts, then the
/// player is told; `speichern` offers it again even if it is unchanged.
#[test]
fn a_failed_fetch_is_repeated_and_can_be_offered_again() {
    let h = host_fixture(&noise(50_000, 1), &[]);
    let (mut host, port) = start_host(&h, "Hosti", "code", &[]);
    // The launcher's copy is gone (a virus scanner, say).
    std::fs::remove_file(snapshot_dir(&h, 1).join(SLOT)).unwrap();
    let fx = Fixture::new(V);
    let client = start_client(&fx, "Anna", "code", port, &[]);
    host.wait_all(&["  Anna", "ready", "Save missing"]);
    assert_eq!(client.count("trying again in a moment"), 2, "{}", client.output());
    let mark = host.mark();
    host.send_line("save");
    host.wait_line("The save is unchanged");
    client.wait_line("Save taken over: Slot_5a000000.save");
    host.wait_all_from(mark, &["  Anna", "ready", "Save: yes"]);
}

/// The automatic check saw a new state but could not copy it (the game still
/// had the file open): it is tried again without anybody typing anything.
#[cfg(windows)]
#[test]
fn a_failed_snapshot_is_tried_again() {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    let h = host_fixture(&noise(50_000, 1), &[]);
    let (host, _port) = start_host(&h, "Hosti", "code", &[]);
    let path = h.saves().join(SLOT);
    let mut f = std::fs::OpenOptions::new().write(true).truncate(true).share_mode(0).open(&path).unwrap();
    f.write_all(&noise(60_000, 2)).unwrap();
    f.flush().unwrap();
    nap(5000);
    assert_eq!(host.count("New state of the save"), 0);
    drop(f);
    host.wait_line("New state of the save Slot_00000002");
}

/// The same when the new state was read but the copy could not be made.
#[test]
fn a_copy_that_could_not_be_made_is_made_again() {
    let h = host_fixture(&noise(50_000, 1), &[]);
    let (host, _port) = start_host(&h, "Hosti", "code", &[]);
    write(&snapshot_dir(&h, 2), b"a file is in the way of the second copy");
    write(&h.saves().join(SLOT), &noise(60_000, 2));
    host.wait_line("New state of the save Slot_00000002");
    assert!(snapshot_dir(&h, 3).is_dir(), "the second copy failed, the third one worked");
}

// -------------------------------------------------------------------- mods

fn copied_mods(fx: &Fixture) -> usize {
    std::fs::read_dir(fx.mods()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".package")).count()
}

/// With `--sync-mods` a player is not ready, and the game is not started,
/// before the mods are in place.
#[test]
fn the_start_waits_for_the_mods() {
    let h = Fixture::new(V);
    for i in 0..20 {
        write(&h.mods().join(format!("m{i:02}.package")), &noise(100_000, i + 1));
    }
    let (mut host, port) = start_host(&h, "Hosti", "code", &["--no-save", "--no-launch", "--auto-lock", "1"]);
    let px = Proxy::new(port);
    px.set_rate(600_000);
    let fx = Fixture::new(V);
    let client = start_client(&fx, "Anna", "code", px.port, &["--sync-mods"]);
    host.wait_all(&["  Anna", "loading data"]);
    assert_eq!(host.count("--auto-lock"), 0, "{}", host.output());
    lock(&mut host);
    host.send_line("start");
    client.wait_line("First the host's mods are copied, then it begins.");
    client.wait_line("The Sims 4 is being started through Steam");
    assert_eq!(copied_mods(&fx), 20, "{}", client.output());
    assert_eq!(fx.launches().len(), 1);
}

/// A running game cannot get new mods: nobody waits for the copy then. And
/// without `--sync-mods` the comparison never counts as loading.
#[test]
fn mods_do_not_hold_back_a_running_game_or_a_mere_comparison() {
    let h = Fixture::new(V);
    write(&h.mods().join("neu.package"), &noise(100_000, 1));
    let (mut host, port) = start_host(&h, "Hosti", "code", &["--no-save", "--no-launch"]);
    let fx = Fixture::new(V);
    write(&fx.game_running_flag(), b"1");
    let anna = start_client(&fx, "Anna", "code", port, &["--sync-mods"]);
    anna.wait_line("are copied only once the game is closed");
    host.wait_all(&["  Anna", "ready"]);
    lock(&mut host);
    host.send_line("start");
    anna.wait_line("The Sims 4 is running already – Sims4Friends does not start it again.");
    drop(anna);
    host.send_line("unlock");
    let other = Fixture::new(V);
    let ben = start_client(&other, "Ben", "code", port, &[]);
    ben.wait_line("With “--sync-mods” Sims4Friends copies");
    host.wait_all(&["  Ben", "ready"]);
    assert_eq!(host.count("  Ben") , host.output().lines().filter(|l| l.contains("  Ben") && !l.contains("loading data")).count());
}

/// A copy that the connection interrupted goes on after the reconnect.
#[test]
fn an_interrupted_mod_copy_goes_on_after_the_reconnect() {
    let h = Fixture::new(V);
    for i in 0..20 {
        write(&h.mods().join(format!("m{i:02}.package")), &noise(100_000, i + 1));
    }
    let (host, port) = start_host(&h, "Hosti", "code", &["--no-save"]);
    let px = Proxy::new(port);
    px.set_rate(500_000);
    let fx = Fixture::new(V);
    let client = start_client(&fx, "Anna", "code", px.port, &["--sync-mods"]);
    let end = std::time::Instant::now() + WAIT;
    while copied_mods(&fx) < 3 {
        assert!(std::time::Instant::now() < end, "{}", client.output());
        nap(10);
    }
    px.cut();
    host.wait_line("left the session");
    assert!(copied_mods(&fx) < 20);
    px.set_rate(0);
    let mark = host.mark();
    px.restore();
    host.wait_all_from(mark, &["  Anna", "ready"]);
    assert_eq!(copied_mods(&fx), 20, "{}", client.output());
}

// ------------------------------------------------------------------- lobby

/// Whoever locked or unlocked by hand decides from then on: `--auto-lock`
/// does not lock again behind the host's back.
#[test]
fn auto_lock_leaves_a_lobby_alone_that_was_locked_by_hand() {
    let h = host_fixture(&noise(2_000_000, 1), &[]);
    let (mut host, port) = start_host(&h, "Hosti", "code", &["--auto-lock", "1", "--no-launch"]);
    let px = Proxy::new(port);
    px.set_rate(800_000);
    let fx = Fixture::new(V);
    let client = start_client(&fx, "Anna", "code", px.port, &[]);
    host.wait_all(&["  Anna", "loading data"]);
    lock(&mut host);
    client.wait_line("Save taken over");
    host.wait_all(&["  Anna", "Save: yes"]);
    let mark = host.mark();
    host.send_line("unlock");
    host.wait_all_from(mark, &["open again"]);
    nap(1000);
    assert_eq!(host.count("--auto-lock"), 0, "{}", host.output());
}

// ------------------------------------------------------------------- packs

/// No shared save: every save of the player is backed up before the game
/// starts without packs, and without a backup it is not started.
#[test]
fn without_a_shared_save_all_saves_are_backed_up() {
    let h = host_fixture(&noise(40_000, 41), &["EP01"]);
    let fx = Fixture::new(V);
    fx.add_packs(&["EP01", "GP02"]);
    write(&fx.saves().join("Slot_00000002.save"), b"one");
    write(&fx.saves().join("Slot_00000007.save"), b"two");
    let (mut host, port) = start_host(&h, "Hosti", "code", &["--no-launch", "--no-save"]);
    let anna = start_client(&fx, "Anna", "code", port, &[]);
    host.wait_all(&["  Anna  ", "ready"]);
    lock(&mut host);
    host.send_line("start");
    anna.wait_line("In the game then load the same save as the host");
    assert_eq!(launch_args(&fx, 0), codes(&["-disablepacks:GP02"]));
    let mut kept: Vec<Vec<u8>> = fx.save_backups().iter().map(|p| std::fs::read(p).unwrap()).collect();
    kept.sort();
    assert_eq!(kept, vec![b"one".to_vec(), b"two".to_vec()]);
    drop(anna);

    // The backup folder cannot be created.
    let other = Fixture::new(V);
    other.add_packs(&["EP01", "GP02"]);
    write(&other.saves().join("Slot_00000002.save"), b"one");
    write(&other.user_dir.join("Sims4Friends_Backups"), b"a file is in the way");
    host.send_line("unlock");
    host.wait_line("open again");
    let ben = start_client(&other, "Ben", "code", port, &[]);
    host.wait_all(&["  Ben  ", "ready"]);
    lock(&mut host);
    host.send_line("start");
    ben.wait_line("So Sims4Friends does not start the game itself.");
    assert!(other.launches().is_empty());
}

/// The game already runs, so the player restarts it by hand without the
/// packs: the save is backed up first, and the packs stay known afterwards.
#[test]
fn a_restart_by_hand_keeps_save_and_packs() {
    let save = noise(40_000, 41);
    let h = host_fixture(&save, &["EP01"]);
    let fx = Fixture::new(V);
    fx.add_packs(&["EP01", "GP02"]);
    write(&fx.root().join("sims4friends-packs.json"), br#"{"packs":["EP01","GP02"]}"#);
    write(&fx.game_running_flag(), b"1");
    let (mut host, port) = start_host(&h, "Hosti", "code", &["--no-launch"]);
    let anna = start_client(&fx, "Anna", "code", port, &[]);
    // The game that runs now has all packs on.
    let old_game = FakeMod::connect(&fx);
    old_game.send_state(&state(false, &["EP01", "GP02"]));
    host.wait_all(&["  Anna  ", "not in the household yet", "Save: yes"]);
    lock(&mut host);
    host.send_line("start");
    anna.wait_line("Or by hand: Please start The Sims 4 yourself through Steam");
    let backups = fx.save_backups();
    assert_eq!(backups.len(), 1, "{}", anna.output());
    assert_eq!(std::fs::read(&backups[0]).unwrap(), save);
    // Still the old game: GP02 runs although the plan switches it off.
    old_game.send_state(&state(true, &["EP01", "GP02"]));
    anna.wait_all(&["GP02", "not everybody in this round has"]);
    assert_eq!(fx.pack_cache().unwrap()["packs"], serde_json::json!(["EP01", "GP02"]));

    // She follows the instruction.
    drop(old_game);
    std::fs::remove_file(fx.game_running_flag()).unwrap();
    anna.wait_line("The mod in the game is not connected any more");
    nap(1000);
    write(&fx.game_running_flag(), b"1");
    let mark = host.mark();
    let new_game = FakeMod::connect(&fx);
    new_game.send_state(&state(true, &["EP01"]));
    host.wait_all_from(mark, &["  Anna  ", "playing", "Packs: 1 stays off (GP02)"]);
    assert_eq!(fx.pack_cache().unwrap()["packs"], serde_json::json!(["EP01", "GP02"]));
    assert_eq!(anna.count("not everybody in this round has"), 1, "{}", anna.output());
}

/// Most packs are gone from one start of the game to the next: the player is
/// warned, and the round does not lose those packs for everybody.
#[test]
fn a_sudden_loss_of_packs_is_not_taken_over() {
    let all = ["EP01", "EP02", "EP03", "GP01", "GP02", "SP01"];
    let h = host_fixture(&sims4friends_doctor::savename::sample("Familie Test"), &all);
    write(&h.root().join("sims4friends-packs.json"), br#"{"packs":["EP01","EP02","EP03","GP01","GP02","SP01"]}"#);
    let (host, _) = start_host(&h, "Hosti", "code", &[]);
    host.wait_line("Save for the players: Slot_00000002 “Familie Test”");
    write(&h.game_running_flag(), b"1");
    let m = FakeMod::connect(&h);
    host.wait_line("The mod in the game is connected");
    m.send_state(&state(false, &["EP01"]));
    host.wait_line("The game runs without 5 of your packs: Get Together, City Living, Outdoor Retreat and 2 more");
    m.send_state(&state(true, &["EP01"]));
    host.wait_all(&["Hosti (host, you)", "playing"]);
    assert_eq!(host.count("The game runs without"), 1, "{}", host.output());
    assert_eq!(h.pack_cache().unwrap()["packs"], serde_json::json!(all));
    // The next start has them again.
    m.send_state(&state(true, &all));
    let end = std::time::Instant::now() + WAIT;
    while h.pack_cache().unwrap().get("missing_since").is_some() {
        assert!(std::time::Instant::now() < end);
        nap(50);
    }
}

/// The launcher is restarted between asking Steam and the game appearing:
/// the packs switched off for that start are not forgotten.
#[test]
fn a_restart_before_the_game_appears_keeps_the_packs() {
    let h = host_fixture(&noise(40_000, 41), &["EP01", "SP03"]);
    write(&h.root().join("sims4friends-packs.json"), br#"{"packs":["EP01","SP03"]}"#);
    let fx = Fixture::new(V);
    fx.add_packs(&["EP01"]);
    let (mut host, port) = start_host(&h, "Hosti", "code", &["--auto-lock", "1", "--auto-start"]);
    let anna = start_client(&fx, "Anna", "code", port, &[]);
    host.wait_line("These packs stay off: SP03");
    host.wait_line("click “Resume Game”");
    drop(anna);
    host.kill();
    let (host, _) = start_host(&h, "Hosti", "code", &[]);
    nap(1000);
    write(&h.game_running_flag(), b"1");
    let m = FakeMod::connect(&h);
    let mark = host.mark();
    m.send_state(&state(true, &["EP01"]));
    host.wait_all_from(mark, &["Hosti (host, you)", "playing"]);
    assert_eq!(h.pack_cache().unwrap()["packs"], serde_json::json!(["EP01", "SP03"]));
    // Seen and ended: the list has done its job.
    drop(m);
    host.wait_line("The mod in the game is not connected any more");
    std::fs::remove_file(h.game_running_flag()).unwrap();
    let end = std::time::Instant::now() + WAIT;
    while !state_file(&h).is_empty() {
        assert!(std::time::Instant::now() < end, "{}", state_file(&h));
        nap(50);
    }
}

/// A pack bought since the game last reported its packs is switched off too.
#[test]
fn a_new_pack_folder_is_switched_off_as_well() {
    let h = host_fixture(&noise(40_000, 41), &["EP01"]);
    let fx = Fixture::new(V);
    fx.add_packs(&["EP01", "EP15"]);
    write(&fx.root().join("sims4friends-packs.json"), br#"{"packs":["EP01"]}"#);
    let (_host, port) = start_host(&h, "Hosti", "code", &["--no-launch", "--auto-lock", "1", "--auto-start"]);
    let anna = start_client(&fx, "Anna", "code", port, &[]);
    anna.wait_line("The Sims 4 is being started through Steam.");
    assert_eq!(launch_args(&fx, 0), codes(&["-disablepacks:EP15"]));
}

/// The host repeats the start for a client that comes back. A client
/// restarted while Steam still works on the first start does not start the
/// game twice - but a new round, or a game that ran and ended, does start it.
#[test]
fn a_restarted_client_does_not_start_the_game_twice() {
    let h = host_fixture(&noise(40_000, 41), &["EP01"]);
    let (mut host, port) = start_host(&h, "Hosti", "code", &["--no-launch"]);
    let fx = Fixture::new(V);
    fx.add_packs(&["EP01", "GP02"]);
    let mut anna = start_client(&fx, "Anna", "code", port, &[]);
    host.wait_all(&["  Anna  ", "ready", "Save: yes"]);
    lock(&mut host);
    host.send_line("start");
    anna.wait_line("click “Resume Game”");
    anna.kill();
    host.wait_all(&["  Anna  ", "Connection lost"]);
    let mut anna = start_client(&fx, "Anna", "code", port, &[]);
    anna.wait_line("Sims4Friends has only just started The Sims 4");
    anna.wait_line("click “Resume Game”");
    assert_eq!(fx.launches().len(), 1);

    // A new round.
    let mark = anna.mark();
    host.send_line("unlock");
    anna.wait_all_from(mark, &["Lobby (open)"]);
    lock(&mut host);
    host.send_line("start");
    anna.wait_all_from(mark, &["The Sims 4 is being started through Steam."]);
    assert_eq!(fx.launches().len(), 2);

    // The game appears, ends, and the launcher is restarted.
    write(&fx.game_running_flag(), b"1");
    nap(1000);
    anna.kill();
    std::fs::remove_file(fx.game_running_flag()).unwrap();
    host.wait_nth("left the session", 2);
    let anna = start_client(&fx, "Anna", "code", port, &[]);
    anna.wait_line("The Sims 4 is being started through Steam.");
    assert_eq!(fx.launches().len(), 3);
}

/// A pack only known from its folder never counts as confirmed because it
/// was switched off; the lobby keeps saying that it is a guess.
#[test]
fn a_guessed_pack_stays_a_guess() {
    let h = host_fixture(&noise(40_000, 41), &["EP01"]);
    let fx = Fixture::new(V);
    fx.add_packs(&["EP01", "GP02"]);
    for _ in 0..2 {
        let _ = std::fs::remove_file(fx.game_running_flag());
        let (mut host, port) = start_host(&h, "Hosti", "code", &["--no-launch"]);
        let anna = start_client(&fx, "Anna", "code", port, &[]);
        host.wait_all(&["  Anna  ", "ready", "guessed", "Packs: 1 stays off (GP02)", "Save: yes"]);
        lock(&mut host);
        host.send_line("start");
        anna.wait_line("These packs stay off: GP02.");
        anna.wait_line("click “Resume Game”");
        write(&fx.game_running_flag(), b"1");
        let m = FakeMod::connect(&fx);
        m.send_state(&state(true, &["EP01"]));
        host.wait_all(&["  Anna  ", "playing", "guessed", "(GP02)"]);
        assert_eq!(fx.pack_cache().unwrap()["packs"], serde_json::json!(["EP01"]));
    }
    // Once the game runs with it, it is confirmed.
    let (host, port) = start_host(&h, "Hosti", "code", &[]);
    std::fs::remove_file(fx.game_running_flag()).unwrap();
    let anna = start_client(&fx, "Anna", "code", port, &[]);
    anna.wait_line("Joined");
    let m = FakeMod::connect(&fx);
    m.send_state(&state(true, &["EP01", "GP02"]));
    let line = host.wait_all(&["  Anna  ", "playing"]);
    assert!(!line.contains("guessed"), "{line}");
    assert_eq!(fx.pack_cache().unwrap()["packs"], serde_json::json!(["EP01", "GP02"]));
}

/// What the player's launcher and mod write during the game is found at the host.
#[test]
fn the_host_gets_the_players_logs() {
    let h = host_fixture(&noise(50_000, 1), &[]);
    let (_host, port) = start_host(&h, "Hosti", "code", &[]);
    let fx = Fixture::new(V);
    let client = start_client(&fx, "Anna", "code", port, &[]);
    client.wait_line("Save taken over: Slot_5a000000.save");
    write(&fx.game_running_flag(), b"1");
    let _mod = FakeMod::connect(&fx);
    write(&fx.mods().join("Sims4Friends").join("sims4friends_mod.log"), "World ready (zone 1)\n".as_bytes());
    let copy = h.root().join("sims4friends-log-from-Anna.txt");
    for _ in 0..100 {
        if std::fs::read_to_string(&copy).is_ok_and(|t| {
            t.contains("[Mod] World ready (zone 1)\n")
                && t.lines().any(|l| l.starts_with("[Launcher] ") && l.contains("Save taken over: Slot_5a000000.save"))
        }) {
            return;
        }
        nap(100);
    }
    panic!("nothing at the host:\n{}", client.output());
}

/// Without a room code the host is asked once; coming back needs no answer.
#[test]
fn the_host_lets_a_player_in() {
    let h = host_fixture(&noise(50_000, 1), &[]);
    let mut host = Proc::spawn("host Hosti", &h, &["host", "--name", "Hosti", "--port", "0", "--bind", "127.0.0.1", "--no-discovery"]);
    host.wait_line("Ready.");
    let px = Proxy::new(host_port(&host));
    let addr = format!("127.0.0.1:{}", px.port);
    let fx = Fixture::new(V);
    let mut eve = Proc::spawn("client Eve", &fx, &["join", &addr, "--name", "Eve"]);
    host.wait_line("Eve (127.0.0.1) wants to join.");
    // Without the number nobody is meant.
    host.send_line("ablehnen");
    host.wait_line("Please type it with the number");
    host.send_line("ablehnen 1");
    assert_ne!(eve.wait_exit(), 0);
    assert!(eve.output().contains("did not let you in"), "{}", eve.output());

    let anna = Proc::spawn("client Anna", &fx, &["join", &addr, "--name", "Anna"]);
    anna.wait_line("Waiting for Hosti to let you in.");
    host.wait_line("Anna (127.0.0.1) wants to join.");
    host.send_line("zulassen 2");
    host.wait_line("Anna was admitted.");
    anna.wait_line("Save taken over: Slot_5a000000.save");
    px.cut();
    host.wait_line("left the session");
    px.restore();
    anna.wait_nth("Joined as player", 2);
    assert_eq!(host.count("wants to join."), 2, "{}", host.output());
}

/// A game that does not come up, or goes away, can be started once more; the
/// others see that it does not run.
#[test]
fn a_game_that_does_not_run_is_started_again() {
    let h = host_fixture(&noise(50_000, 1), &[]);
    let args = ["host", "--name", "Hosti", "--code", "c", "--port", "0", "--bind", "127.0.0.1", "--no-discovery"];
    let mut host = Proc::spawn("host Hosti", &h, &args);
    host.wait_line("Ready.");
    let fx = Fixture::new(V);
    let addr = format!("127.0.0.1:{}", host_port(&host));
    let mut anna = Proc::spawn("client Anna", &fx, &["join", &addr, "--code", "c", "--name", "Anna"]);
    anna.wait_line("Save taken over");
    write(&h.game_running_flag(), b"");
    host.send_line("lock");
    anna.wait_line("Lobby (locked)");
    host.send_line("start");
    anna.wait_line("The Sims 4 is not running.");
    host.wait_line("Game not running");
    assert_eq!(fx.launches().len(), 1);
    anna.send_line("nochmal");
    anna.wait_nth("The Sims 4 is being started through Steam.", 2);
    assert_eq!(fx.launches().len(), 2);
    // Too early, then it comes up and goes away again.
    anna.send_line("nochmal");
    anna.wait_line("The game is running already or being started.");
    write(&fx.game_running_flag(), b"");
    std::thread::sleep(std::time::Duration::from_millis(1000));
    std::fs::remove_file(fx.game_running_flag()).unwrap();
    anna.wait_line("The Sims 4 is not running any more.");
    // The host's own game.
    assert_eq!(host.count("The Sims 4 is not running"), 0);
    std::fs::remove_file(h.game_running_flag()).unwrap();
    host.wait_line("The Sims 4 is not running any more.");
    host.send_line("again");
    host.wait_line("The Sims 4 is being started through Steam.");
    assert_eq!(h.launches().len(), 1);
    assert_eq!(fx.launches().len(), 2);
    anna.stop();
    host.stop();
}
