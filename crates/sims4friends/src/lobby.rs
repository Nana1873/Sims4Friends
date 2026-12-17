//! The lobby as the launcher sees it: this player's own line, the text view
//! printed on every change, and the decisions that follow from a lobby
//! (whom the host's game waits for, when to lock automatically).

use sims4friends_doctor::packs::clean;
use sims4friends_lang::{received, t, wire};
use sims4friends_net::host::LOST_TEXT;
use sims4friends_proto::{Lobby, LobbyPlayer, LobbyReport, PlayerState, SaveRef, HOST_PEER};

use crate::packnames;

/// At most this many pack codes are named per player; the rest is a count.
const PACKS_SHOWN: usize = 3;

/// What this launcher knows about its own player. Turned into the
/// [`LobbyReport`] (client) or the host's own line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnLine {
    /// The shared save (or, with `--sync-mods`, the mods) is being fetched.
    pub syncing: bool,
    /// The host started the locked lobby.
    pub started: bool,
    /// The mod in the running game is connected.
    pub mod_connected: bool,
    /// The mod reports a loaded household.
    pub in_world: bool,
    /// The game was started but does not run.
    pub no_game: bool,
    /// The game was in the world of the running round.
    pub was_in_world: bool,
    /// The game left the world without travelling (main menu).
    pub left_world: bool,
    /// The game travels to the host's new lot: it counts as in the world, but is waited for.
    pub travelling: bool,
    /// Packs this player owns.
    pub packs: OwnPacks,
    /// SHA-256 of the shared save as it is in place here; empty if none.
    pub save_sha256: String,
    /// A short remark for the lobby in English (the others translate it),
    /// e.g. that the save is missing.
    pub note: String,
    /// Script mods the game here could not load. The others only hear how many.
    /// Stays when the game is closed (that is when the player replaces them);
    /// the next game start reports anew.
    pub failed_mods: Vec<String>,
}

/// The packs this player owns as far as known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnPacks {
    /// Packs the game itself reported at some time; `None` if it never did.
    pub confirmed: Option<Vec<String>>,
    /// Packs only known from their folders.
    pub guessed: Vec<String>,
}

impl OwnPacks {
    /// Everything that counts as owned, sorted.
    pub fn all(&self) -> Vec<String> {
        clean(&[self.confirmed.as_deref().unwrap_or_default(), self.guessed.as_slice()].concat())
    }

    /// `true` while part of it is only a guess.
    pub fn is_guess(&self) -> bool {
        self.confirmed.is_none() || !self.guessed.is_empty()
    }

    /// Packs the game had before and suddenly runs without although nobody
    /// switched them off: most of them at once. That is a problem with the
    /// installation, not a player who owns less than yesterday.
    pub fn sudden_loss(&self, reported: &[String], switched_off: &[String]) -> Vec<String> {
        let known = self.confirmed.as_deref().unwrap_or_default();
        let gone: Vec<String> = known.iter().filter(|p| !reported.contains(p) && !switched_off.contains(p)).cloned().collect();
        if gone.len() >= 5 && gone.len() * 2 >= known.len() { gone } else { Vec::new() }
    }

    /// The game reported `reported`, the packs it runs with, while
    /// `switched_off` were switched off for this start: those it cannot
    /// report. They stay owned, but only those it had reported before are
    /// confirmed. Anything else it did not report is not there.
    pub fn after_report(&self, reported: &[String], switched_off: &[String]) -> OwnPacks {
        let known = self.confirmed.as_deref().unwrap_or_default();
        let (mut confirmed, mut guessed) = (reported.to_vec(), Vec::new());
        for pack in clean(switched_off) {
            if known.contains(&pack) {
                confirmed.push(pack);
            } else if !reported.contains(&pack) {
                guessed.push(pack);
            }
        }
        OwnPacks { confirmed: Some(clean(&confirmed)), guessed }
    }
}

/// Comes first in the detail of a player whose game does not run. Sent and
/// compared in English; shown with [`received`].
// lang: "Game not running"
pub const NO_GAME: &str = "Game not running";
/// Shown for [`LobbyPlayer::left`], whatever the reason: closed, crashed, main
/// menu or connection lost (user, 17.12.: one state for all of it).
// lang: "Left the round"
const LEFT_ROUND: &str = "Left the round";
/// In the detail of a player whose packs are only known from the folders.
// lang: "Packs only guessed from the folders"
pub const PACKS_GUESSED: &str = "Packs only guessed from the folders";
/// The part of a detail about script mods the game could not load ends so.
const NOT_LOADED: &str = " did not load";

