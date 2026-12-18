//! The window without a screen: made-up states are shown and operated through
//! the accessibility tree. With `SIMS4FRIENDS_PICTURES=<folder>` every view is also
//! written there as a picture.

use super::state::{Dialog, Gui, Session, SettingsDraft, Tab};
use super::{theme, view};
use crate::app::Globals;
use crate::config::Config;
use crate::ui::{Ask, Event, ModNews, Question};
use eframe::egui;
use egui_kittest::{kittest::Queryable, Harness};
use sims4friends_doctor::{Finding, Fix, Severity};
use sims4friends_net::discovery::{Announce, Found};
use sims4friends_proto::{Lobby, LobbyPlayer, PackPlan, PlayerState, Role, SaveRef, HOST_PEER};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const VERSION: &str = "1.126.88.1030";

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

struct Desk {
    _tmp: tempfile::TempDir,
    events: Sender<Event>,
    harness: Harness<'static, Gui>,
}

impl Desk {
    /// A window on a made-up installation with three saves.
    fn new(change: impl FnOnce(&mut Gui)) -> Desk {
        Desk::with_events(channel(), change)
    }

    fn with_events((events, rx): (Sender<Event>, Receiver<Event>), change: impl FnOnce(&mut Gui)) -> Desk {
        std::env::set_var(crate::system::ENV_SANDBOX, "1");
        let tmp = tempfile::tempdir().unwrap();
        let library = tmp.path().join("SteamLibrary");
        let (game, user) = (library.join("steamapps/common/The Sims 4"), tmp.path().join("The Sims 4"));
        // A stand-in, never run: the sandbox only notes down a game start.
        write(&library.join("steam.exe"), b"not a program");
        write(&library.join("steamapps/appmanifest_1222670.acf"), br#""AppState" { "appid" "1222670" "StateFlags" "4" "buildid" "1" }"#);
        write(&game.join("Game/Bin/Default.ini"), format!("[Version]\r\ngameversion = {VERSION}\r\n").as_bytes());
        write(&user.join("Options.ini"), b"[options]\r\nscriptmodsenabled = 1\r\nmodsdisabled = 0\r\n");
        for (n, size) in [(2, 2_400_000), (3, 1_100_000), (7, 900_000)] {
            write(&user.join(format!("saves/Slot_{n:08}.save")), &vec![0; size]);
        }
        let globals = Globals { game_dir: Some(game), user_dir: Some(user), ipc_port: Some(0), ..Globals::default() };
        let cfg = Config { name: "Anna".into(), ..Config::default() };
        let mut gui = Gui::new(globals, cfg, rx, Arc::new(|| {}));
        gui.findings = Some(Vec::new());
        change(&mut gui);
        let mut fonts_set = false;
        let harness = Harness::builder().with_step_dt(0.25).with_size(egui::vec2(1120.0, 700.0)).build_state(
            move |ctx, gui: &mut Gui| {
                if !std::mem::replace(&mut fonts_set, true) {
                    theme::apply(ctx);
                    ctx.request_discard("fonts");
                    return;
                }
                view::show(gui, ctx);
            },
            gui,
        );
        let mut desk = Desk { _tmp: tmp, events, harness };
        desk.steps();
        desk
    }

    fn steps(&mut self) {
        self.harness.run_steps(4);
    }

    fn gui(&self) -> &Gui {
        self.harness.state()
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_role_and_label(egui::accesskit::Role::Button, label).click();
        self.steps();
    }

    /// A button that is there and not greyed out.
    fn can_press(&self, label: &str) -> bool {
        self.harness.query_by_role_and_label(egui::accesskit::Role::Button, label).is_some_and(|b| !egui_kittest::kittest::NodeT::accesskit_node(&b).is_disabled())
    }

    fn shows(&self, text: &str) -> bool {
        self.harness.query_by_label(text).is_some()
    }

    /// Runs the window until `done`; what it showed last helps when it never is.
    fn until(&mut self, what: &str, done: impl Fn(&Desk) -> bool) {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            self.harness.state_mut().update();
            self.steps();
            if done(self) {
                return;
            }
            if let Some(Dialog::Message(_, text)) = &self.gui().dialog {
                panic!("{what}: {text}\n{}", self.gui().log.join("\n"));
            }
            assert!(Instant::now() < end, "{what} never happened\n{}", self.gui().log.join("\n"));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn picture(&mut self, name: &str) {
        if let Some(dir) = std::env::var_os("SIMS4FRIENDS_PICTURES") {
            self.harness.render().unwrap().save(Path::new(&dir).join(format!("{name}.png"))).unwrap();
        }
    }
}

fn packs(codes: &[&str]) -> Vec<String> {
    codes.iter().map(|c| c.to_string()).collect()
}

fn player(id: u16, name: &str, state: PlayerState, owned: &[&str], has_save: bool) -> LobbyPlayer {
    let save_sha256 = if has_save { "aa".into() } else { String::new() };
    LobbyPlayer { id, name: name.into(), state, detail: String::new(), packs: Some(packs(owned)), save_sha256, ..Default::default() }
}

fn lobby(locked: bool, states: [PlayerState; 3]) -> Lobby {
    Lobby {
        players: vec![
            player(HOST_PEER, "Anna", states[0], &["EP01", "EP05", "GP04"], true),
            player(1, "Ben", states[1], &["EP01", "EP05", "GP04", "EP04"], true),
            player(2, "Cem", states[2], &["EP01"], states[2] != PlayerState::Syncing),
        ],
        locked,
        save: Some(SaveRef { slot: "Slot_00000002".into(), name: String::new(), size: 2_400_000, sha256: "aa".into() }),
        packs: Some(PackPlan { enabled: packs(&["EP01"]), complete: true }),
        started: false,
        reloading: false,
    }
}

/// The host's round runs.
fn running(states: [PlayerState; 3]) -> Lobby {
    Lobby { started: true, ..lobby(true, states) }
}

fn session(role: Role, me: u16, lobby: Lobby) -> Session {
    let mut s = Session::new(role);
    s.me = me;
    s.lobby = Some(lobby);
    if role == Role::Host {
        s.addresses = vec![("LAN".into(), "192.168.1.20".into()), ("WireGuard".into(), "10.8.0.2".into())];
    }
    s
}

fn found(name: &str, ip: &str, version: &str) -> Found {
    let announce = Announce { name: name.into(), port: 47800, game_version: version.into(), players: 2 };
    Found { addr: crate::joining::parse_ip(ip).unwrap(), announce }
}

use PlayerState::*;

#[test]
fn start_view_chooses_a_save_and_a_host() {
    let mut desk = Desk::new(|g| {
        g.found = vec![found("Dana", "192.168.1.31", "1.127.10.1030"), found("Ben", "192.168.1.40", VERSION)];
    });
    desk.picture("start-host");
    desk.click("Slot_00000003");
    assert_eq!(desk.gui().save.as_deref(), Some("Slot_00000003"));

    desk.click("Join");
    assert!(desk.gui().tab == Tab::Join);
    desk.click("Ben");
    assert_eq!(desk.gui().cfg.join_addr, "192.168.1.40");
    assert!(!desk.shows("Dana has a newer version"));
    desk.click("Dana");
    assert!(desk.shows("Dana has a newer version"));
    desk.picture("start-join");
}

#[test]
fn lobby_of_the_host() {
    let mut desk = Desk::new(|g| g.session = Some(session(Role::Host, 0, lobby(false, [Ready, Ready, Syncing]))));
    assert!(desk.shows("2 of 3 ready") && desk.shows("YOUR ADDRESS") && desk.shows("Lock lobby"));
    assert!(desk.shows("Packs synced"));
    desk.picture("lobby-open");
    let g = desk.harness.state_mut();
    g.take(Event::Lobby { lobby: lobby(true, [Ready, Ready, Ready]), me: 0 });
    g.take(Event::Alert("Ben lost the connection.".into()));
    g.take(Event::Line("Waiting for the start.".into()));
    desk.steps();
    assert!(desk.shows("Start game") && desk.shows("Unlock") && !desk.shows("YOUR ADDRESS"));
    assert!(desk.shows("Seasons, Vampires are off this time"));
    desk.picture("lobby-locked");
    desk.click("×");
    assert!(!desk.shows("Ben lost the connection."));

    desk.harness.state_mut().take(Event::Lobby { lobby: running([InWorld, InWorld, InGame]), me: 0 });
    desk.steps();
    assert!(desk.shows("Game paused, waiting for Cem") && !desk.can_press("Resync save"));
    desk.click("⏵ Log");
    desk.picture("session-running");
    desk.click("End session");
    assert!(desk.shows("End the session?"));
    desk.picture("end-session");
    desk.click("Cancel");
    assert!(desk.gui().dialog.is_none());
}

#[test]
fn lobby_of_a_joining_player() {
    let mut desk = Desk::new(|g| {
        let mut s = session(Role::Client, 2, lobby(false, [Ready, Ready, Syncing]));
        s.progress = Some((crate::ui::SAVE_PROGRESS.into(), 1_000_000, 2_400_000));
        s.mods = Some(ModNews {
            missing: packs(&["hair/long.package"]),
            extra: packs(&["UI/uicheats.ts4script", "bed.package"]),
            ..ModNews::default()
        });
        g.session = Some(s);
    });
    assert!(desk.shows("loading the save, 41%") && desk.shows("Only you have 2 mods") && desk.shows("1 mod differs from the host"));
    assert!(desk.shows("Leave") && !desk.shows("Lock lobby"));
    desk.picture("lobby-player");
}

#[test]
fn mods_that_did_not_load_are_named_here_and_counted_for_others() {
    let mut desk = Desk::new(|g| g.session = Some(session(Role::Host, 0, lobby(true, [InGame, InGame, InGame]))));
    assert!(!desk.shows("1 mod did not load") && !desk.shows("2 mods did not load"));
    let mut l = lobby(true, [InGame, InGame, InGame]);
    l.players[1].detail = "Save missing; 2 mods did not load".into();
    desk.harness.state_mut().take(Event::Lobby { lobby: l, me: 0 });
    desk.harness.state_mut().take(Event::FailedMods(packs(&["uicheats.ts4script"])));
    desk.steps();
    assert!(desk.shows("1 mod did not load") && desk.shows("uicheats.ts4script. An update for this version of the game may be needed."));
    // Of the others only how many, as a mark next to the name.
    assert!(desk.shows("2 mods did not load") && !desk.shows("Ben: 2 mods did not load"));
    desk.picture("mods-not-loaded");
    desk.harness.state_mut().take(Event::FailedMods(Vec::new()));
    desk.steps();
    assert!(!desk.shows("1 mod did not load"));
}

#[test]
fn questions_go_back_to_the_session() {
    let mut desk = Desk::new(|g| g.session = Some(session(Role::Client, 2, lobby(false, [Ready; 3]))));
    let (answer, rx) = channel();
    let ask = Ask::GameUpdate { have: VERSION.into(), want: "1.127.10.1030".into(), store: "Steam".into() };
    desk.harness.state_mut().take(Event::Question(Question { ask, answer }));
    desk.steps();
    desk.picture("update-warning");
    // A click next to the question is no answer.
    desk.harness.drag_at(egui::pos2(20.0, 400.0));
    desk.harness.drop_at(egui::pos2(20.0, 400.0));
    desk.steps();
    assert!(rx.try_recv().is_err() && desk.gui().question.is_some());
    desk.click("Back up and update");
    assert_eq!(rx.try_recv(), Ok(true));
    // The second click of a double click does not answer the next question.
    let (answer, rx) = channel();
    let ask = Ask::Plain { title: "Installation".into(), text: "Rule missing.".into(), yes: "Run".into() };
    desk.harness.state_mut().take(Event::Question(Question { ask, answer }));
    desk.harness.run_steps(1);
    desk.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Run").click();
    desk.harness.run_steps(1);
    assert!(rx.try_recv().is_err());
    desk.steps();
    desk.click("Run");
    assert_eq!(rx.try_recv(), Ok(true));
    assert!(desk.gui().question.is_none());
}

/// A problem with the installation, and a full lobby.
#[test]
fn a_problem_and_a_full_lobby() {
    let mut desk = Desk::new(|g| {
        g.findings = Some(vec![Finding {
            id: "firewall.rule_missing",
            severity: Severity::Blocker,
            text: "rule missing".into(),
            fix: Some(Fix::AddFirewallRule { program: "sims4friends.exe".into(), replace: false }),
        }]);
    });
    assert!(desk.shows("Open lobby") && desk.shows("Fix") && desk.shows("Without it the others may not find or reach you. Windows will ask."));
    desk.picture("start-problem");
    // Whoever joins needs no rule, but no other multiplayer mod either.
    desk.click("Join");
    assert!(!desk.shows("Fix"));
    desk.harness.state_mut().findings.as_mut().unwrap().push(Finding {
        id: "conflict.multiplayer_mod",
        severity: Severity::Blocker,
        text: "another mod".into(),
        fix: None,
    });
    desk.steps();
    assert!(desk.shows("Fix") && desk.shows("Two at once get in each other's way. It is moved aside, not deleted."));
    desk.picture("join-problem");
    desk.click("Host a game");
    assert!(desk.shows("Fix all"));
    desk.picture("start-problems");
    // The button does it, and the dialog shows what came of it.
    desk.click("Fix all");
    assert!(matches!(desk.gui().dialog, Some(Dialog::Checks)));
    desk.harness.state_mut().dialog = None;
    let mut l = lobby(true, [Ready, Ready, Syncing]);
    for (n, name) in ["Dana", "Eve", "Finn", "Gus", "Hana", "Ivo"].into_iter().enumerate() {
        l.players.push(player(3 + n as u16, name, Ready, &["EP01", "EP05"], true));
    }
    let mut s = session(Role::Host, HOST_PEER, l);
    s.mods = Some(ModNews { extra: packs(&["UI/uicheats.ts4script"]), ..ModNews::default() });
    desk.harness.state_mut().session = Some(s);
    desk.steps();
    assert!(desk.shows("Start game"));
    desk.picture("lobby-full");
}

#[test]
fn checks_and_settings() {
    let problem = |id, text: &str, fix| Finding { id, severity: Severity::Blocker, text: text.into(), fix: Some(fix) };
    let mut desk = Desk::new(|g| {
        g.findings = Some(vec![
            problem("sims4friends_mod.missing", "missing", Fix::InstallMod),
            problem("steam.update_pending", "An update for The Sims 4 is ready.", Fix::UpdateGame),
        ]);
        g.dialog = Some(Dialog::Checks);
    });
    assert!(desk.shows("Fix all"));
    assert_eq!(super::checks::fixable(desk.gui().findings.as_deref().unwrap()), vec![Fix::InstallMod]);
    desk.picture("checks");
    desk.click("Close");
    // The state at the lower end of the bar opens it again.
    desk.click("Check installation");
    assert!(matches!(desk.gui().dialog, Some(Dialog::Checks)));
    desk.click("Close");
    // Packs show as tiles in the settings.
    let g = desk.harness.state_mut();
    let game = g.globals.game_dir.clone().unwrap();
    for code in ["EP01", "EP05", "GP04", "SP18"] {
        std::fs::create_dir_all(game.join(code)).unwrap();
    }
    g.reload_saves();
    desk.click("Settings");
    assert!(matches!(&desk.gui().dialog, Some(Dialog::Settings(SettingsDraft { name, .. })) if name == "Anna"));
    assert!(desk.shows("Source code") && desk.shows("License (GPL 3.0 or later)") && desk.shows("Report a problem"));
    assert!(desk.shows("Seasons") && desk.shows("Paranormal Stuff"));
    desk.picture("settings");
}

#[test]
fn only_changed_folders_are_kept() {
    let mut desk = Desk::new(|g| g.open_settings());
    let other = tempfile::tempdir().unwrap();
    let g = desk.harness.state_mut();
    if let Some(Dialog::Settings(d)) = &mut g.dialog {
        d.name = "Berta".into();
    }
    g.save_settings();
    assert_eq!((g.cfg.name.as_str(), g.cfg.game_dir.as_str(), g.cfg.user_dir.as_str()), ("Berta", "", ""));
    g.open_settings();
    if let Some(Dialog::Settings(d)) = &mut g.dialog {
        d.user_dir = other.path().display().to_string();
    }
    g.save_settings();
    assert_eq!(g.cfg.game_dir, "");
    assert_eq!(g.cfg.user_dir, other.path().display().to_string());
    assert_eq!(g.globals.user_dir.as_deref(), Some(other.path()));
}

#[test]
fn the_host_lets_players_in() {
    let mut desk = Desk::new(|g| g.session = Some(session(Role::Host, 0, lobby(false, [Ready; 3]))));
    for (id, name) in [(4, "Finn"), (5, "Eve"), (6, "Dana")] {
        desk.harness.state_mut().take(Event::Knock { id, name: name.into(), address: "10.8.0.5".into() });
    }
    desk.steps();
    assert!(desk.shows("Finn wants to join"));
    desk.picture("admit");
    // Gave up meanwhile.
    desk.harness.state_mut().take(Event::KnockOver(4));
    desk.steps();
    desk.click("Turn away");
    assert!(desk.shows("Dana wants to join"));
    desk.steps();
    desk.click("Admit");
    assert!(desk.gui().session.as_ref().unwrap().knocks.is_empty() && !desk.shows("Admit"));
}

#[test]
fn the_save_is_offered_again_only_while_somebody_lacks_it_outside_a_round() {
    let missing = lobby(true, [Ready, Ready, Syncing]);
    let mut desk = Desk::new(|g| g.session = Some(session(Role::Host, HOST_PEER, missing)));
    desk.steps();
    assert!(desk.can_press("Resync save"));
    // In a running round the players get the host's state live.
    desk.harness.state_mut().take(Event::Lobby { lobby: running([Ready, Ready, Syncing]), me: HOST_PEER });
    desk.steps();
    assert!(desk.shows("Resync save") && !desk.can_press("Resync save"));
}

#[test]
fn a_player_does_not_restart_alone_in_the_middle_of_the_session() {
    // Closed after it was in the world: only loading anew together brings it back.
    let mut l = running([InWorld, Starting, Ready]);
    l.players[1].left = true;
    let mut desk = Desk::new(|g| g.session = Some(session(Role::Client, 1, l.clone())));
    desk.harness.state_mut().take(Event::NoGame(true));
    desk.steps();
    assert!(!desk.shows("Start again"), "restart button");
    assert!(desk.shows("You left the round. Once everybody has closed the game, the newest save is shared."), "hint");
    desk.picture("game-closed");
    // While everybody loads anew.
    l.reloading = true;
    desk.harness.state_mut().take(Event::Lobby { lobby: l.clone(), me: 1 });
    desk.steps();
    assert!(!desk.shows("Start again") && desk.shows("Everybody loads anew: quit the game without saving. Then the newest save is shared."));
    desk.picture("all-load-anew");
    // The round is over: the host starts again.
    l.started = false;
    l.reloading = false;
    l.players[1].left = false;
    desk.harness.state_mut().take(Event::Lobby { lobby: l, me: 1 });
    desk.steps();
    assert!(!desk.gui().session.as_ref().unwrap().started() && !desk.shows("Start again"));
}

#[test]
fn a_game_that_does_not_run_can_be_started_again() {
    let mut l = running([InWorld, Starting, Ready]);
    l.players[1].detail = crate::lobby::NO_GAME.into();
    let mut desk = Desk::new(|g| g.session = Some(session(Role::Client, 1, l)));
    desk.harness.state_mut().take(Event::NoGame(true));
    desk.steps();
    assert!(desk.shows("Start again") && desk.shows(&sims4friends_lang::received(crate::lobby::NO_GAME)) && desk.shows("The Sims 4 is not running"));
    desk.picture("game-not-running");
    desk.click("Start again");
    desk.harness.state_mut().take(Event::NoGame(false));
    desk.steps();
    assert!(!desk.shows("Start again"));
}

#[test]
fn events_arrive_through_the_channel() {
    let mut desk = Desk::new(|g| g.session = Some(Session::new(Role::Host)));
    desk.events.send(Event::Line("Hello".into())).unwrap();
    desk.harness.state_mut().update();
    assert_eq!(desk.gui().log, ["Hello"]);
}

/// A whole evening with two real sessions: each window runs in a process of
/// its own, because a launcher has only one window and one session.
#[test]
fn two_windows_play_together() {
    let dir = tempfile::tempdir().unwrap();
    let start = |role: &str| {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "gui::tests::one_window", "--ignored", "--nocapture"])
            .env("SIMS4FRIENDS_TEST_ROLE", role)
            .env("SIMS4FRIENDS_TEST_MEET", dir.path())
            .env(crate::system::ENV_SANDBOX, "1")
            .env("SIMS4FRIENDS_CONFIG", dir.path().join(format!("{role}.json")))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let (host, client) = (start("host"), start("client"));
    for (role, child) in [("client", client), ("host", host)] {
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{role}:\n{text}");
    }
}

#[test]
#[ignore = "started by two_windows_play_together"]
fn one_window() {
    let Some(meet) = std::env::var_os("SIMS4FRIENDS_TEST_MEET").map(std::path::PathBuf::from) else { return };
    let host = std::env::var("SIMS4FRIENDS_TEST_ROLE").unwrap() == "host";
    let (events, rx) = channel();
    crate::ui::attach_window(events.clone(), || {}, None);
    let mut desk = Desk::with_events((events, rx), |g| {
        g.port = Some(0);
        g.cfg.name = if host { "Anna" } else { "Ben" }.into();
        g.save = host.then(|| "Slot_00000002".to_string());
    });
    let players = |d: &Desk| d.gui().session.as_ref().and_then(|s| s.lobby.as_ref()).map_or(0, |l| l.players.len());
    let invitation = meet.join("address.txt");
    if host {
        desk.click("Open lobby");
        desk.until("the open lobby", |d| d.gui().session.as_ref().is_some_and(|s| !s.addresses.is_empty()) && players(d) == 1);
        let text = desk.gui().session.as_ref().unwrap().addresses[0].1.clone();
        std::fs::write(meet.join("half"), text).unwrap();
        std::fs::rename(meet.join("half"), &invitation).unwrap();
        desk.until("the question", |d| d.shows("Ben wants to join"));
        std::thread::sleep(Duration::from_millis(700));
        desk.steps();
        desk.click("Admit");
        desk.until("both ready", |d| players(d) == 2 && d.shows("2 of 2 ready"));
        desk.click("Lock lobby");
        desk.until("the locked lobby", |d| d.shows("Start game"));
        desk.click("Start game");
        desk.until("the start", |d| d.gui().session.as_ref().is_some_and(|s| s.started()));
        desk.until("Ben leaving", |d| d.shows("Connection lost"));
        desk.click("End session");
        desk.until("the start view", |d| d.gui().session.is_none());
        // Once more in the same window.
        desk.click("Open lobby");
        desk.until("the second lobby", |d| d.shows("1 of 1 ready"));
        desk.click("Close lobby");
        desk.until("the end", |d| d.gui().session.is_none());
    } else {
        desk.until("the invitation", |_| invitation.exists());
        desk.click("Join");
        let g = desk.harness.state_mut();
        g.cfg.join_addr = std::fs::read_to_string(&invitation).unwrap();
        g.join();
        desk.until("the lobby", |d| players(d) == 2);
        desk.until("the start", |d| d.gui().session.as_ref().is_some_and(|s| s.started()));
        desk.click("Leave");
        desk.click("Cancel");
        desk.harness.state_mut().leave(false);
        desk.until("the end", |d| d.gui().session.is_none());
        assert!(desk.gui().dialog.is_none());
    }
    for console in ["Ctrl+C", " --", "type ", "sims4friends ", "command"] {
        assert!(!desk.gui().log.iter().any(|l| l.contains(console)), "{console}: {:#?}", desk.gui().log);
    }
}

/// The language belongs to the whole process, so the German window runs in
/// one of its own. Its pictures go to the folder `de` below the others.
#[test]
fn the_window_speaks_german() {
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    if let Some(dir) = std::env::var_os("SIMS4FRIENDS_PICTURES") {
        let dir = Path::new(&dir).join("de");
        std::fs::create_dir_all(&dir).unwrap();
        cmd.env("SIMS4FRIENDS_PICTURES", dir);
    }
    let out = cmd.args(["--exact", "gui::tests::german_window", "--ignored", "--nocapture"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

#[test]
#[ignore = "started by the_window_speaks_german"]
fn german_window() {
    use sims4friends_lang::Language;
    let mut desk = Desk::new(|g| g.found = vec![found("Dana", "192.168.1.31", "1.127.10.1030")]);
    assert!(desk.shows("Open lobby"));
    // Chosen in the settings, it counts at once.
    let g = desk.harness.state_mut();
    g.open_settings();
    if let Some(Dialog::Settings(d)) = &mut g.dialog {
        d.language = Language::German;
    }
    g.save_settings();
    g.findings = Some(Vec::new());
    assert_eq!(g.cfg.language, "de");
    desk.steps();
    assert!(desk.shows("Lobby öffnen") && desk.shows("Spiel gefunden"));
    desk.picture("start-host");
    let wrong = |id| Finding { id, severity: Severity::Blocker, text: String::new(), fix: None };
    desk.harness.state_mut().findings = Some(vec![wrong("conflict.multiplayer_mod"), wrong("firewall.rule_missing")]);
    desk.steps();
    assert!(desk.shows("Alle beheben"));
    desk.picture("start-problems");
    desk.harness.state_mut().findings = Some(Vec::new());
    desk.harness.state_mut().update = Some(crate::update::Release::example("0.9.0", "New"));
    desk.steps();
    desk.click("Neue Version 0.9.0");
    assert!(desk.shows("DE New") && desk.shows("Aktualisieren und neu starten"));
    desk.picture("new-version");
    desk.click("Abbrechen");
    desk.harness.state_mut().update = None;
    desk.click("Beitreten");
    desk.click("Dana");
    assert!(desk.shows("Dana hat eine neuere Version"));
    desk.picture("start-join");

    let mut l = running([InWorld, Starting, Ready]);
    l.players[1].detail = crate::lobby::NO_GAME.into();
    l.players[2].detail = sims4friends_net::host::LOST_TEXT.into();
    l.players[2].state = Checking;
    l.players[2].left = true;
    desk.harness.state_mut().session = Some(session(Role::Client, 1, l));
    desk.harness.state_mut().take(Event::NoGame(true));
    desk.steps();
    assert!(desk.shows("Spiel läuft nicht") && desk.shows("Hat die Runde verlassen") && desk.shows("Nochmal starten"));
    desk.picture("game-not-running");

    let mut s = session(Role::Client, 2, lobby(true, [Ready, Ready, Syncing]));
    s.progress = Some((crate::ui::SAVE_PROGRESS.into(), 1_000_000, 2_400_000));
    desk.harness.state_mut().session = Some(s);
    desk.steps();
    assert!(desk.shows("lädt Spielstand, 41 %") && desk.shows("Den Start löst der Host aus."));
    desk.picture("lobby-player");

    let mut l = lobby(true, [InGame, InGame, InGame]);
    l.players[1].detail = "3 mods did not load".into();
    desk.harness.state_mut().session = Some(session(Role::Host, 0, l));
    desk.harness.state_mut().take(Event::FailedMods(packs(&["uicheats.ts4script", "bed.ts4script"])));
    desk.steps();
    assert!(desk.shows("2 Mods wurden nicht geladen") && desk.shows("3 Mods wurden nicht geladen"));
    desk.picture("mods-not-loaded");

    desk.harness.state_mut().session = Some(session(Role::Host, 0, lobby(false, [Ready; 3])));
    desk.harness.state_mut().take(Event::Knock { id: 1, name: "Finn".into(), address: "10.8.0.5".into() });
    desk.steps();
    assert!(desk.shows("Finn möchte beitreten") && desk.shows("3 von 3 bereit") && desk.shows("Lobby sperren"));
    desk.picture("admit");
    desk.harness.state_mut().session = None;
    desk.harness.state_mut().dialog = Some(Dialog::Checks);
    desk.steps();
    assert!(desk.shows("Regel vorhanden") && !desk.shows("Neu prüfen"));
    desk.picture("checks");
    desk.harness.state_mut().open_settings();
    desk.steps();
    desk.picture("settings");
}

#[test]
fn a_new_version_is_offered_outside_a_session() {
    let mut desk = Desk::new(|g| g.update = Some(crate::update::Release::example("0.9.0", "New\n- Building for players.")));
    desk.picture("new-version-hint");
    desk.click("New version 0.9.0");
    assert!(desk.shows("Update and restart") && desk.shows("New\n- Building for players."));
    desk.picture("new-version");
    desk.click("Cancel");
    assert!(desk.gui().dialog.is_none() && desk.gui().installing.is_none() && desk.shows("New version 0.9.0"));

    // While it is fetched nothing else starts, and the program waits for it to end.
    let g = desk.harness.state_mut();
    g.installing = Some(Arc::default());
    g.installing.as_ref().unwrap().done.store(1_000_000, std::sync::atomic::Ordering::Relaxed);
    g.dialog = Some(Dialog::Update);
    assert!(!g.can_host());
    desk.steps();
    desk.picture("new-version-download");
    desk.click("Cancel");
    assert!(desk.gui().installing.as_ref().unwrap().stop.load(std::sync::atomic::Ordering::Relaxed));
    desk.harness.state_mut().leave(true);
    desk.harness.state_mut().update();
    assert!(!desk.gui().may_close);

    // Nothing about it in a lobby.
    let g = desk.harness.state_mut();
    (g.installing, g.dialog, g.quit) = (None, None, None);
    g.session = Some(session(Role::Host, 0, lobby(false, [Ready; 3])));
    desk.steps();
    assert!(!desk.shows("New version 0.9.0"));
}

#[test]
fn the_search_for_updates_can_be_switched_off() {
    let mut desk = Desk::new(|g| {
        g.update = Some(crate::update::Release::example("0.9.0", "New"));
        g.open_settings();
    });
    let text = "Look for new versions on GitHub at the start";
    desk.harness.get_by_role_and_label(egui::accesskit::Role::CheckBox, text).click();
    desk.steps();
    desk.click("Save settings");
    assert!(desk.gui().cfg.no_update_search && desk.gui().update.is_none());
}

#[test]
fn the_test_channel_is_switched_on_in_the_settings() {
    let mut desk = Desk::new(|g| g.open_settings());
    desk.harness.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Test channel for developers").click();
    desk.steps();
    desk.click("Save settings");
    // The session reads it from the saved settings (`App::new`), which the test sandbox leaves out.
    assert!(desk.gui().cfg.test_channel);
}