impl OwnLine {
    /// The one rule for having left the round: the game was in its world and
    /// is not any more. Nobody waits for it and everybody loads anew, because
    /// its world is not the round's any more.
    pub fn left(&self) -> bool {
        let playing = self.mod_connected && (self.in_world || self.travelling);
        self.was_in_world && !playing && (self.no_game || self.left_world)
    }

    /// The round is over: nothing of it counts for the next one.
    pub fn round_over(&mut self) {
        self.started = false;
        self.no_game = false;
        self.was_in_world = false;
    }

    /// Where this player stands. Being in the world counts first (that is
    /// what the host's game waits for), then fetching a save, then the game.
    pub fn state(&self) -> PlayerState {
        if self.mod_connected && (self.in_world || self.travelling) {
            PlayerState::InWorld
        } else if self.syncing {
            PlayerState::Syncing
        } else if self.mod_connected {
            PlayerState::InGame
        } else if self.started {
            PlayerState::Starting
        } else {
            PlayerState::Ready
        }
    }

    pub fn report(&self) -> LobbyReport {
        let failed = match self.failed_mods.len() {
            0 => String::new(),
            1 => wire!("1 mod did not load"),
            n => wire!("{n} mods did not load", n),
        };
        let mut detail: Vec<&str> = Vec::new();
        if self.no_game && !self.left() && self.state() == PlayerState::Starting {
            detail.push(NO_GAME);
        }
        if self.packs.is_guess() {
            detail.push(PACKS_GUESSED);
        }
        if !self.note.is_empty() {
            detail.push(&self.note);
        }
        if !failed.is_empty() {
            detail.push(&failed);
        }
        LobbyReport {
            state: self.state(),
            detail: detail.join("; "),
            packs: Some(self.packs.all()),
            save_sha256: self.save_sha256.clone(),
            left: self.left(),
            travelling: self.mod_connected && self.travelling,
        }
    }
}

fn rank(state: PlayerState) -> u8 {
    match state {
        PlayerState::Checking => 0,
        PlayerState::Syncing => 1,
        PlayerState::Ready => 2,
        PlayerState::Starting => 3,
        PlayerState::InGame => 4,
        PlayerState::InWorld => 5,
    }
}

/// `true` if `p` has the shared save (or none is offered).
pub fn has_save(p: &LobbyPlayer, save: Option<&SaveRef>) -> bool {
    match save {
        None => true,
        Some(s) => !s.sha256.is_empty() && p.save_sha256 == s.sha256,
    }
}

/// `true` if `p` is done with checking and fetching and has the shared save.
pub fn is_ready(p: &LobbyPlayer, save: Option<&SaveRef>) -> bool {
    rank(p.state) >= rank(PlayerState::Ready) && has_save(p, save)
}

/// Number of players other than the host who are ready (see [`is_ready`]).
pub fn ready_clients(lobby: &Lobby) -> usize {
    lobby.players.iter().filter(|p| p.id != HOST_PEER && is_ready(p, lobby.save.as_ref())).count()
}

/// The players the host's game has to wait for: everybody in the locked
/// lobby who is not in the world yet (after a travel: not again yet), also while
/// the connection is gone or the game does not come up (Steam asks, slow start). But not who left the round:
/// nobody waits for that (user, 15.12. to 17.12.); whoever comes back loads
/// anew anyway. Nobody while the lobby is open.
pub fn expected(lobby: &Lobby) -> Vec<u16> {
    if !lobby.locked {
        return Vec::new();
    }
    lobby
        .players
        .iter()
        .filter(|p| p.id != HOST_PEER && (p.state != PlayerState::InWorld || p.travelling) && !p.left)
        .map(|p| p.id)
        .collect()
}

/// The connection of `p` is gone (in a locked lobby its line stays).
pub fn is_lost(p: &LobbyPlayer) -> bool {
    p.detail == LOST_TEXT
}

/// Where `p` stands, in the language here.
pub fn status_text(p: &LobbyPlayer) -> String {
    if p.left && p.state != PlayerState::Syncing {
        received(LEFT_ROUND)
    } else if is_lost(p) {
        received(LOST_TEXT)
    } else if p.state == PlayerState::Starting && p.detail.starts_with(NO_GAME) {
        received(NO_GAME)
    } else {
        state_text(p.state)
    }
}

/// The rest of `p`'s detail, in the language here: without what
/// [`status_text`] says already.
pub fn remarks(p: &LobbyPlayer) -> String {
    let rest: Vec<&str> =
        p.detail.split("; ").filter(|part| ![NO_GAME, LOST_TEXT].contains(part) && !part.is_empty()).collect();
    detail_text(&rest.join("; "))
}

pub fn state_text(state: PlayerState) -> String {
    match state {
        PlayerState::Checking => t!("checking versions"),
        PlayerState::Syncing => t!("loading data"),
        PlayerState::Ready => t!("ready"),
        PlayerState::Starting => t!("starting the game"),
        PlayerState::InGame => t!("not in the household yet"),
        PlayerState::InWorld => t!("playing"),
    }
}

/// A player's detail in the language here: the parts are English texts.
pub fn detail_text(detail: &str) -> String {
    detail.split("; ").map(received).collect::<Vec<_>>().join("; ")
}

/// "2 mods did not load" if that is so for `p`, in the language here.
pub fn failed_mods(p: &LobbyPlayer) -> Option<String> {
    p.detail.split("; ").find(|part| part.ends_with(NOT_LOADED)).map(received)
}

/// "2 stay off (EP05, SP03)" for the packs `p` would lose under the plan.
fn pack_text(p: &LobbyPlayer, lobby: &Lobby) -> String {
    let (Some(owned), Some(plan)) = (&p.packs, &lobby.packs) else { return t!("unknown") };
    let lost = plan.disabled_for(owned);
    if lost.is_empty() {
        return t!("all on");
    }
    let mut named = lost.iter().take(PACKS_SHOWN).cloned().collect::<Vec<_>>().join(", ");
    if lost.len() > PACKS_SHOWN {
        named.push_str(", …");
    }
    match lost.len() {
        1 => t!("1 stays off ({named})", named),
        n => t!("{n} stay off ({named})", n, named),
    }
}

fn pad(text: &str, width: usize) -> String {
    let len = text.chars().count();
    format!("{text}{}", " ".repeat(width.saturating_sub(len)))
}

/// For the log once the lobby is locked: how many packs are on, and whose
/// missing packs switch others off for everybody.
pub fn pack_lines(lobby: &Lobby) -> Vec<String> {
    let Some(plan) = &lobby.packs else { return Vec::new() };
    let known: Vec<(&str, &Vec<String>)> =
        lobby.players.iter().filter_map(|p| Some((p.name.as_str(), p.packs.as_ref()?))).collect();
    let off = plan.disabled_for(&known.iter().flat_map(|(_, owned)| owned.iter().cloned()).collect::<Vec<_>>());
    let mut out = vec![t!("Packs synced: {on} on, {off} off.", on = plan.enabled.len(), off = off.len())];
    for (name, owned) in known {
        let missing: Vec<String> = off.iter().filter(|c| !owned.contains(c)).cloned().collect();
        if !missing.is_empty() {
            out.push(t!("  {name} does not have: {packs}", name, packs = packnames::list(&missing, missing.len())));
        }
    }
    out
}

/// The lobby as text: a headline and one line per player. `me` marks this
/// player's own line.
pub fn render(lobby: &Lobby, me: u16) -> Vec<String> {
    let mut head = if lobby.locked { t!("Lobby (locked)") } else { t!("Lobby (open)") };
    match &lobby.save {
        Some(s) => head.push_str(&t!(" · save {name}", name = if s.name.is_empty() { &s.slot } else { &s.name })),
        None => head.push_str(&t!(" · no save")),
    }
    match &lobby.packs {
        Some(plan) => {
            head.push_str(&t!(" · {count} packs for everybody", count = plan.enabled.len()));
            if !plan.complete {
                head.push_str(&t!(" (not known from everybody yet)"));
            }
        }
        None => head.push_str(&t!(" · packs not known yet")),
    }
    let label = |p: &LobbyPlayer| {
        let mut tags = Vec::new();
        if p.id == HOST_PEER {
            tags.push(t!("host"));
        }
        if p.id == me {
            tags.push(t!("you"));
        }
        if tags.is_empty() {
            p.name.clone()
        } else {
            format!("{} ({})", p.name, tags.join(", "))
        }
    };
    let state = |p: &LobbyPlayer| {
        let rest = remarks(p);
        if rest.is_empty() {
            status_text(p)
        } else {
            format!("{} – {}", status_text(p), rest)
        }
    };
    let name_width = lobby.players.iter().map(|p| label(p).chars().count()).max().unwrap_or(0);
    let state_width = lobby.players.iter().map(|p| state(p).chars().count()).max().unwrap_or(0);
    let pack_width = lobby.players.iter().map(|p| pack_text(p, lobby).chars().count()).max().unwrap_or(0);
    let mut out = vec![head];
    for p in &lobby.players {
        let mut line = t!(
            "  {name}  {state}  Packs: {packs}",
            name = pad(&label(p), name_width),
            state = pad(&state(p), state_width),
            packs = pad(&pack_text(p, lobby), pack_width)
        );
        if lobby.save.is_some() {
            line.push_str(&if has_save(p, lobby.save.as_ref()) { t!("  Save: yes") } else { t!("  Save: no") });
        }
        out.push(line.trim_end().to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sims4friends_proto::PackPlan;

    fn codes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    const SHA: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn player(id: u16, name: &str, state: PlayerState, packs: Option<&[&str]>, sha: &str) -> LobbyPlayer {
        LobbyPlayer {
            id,
            name: name.into(),
            state,
            detail: String::new(),
            packs: packs.map(codes),
            save_sha256: sha.into(),
            ..Default::default()
        }
    }

    fn lobby() -> Lobby {
        Lobby {
            players: vec![
                player(0, "Hosti", PlayerState::Ready, Some(&["EP01", "GP02", "SP03"]), SHA),
                player(1, "Anna", PlayerState::Syncing, Some(&["EP01", "GP02", "EP05", "FP01", "SP20", "SP30"]), ""),
                player(2, "Ben", PlayerState::InWorld, None, SHA),
            ],
            locked: false,
            save: Some(SaveRef { slot: "Slot_00000002".into(), name: String::new(), size: 10, sha256: SHA.into() }),
            packs: Some(PackPlan { enabled: codes(&["EP01", "GP02"]), complete: false }),
            started: false,
            reloading: false,
        }
    }

    #[test]
    fn own_state_follows_sync_start_and_mod() {
        let mut own = OwnLine::default();
        assert_eq!(own.state(), PlayerState::Ready);
        own.started = true;
        assert_eq!(own.state(), PlayerState::Starting);
        own.syncing = true;
        assert_eq!(own.state(), PlayerState::Syncing);
        own.syncing = false;
        own.mod_connected = true;
        assert_eq!(own.state(), PlayerState::InGame);
        own.in_world = true;
        assert_eq!(own.state(), PlayerState::InWorld);
        // A player in the world who fetches a newer save still counts as in the world.
        own.syncing = true;
        assert_eq!(own.state(), PlayerState::InWorld);
        // Leaving the world goes back.
        own.in_world = false;
        own.syncing = false;
        assert_eq!(own.state(), PlayerState::InGame);
        // A stale "in world" without a mod does not count.
        own.mod_connected = false;
        own.in_world = true;
        assert_eq!(own.state(), PlayerState::Starting);
    }

    #[test]
    fn the_log_names_whose_packs_are_missing() {
        let mut l = lobby();
        l.players[2].packs = Some(codes(&["EP01", "GP02", "SP03"]));
        l.players[1].packs = Some(codes(&["EP01", "GP02", "EP05"]));
        assert_eq!(
            pack_lines(&l),
            [
                "Packs synced: 2 on, 2 off.".to_string(),
                format!("  Hosti does not have: {}", packnames::name("EP05")),
                format!("  Anna does not have: {}", packnames::name("SP03")),
                format!("  Ben does not have: {}", packnames::name("EP05")),
            ]
        );
        l.players.iter_mut().for_each(|p| p.packs = Some(codes(&["EP01", "GP02"])));
        assert_eq!(pack_lines(&l), ["Packs synced: 2 on, 0 off."]);
    }

    #[test]
    fn report_carries_packs_save_and_remarks() {
        let own = OwnLine {
            packs: OwnPacks { confirmed: None, guessed: codes(&["EP01"]) },
            save_sha256: SHA.into(),
            note: "Save missing".into(),
            ..Default::default()
        };
        let r = own.report();
        assert_eq!(r.state, PlayerState::Ready);
        assert_eq!(r.packs, Some(codes(&["EP01"])));
        assert_eq!(r.save_sha256, SHA);
        assert_eq!(r.detail, "Packs only guessed from the folders; Save missing");
        let own = OwnLine { packs: OwnPacks { confirmed: Some(Vec::new()), guessed: Vec::new() }, ..Default::default() };
        assert_eq!(own.report().detail, "");
        assert_eq!(own.report().packs, Some(Vec::new()), "base game only is a known list");
        // On the way to the host's new lot: playing, but waited for.
        let own = OwnLine { mod_connected: true, travelling: true, ..Default::default() };
        assert!(own.state() == PlayerState::InWorld && own.report().travelling);
    }

    #[test]
    fn mods_that_did_not_load_are_counted_for_the_others() {
        let mut p = player(1, "Anna", PlayerState::InGame, Some(&[]), SHA);
        assert_eq!(failed_mods(&p), None);
        let mut own = OwnLine { note: "Save missing".into(), failed_mods: codes(&["a.ts4script"]), started: true, ..Default::default() };
        own.packs.confirmed = Some(Vec::new());
        own.no_game = true;
        p.detail = own.report().detail;
        assert_eq!(p.detail, "Game not running; Save missing; 1 mod did not load");
        assert_eq!(failed_mods(&p).as_deref(), Some("1 mod did not load"));
        own.failed_mods.push("b.ts4script".into());
        assert!(own.report().detail.ends_with("; 2 mods did not load"), "names stay here");
    }

    #[test]
    fn packs_switched_off_for_this_start_stay_owned() {
        // The game started without SP03 reports only the rest.
        let known = OwnPacks { confirmed: Some(codes(&["EP01", "GP02", "SP03"])), guessed: Vec::new() };
        assert_eq!(known.after_report(&codes(&["GP02", "EP01"]), &codes(&["SP03"])), known);
        assert!(!known.is_guess());
        // A pack it lacks although nobody switched it off is gone.
        assert_eq!(known.after_report(&codes(&["EP01", "junk"]), &[]).all(), codes(&["EP01"]));
    }

    #[test]
    fn losing_most_packs_at_once_is_suspicious() {
        let known = OwnPacks { confirmed: Some(codes(&["EP01", "EP02", "EP03", "GP01", "GP02", "SP01"])), guessed: Vec::new() };
        assert_eq!(known.sudden_loss(&codes(&["EP01"]), &[]), codes(&["EP02", "EP03", "GP01", "GP02", "SP01"]));
        assert!(known.sudden_loss(&codes(&["EP01"]), &codes(&["GP02"])).is_empty(), "four of six, one switched off");
        assert!(known.sudden_loss(&codes(&["EP01", "EP02", "EP03", "GP01"]), &[]).is_empty());
        assert!(OwnPacks::default().sudden_loss(&[], &[]).is_empty(), "nothing known yet");
    }

    #[test]
    fn a_guess_is_confirmed_only_by_the_game() {
        let guess = OwnPacks { confirmed: None, guessed: codes(&["EP01", "GP02", "SP03"]) };
        assert!(guess.is_guess());
        // GP02 was switched off, SP03 turns out not to be unlocked.
        let own = guess.after_report(&codes(&["EP01"]), &codes(&["GP02"]));
        assert_eq!(own, OwnPacks { confirmed: Some(codes(&["EP01"])), guessed: codes(&["GP02"]) });
        assert!(own.is_guess());
        assert_eq!(own.all(), codes(&["EP01", "GP02"]));
        // Still off in the next round: still a guess. Then it runs.
        assert_eq!(own.after_report(&codes(&["EP01"]), &codes(&["GP02"])), own);
        let own = own.after_report(&codes(&["EP01", "GP02"]), &[]);
        assert_eq!(own, OwnPacks { confirmed: Some(codes(&["EP01", "GP02"])), guessed: Vec::new() });
    }

    #[test]
    fn only_who_was_in_the_world_can_leave_the_round() {
        // Never got there: not up yet, or in the main menu on the way in.
        let own = OwnLine { started: true, no_game: true, left_world: true, ..Default::default() };
        assert!(!own.report().left && own.report().detail.starts_with(NO_GAME));
        // Was there: closed, or back in the main menu.
        let closed = OwnLine { started: true, was_in_world: true, no_game: true, ..Default::default() };
        assert!(closed.report().left && !closed.report().detail.contains(NO_GAME));
        let mut menu = OwnLine { mod_connected: true, was_in_world: true, left_world: true, ..Default::default() };
        assert!(menu.report().left);
        // Still so while it fetches the save for loading anew.
        menu.syncing = true;
        assert!(menu.report().left);
        menu.in_world = true;
        assert!(!menu.report().left);
        menu.in_world = false;
        menu.round_over();
        assert!(!menu.report().left);
    }

    #[test]
    fn expected_is_everybody_locked_in_who_is_not_in_the_world() {
        let mut l = lobby();
        assert!(expected(&l).is_empty(), "an open lobby waits for nobody");
        l.locked = true;
        l.players.push(LobbyPlayer { id: 4, name: "Lost".into(), detail: LOST_TEXT.into(), ..Default::default() });
        assert_eq!(expected(&l), vec![1, 4], "lost while loading: comes back and goes on");
        l.players[3].left = true;
        assert_eq!(expected(&l), vec![1], "left the round: the others go on");
        l.players.push(LobbyPlayer { id: 5, name: "Menu".into(), state: PlayerState::InGame, left: true, ..Default::default() });
        assert_eq!(expected(&l), vec![1]);
        // Not up yet at the first start: still waited for.
        l.players.push(LobbyPlayer {
            id: 6,
            name: "Slow".into(),
            state: PlayerState::Starting,
            detail: NO_GAME.into(),
            ..Default::default()
        });
        assert_eq!(expected(&l), vec![1, 6]);
    }

    #[test]
    fn ready_needs_the_shared_save() {
        let mut l = lobby();
        // Anna is still syncing; Ben is in the world with the save.
        assert_eq!(ready_clients(&l), 1);
        l.players[1].state = PlayerState::Ready;
        assert_eq!(ready_clients(&l), 1, "ready but without the save");
        l.players[1].save_sha256 = SHA.into();
        assert_eq!(ready_clients(&l), 2);
        // Without an offered save, the state alone counts.
        l.save = None;
        l.players[1].save_sha256.clear();
        assert_eq!(ready_clients(&l), 2);
        l.players[2].state = PlayerState::Checking;
        assert_eq!(ready_clients(&l), 1);
    }

    #[test]
    fn view_is_one_line_per_player() {
        let l = lobby();
        let text = render(&l, 1);
        assert_eq!(text.len(), 4, "{text:#?}");
        assert_eq!(text[0], "Lobby (open) · save Slot_00000002 · 2 packs for everybody (not known from everybody yet)");
        assert!(text[1].starts_with("  Hosti (host)  "), "{}", text[1]);
        assert!(text[1].contains("ready") && text[1].contains("Packs: 1 stays off (SP03)") && text[1].ends_with("Save: yes"), "{}", text[1]);
        assert!(text[2].starts_with("  Anna (you)"), "{}", text[2]);
        assert!(text[2].contains("loading data") && text[2].contains("Packs: 4 stay off (EP05, FP01, SP20, …)"), "{}", text[2]);
        assert!(text[2].ends_with("Save: no"), "{}", text[2]);
        assert!(text[3].contains("playing") && text[3].contains("Packs: unknown"), "{}", text[3]);
        // Columns line up.
        let col = |line: &str| line[..line.find("Packs:").unwrap()].chars().count();
        assert_eq!(col(&text[1]), col(&text[2]));
        assert_eq!(col(&text[2]), col(&text[3]));
    }

    #[test]
    fn view_without_save_or_packs_and_with_details() {
        let mut l = lobby();
        l.locked = true;
        l.save = None;
        l.packs = None;
        l.players[2].detail = LOST_TEXT.into();
        let text = render(&l, 0);
        assert_eq!(text[0], "Lobby (locked) · no save · packs not known yet");
        assert!(text[1].starts_with("  Hosti (host, you)"), "{}", text[1]);
        assert!(text.iter().all(|t| !t.contains("Save: ")), "{text:#?}");
        assert!(text[3].ends_with("Connection lost  Packs: unknown"), "{}", text[3]);
        l.players[2].left = true;
        assert!(render(&l, 0)[3].ends_with("Left the round  Packs: unknown"), "the connection says nothing more");
        let full = PackPlan { enabled: codes(&["EP01", "GP02", "SP03"]), complete: true };
        l.packs = Some(full);
        assert!(render(&l, 0)[1].contains("Packs: all on"));
        assert_eq!(render(&l, 0)[0], "Lobby (locked) · no save · 3 packs for everybody");
    }
}
