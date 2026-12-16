//! Draws the window: start view (host / join), lobby, and the dialogs.

use super::checks;
use super::state::{packs_off, shown_address, Dialog, Folder, Gui, Session, Tab};
use super::theme::{self, Cell, Row, BAD, BODY, GOOD, LINE, MUTED, SMALL, TEXT, WARN};
use crate::packnames;
use crate::play::RESUME;
use crate::system::LauncherSystem;
use crate::ui::{size_text, Ask, SAVE_PROGRESS};
use crate::lobby;
use eframe::egui::{
    self, Align, CentralPanel, Context, Frame, Layout, Margin, Modal, RichText, ScrollArea, SidePanel, Stroke,
    TopBottomPanel, Ui, Vec2,
};
use sims4friends_doctor::System;
use sims4friends_lang::{in_game, t, ts, Language};
use sims4friends_proto::version::cmp_versions;
use sims4friends_proto::{Lobby, LobbyPlayer, PlayerState, Role, HOST_PEER};
use std::cmp::Ordering;
use std::time::SystemTime;

const SIDE: f32 = 410.0;
const EDGE: i8 = 18;
const SOURCE: &str = env!("CARGO_PKG_REPOSITORY");
const LICENSE: &str = "https://www.gnu.org/licenses/gpl-3.0.html";

pub fn show(gui: &mut Gui, ctx: &Context) {
    if gui.session.is_some() {
        session_view(gui, ctx);
    } else {
        start_view(gui, ctx);
    }
    dialogs(gui, ctx);
}

/// The window title for the current view.
pub fn window_title(gui: &Gui) -> String {
    let Some(s) = &gui.session else { return "Sims4Friends".into() };
    let what = match (s.role, s.started, s.locked()) {
        (_, true, _) => t!("Session running"),
        (Role::Client, ..) => match s.host_name() {
            Some(host) => t!("{host}’s lobby", host),
            None => t!("Join"),
        },
        (_, _, true) => t!("Lobby locked"),
        _ => "Lobby".to_string(),
    };
    format!("Sims4Friends – {what}")
}

fn bare(left: i8, right: i8, top: i8, bottom: i8) -> Frame {
    Frame::new().fill(theme::GROUND).inner_margin(Margin { left, right, top, bottom })
}

/// False for a moment after the thing called `key` changed to `value`: a double
/// click must not also press what took the place of the first button.
fn settled(ctx: &Context, key: &str, value: &str) -> bool {
    const WAIT: f64 = 0.6;
    let (id, now) = (egui::Id::new(("settled", key)), ctx.input(|i| i.time));
    let since = ctx.data_mut(|d| {
        let seen = d.get_temp_mut_or_insert_with(id, || (value.to_string(), now));
        if seen.0 != value {
            *seen = (value.to_string(), now);
        }
        seen.1
    });
    now - since >= WAIT
}

/// Places `add` at the right end of the row.
fn right(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.with_layout(Layout::right_to_left(Align::Center), add);
}

// --------------------------------------------------------------------- start

fn start_view(gui: &mut Gui, ctx: &Context) {
    TopBottomPanel::top("tabs").show_separator_line(false).frame(bare(EDGE, EDGE, 8, 0)).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 26.0;
            for (tab, text) in [(Tab::Host, ts!("Host a game")), (Tab::Join, ts!("Join"))] {
                let on = gui.tab == tab;
                let label = if on {
                    RichText::new(text).font(theme::bold(17.5)).color(TEXT)
                } else {
                    RichText::new(text).size(17.5).color(MUTED)
                };
                let r = ui.add(egui::Button::new(label).frame(false).min_size(Vec2::new(0.0, 44.0)));
                if on {
                    ui.painter().hline(r.rect.x_range(), r.rect.bottom() - 1.0, Stroke::new(3.0, GOOD));
                }
                if r.clicked() {
                    gui.tab = tab;
                }
            }
            right(ui, |ui| {
                if ui.add(egui::Button::new(theme::muted(ts!("Settings"))).frame(false)).clicked() {
                    gui.open_settings();
                }
                if let Some(new) = &gui.update {
                    ui.add_space(10.0);
                    let text = RichText::new(t!("New version {version}", version = &new.version)).color(GOOD);
                    if ui.add(egui::Button::new(text).frame(false)).clicked() {
                        gui.dialog = Some(Dialog::Update);
                    }
                }
            });
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.min_rect().bottom(), Stroke::new(1.0, LINE));
    });
    TopBottomPanel::bottom("ready").frame(bare(EDGE, EDGE, 4, 4)).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            let mut dots: Vec<(egui::Color32, String)> = match &gui.app {
                Ok(_) => checks::readiness(gui.findings.as_deref(), gui.tab == Tab::Host)
                    .into_iter()
                    .map(|(c, t)| (c, t.to_string()))
                    .collect(),
                Err(_) => vec![(BAD, t!("Game not found"))],
            };
            if let (Tab::Join, Some((name, Ordering::Less))) = (gui.tab, host_version(gui)) {
                if let Some(first) = dots.first_mut() {
                    *first = (WARN, t!("Game too old for {name}", name));
                }
            }
            for (color, text) in dots {
                theme::dot(ui, color, &text, TEXT);
            }
            right(ui, |ui| {
                if gui.app.is_ok() && ui.link(ts!("Check installation")).clicked() {
                    gui.open_checks();
                }
            });
        });
    });
    SidePanel::right("form")
        .exact_width(SIDE)
        .resizable(false)
        .show_separator_line(false)
        .frame(bare(0, EDGE, 14, 14))
        .show(ctx, |ui| {
            theme::card().show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                let width = ui.available_width();
                match gui.tab {
                    Tab::Host => host_form(gui, ui, width),
                    Tab::Join => join_form(gui, ui, width),
                }
            });
        });
    CentralPanel::default().frame(bare(EDGE, 14, 14, 14)).show(ctx, |ui| {
        list_card(ui, |ui| match gui.tab {
            Tab::Host => save_list(gui, ui),
            Tab::Join => host_list(gui, ui),
        });
    });
}

/// The big card on the left: fills the space and scrolls.
fn list_card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    theme::card().inner_margin(10).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, add);
    });
}

fn save_list(gui: &mut Gui, ui: &mut Ui) {
    let rows: Vec<Row> = gui
        .saves
        .iter()
        .map(|s| Row {
            cells: vec![Cell::Strong(gui.save_title(s).to_string()), Cell::Text(local_time(s.modified)), Cell::Text(size_text(s.size))],
            hint: format!("{}.save", s.slot),
        })
        .collect();
    let chosen = gui.saves.iter().position(|s| Some(&s.slot) == gui.save.as_ref());
    let head = [ts!("Save"), ts!("Changed"), ts!("Size")];
    if let Some(n) = theme::table(ui, "saves", &head, &[0.42, 0.36, 0.22], &rows, Some(chosen)) {
        gui.save = Some(gui.saves[n].slot.clone());
    }
    if rows.is_empty() {
        empty(ui, ts!("No save found"));
    }
}

/// The chosen host's name and how our game version compares to theirs.
fn host_version(gui: &Gui) -> Option<(String, Ordering)> {
    let found = gui.chosen_host()?;
    compare(gui, &found.announce.game_version).map(|o| (found.announce.name.clone(), o))
}

fn compare(gui: &Gui, theirs: &str) -> Option<Ordering> {
    let ours = gui.game_version();
    (!ours.is_empty() && !theirs.is_empty()).then(|| cmp_versions(ours, theirs))
}

fn host_list(gui: &mut Gui, ui: &mut Ui) {
    let rows: Vec<Row> = gui
        .found
        .iter()
        .map(|f| {
            let version = match compare(gui, &f.announce.game_version) {
                None => Cell::Text(t!("unknown")),
                Some(Ordering::Equal) => Cell::Dot(GOOD, t!("like yours")),
                Some(Ordering::Less) => Cell::Dot(WARN, t!("newer")),
                Some(Ordering::Greater) => Cell::Dot(WARN, t!("older")),
            };
            Row {
                cells: vec![
                    Cell::Strong(f.announce.name.clone()),
                    Cell::Text(shown_address(f)),
                    version,
                    Cell::Text(t!("{n} of {all}", n = f.announce.players, all = sims4friends_proto::MAX_CLIENTS + 1)),
                ],
                hint: f.announce.game_version.clone(),
            }
        })
        .collect();
    let chosen = gui.chosen_host().and_then(|c| gui.found.iter().position(|f| f.addr == c.addr));
    let head = [ts!("Found"), ts!("Address"), ts!("Version"), ts!("Players")];
    if let Some(n) = theme::table(ui, "hosts", &head, &[0.31, 0.28, 0.22, 0.19], &rows, Some(chosen)) {
        gui.choose_host(n);
    }
    if rows.is_empty() {
        empty(ui, if gui.searching { ts!("Searching") } else { ts!("No lobby found") });
    }
}

fn empty(ui: &mut Ui, text: &str) {
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.add(egui::Label::new(theme::muted(text)).wrap());
    });
}

/// The main button at the lower end of the form.
fn bottom_button(ui: &mut Ui, text: &str, enabled: bool, width: f32) -> bool {
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| theme::main_button(ui, text, enabled, width).clicked()).inner
}

/// A field with a button to its right; returns whether the button was clicked.
fn field_and_button(ui: &mut Ui, label: &str, value: &mut String, button: &str, width: f32) -> bool {
    let id = ui.label(theme::muted(label)).id;
    ui.horizontal(|ui| {
        let mut clicked = false;
        ui.allocate_ui_with_layout(Vec2::new(width, 40.0), Layout::right_to_left(Align::Center), |ui| {
            clicked = theme::button(ui, button).clicked();
            let rest = ui.available_width();
            theme::input(ui, value, rest).labelled_by(id);
        });
        clicked
    })
    .inner
}

fn host_form(gui: &mut Gui, ui: &mut Ui, width: f32) {
    let chosen = gui.saves.iter().find(|s| Some(&s.slot) == gui.save.as_ref());
    let save = chosen.map_or(ts!("no save"), |s| gui.save_title(s)).to_string();
    let mut facts = vec![(t!("Save"), save)];
    if !gui.game_version().is_empty() {
        facts.push((t!("Version"), gui.game_version().to_string()));
        facts.push((t!("Packs"), gui.own_pack_count().to_string()));
    }
    theme::title(ui, ts!("Your lobby"));
    theme::facts(ui, &facts);
    if bottom_button(ui, ts!("Open lobby"), gui.can_host(), width) {
        gui.host();
    }
}

fn join_form(gui: &mut Gui, ui: &mut Ui, width: f32) {
    if field_and_button(ui, ts!("IP address"), &mut gui.cfg.join_addr, ts!("Search"), width) {
        gui.search();
    }
    ui.checkbox(&mut gui.cfg.sync_mods, ts!("Copy missing mods from the host"));
    match host_version(gui) {
        Some((name, Ordering::Less)) => {
            let theirs = gui.chosen_host().map(|f| f.announce.game_version.clone()).unwrap_or_default();
            let text = t!("To join, your game has to be updated from {ours} to {theirs}.", ours = gui.game_version(), theirs);
            theme::note(ui, true, &t!("{name} has a newer version", name), &text);
        }
        Some((name, Ordering::Greater)) => {
            let text = t!("{name} has to update the game first.", name);
            theme::note(ui, true, &t!("{name} has an older version", name), &text);
        }
        _ => {}
    }
    if bottom_button(ui, ts!("Join"), gui.can_join(), width) {
        gui.join();
    }
}

// --------------------------------------------------------------------- lobby

fn session_view(gui: &mut Gui, ctx: &Context) {
    TopBottomPanel::bottom("actions").show_separator_line(false).frame(bare(EDGE, EDGE, 0, 14)).show(ctx, |ui| {
        log_line(gui, ui);
        ui.horizontal(|ui| actions(gui, ui));
    });
    SidePanel::right("facts")
        .exact_width(SIDE)
        .resizable(false)
        .show_separator_line(false)
        .frame(bare(0, EDGE, 14, 10))
        .show(ctx, |ui| {
            let Some(s) = &gui.session else { return };
            ScrollArea::vertical().show(ui, |ui| {
                if s.role == Role::Host && !s.locked() && !s.addresses.is_empty() {
                    addresses(s, ui);
                    ui.add_space(4.0);
                }
                theme::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    theme::title(ui, ts!("This session"));
                    theme::facts(ui, &session_facts(s));
                });
            });
        });
    CentralPanel::default().frame(bare(EDGE, 14, 14, 10)).show(ctx, |ui| {
        list_card(ui, |ui| {
            let last = gui.log.last().cloned();
            let Some(s) = &mut gui.session else { return };
            match &s.lobby {
                Some(l) => {
                    let rows: Vec<Row> = l.players.iter().map(|p| player_row(p, l, s)).collect();
                    let head = [ts!("Player"), ts!("Status"), ts!("Save"), ts!("Packs off")];
                    ui.scope(|ui| theme::table(ui, "players", &head, &[0.25, 0.30, 0.17, 0.28], &rows, None));
                }
                None => empty(ui, last.as_deref().unwrap_or(ts!("Preparing"))),
            }
            progress(s, ui);
            ui.add_space(8.0);
            notes(s, ui);
        });
    });
}

/// What the other players type in if the search does not find this lobby.
fn addresses(s: &Session, ui: &mut Ui) {
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::title(ui, ts!("Your address"));
        for (kind, address) in &s.addresses {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(88.0, 22.0), egui::Sense::hover());
                ui.new_child(egui::UiBuilder::new().max_rect(rect)).label(theme::muted(kind));
                ui.label(address);
                right(ui, |ui| {
                    if theme::button(ui, ts!("Copy")).clicked() {
                        ui.ctx().copy_text(address.clone());
                    }
                });
            });
        }
    });
}

fn session_facts(s: &Session) -> Vec<(String, String)> {
    let Some(l) = &s.lobby else { return Vec::new() };
    let save = l.save.as_ref().map_or(t!("no save"), |x| if x.name.is_empty() { x.slot.clone() } else { x.name.clone() });
    let mut out = vec![(t!("Save"), save)];
    match &l.packs {
        Some(plan) => {
            out.push((t!("Packs on"), plan.enabled.len().to_string()));
            out.push((t!("Packs off"), packnames::list(&s.packs_off(), 6)));
        }
        None => out.push((t!("Packs"), t!("not known yet"))),
    }
    out
}

fn player_row(p: &LobbyPlayer, l: &Lobby, s: &Session) -> Row {
    let tags: Vec<&str> =
        [(p.id == s.me).then_some(ts!("you")), (p.id == HOST_PEER).then_some(ts!("Host"))].into_iter().flatten().collect();
    let name = if tags.is_empty() { p.name.clone() } else { format!("{} ({})", p.name, tags.join(", ")) };
    let status = match (&s.progress, p.state) {
        (Some((what, done, total)), PlayerState::Syncing) if p.id == s.me && *total > 0 => {
            let percent = done * 100 / total;
            match what == SAVE_PROGRESS {
                true => t!("loading the save, {percent}%", percent),
                false => t!("loading mods, {percent}%", percent),
            }
        }
        // A player of the locked lobby who may come back.
        (_, PlayerState::Checking) if p.detail == sims4friends_net::host::LOST_TEXT => lobby::detail_text(&p.detail),
        (_, PlayerState::Starting) if p.detail.starts_with(lobby::NO_GAME) => lobby::detail_text(lobby::NO_GAME),
        (_, PlayerState::Starting) if p.detail.starts_with(lobby::GAME_CLOSED) => lobby::detail_text(lobby::GAME_CLOSED),
        (_, state) => lobby::state_text(state).to_string(),
    };
    // Once the game was started, being "ready" is no longer enough.
    let done = if s.started { p.state == PlayerState::InWorld } else { lobby::is_ready(p, l.save.as_ref()) };
    let save = match &l.save {
        None => ts!("no save"),
        save if lobby::has_save(p, save.as_ref()) => ts!("yes"),
        _ => ts!("no"),
    };
    let off = packs_off(Some(l), Some(p)).map_or(t!("unknown"), |off| packnames::list(&off, 2));
    Row {
        cells: vec![
            Cell::Strong(name),
            Cell::Dot(if done { GOOD } else { WARN }, status),
            Cell::Text(save.into()),
            Cell::Text(off),
        ],
        hint: lobby::detail_text(&p.detail),
    }
}

fn progress(s: &Session, ui: &mut Ui) {
    let Some((what, done, total)) = s.progress.as_ref().filter(|(_, _, total)| *total > 0) else { return };
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.label(if what == SAVE_PROGRESS { ts!("Save") } else { what.rsplit('/').next().unwrap_or(what) });
        right(ui, |ui| {
            ui.add_space(12.0);
            ui.label(theme::muted(t!("{n} of {all}", n = size_text(*done), all = size_text(*total))));
            let width = ui.available_width().max(40.0);
            let bar = egui::ProgressBar::new(*done as f32 / *total as f32);
            ui.add(bar.desired_width(width).desired_height(8.0).fill(theme::PROGRESS));
        });
    });
}

fn notes(s: &mut Session, ui: &mut Ui) {
    let mut seen = None;
    for (n, text) in s.alerts.iter().enumerate() {
        if theme::closable_note(ui, text) {
            seen = Some(n);
        }
    }
    if let Some(n) = seen {
        s.alerts.remove(n);
    }
    if s.no_game {
        let text = ts!("If Steam asks something, click “Continue” there. If Steam is updating the game, wait for it.");
        theme::note(ui, true, ts!("The Sims 4 is not running"), text);
    }
    let off = s.my_packs_off();
    if s.locked() && !s.started && !off.is_empty() {
        let head = match off.len() {
            1 => t!("{pack} is off this time", pack = packnames::name(&off[0])),
            n if n <= 3 => t!("{packs} are off this time", packs = packnames::list(&off, 3)),
            n => t!("{n} packs are off this time", n),
        };
        let text = ts!("Things from them can vanish from the save. A backup is made before the start.");
        theme::note(ui, true, &head, text);
    }
    let not_loaded = |n: usize| if n == 1 { t!("1 mod did not load") } else { t!("{n} mods did not load", n) };
    let update = ts!("An update for this version of the game may be needed.");
    if !s.failed_mods.is_empty() {
        let text = format!("{}. {update}", some_files(&s.failed_mods));
        theme::note(ui, true, &not_loaded(s.failed_mods.len()), &text);
    }
    for p in s.lobby.iter().flat_map(|l| &l.players).filter(|p| p.id != s.me) {
        if let Some(failed) = lobby::failed_mods(p) {
            theme::note(ui, true, &format!("{}: {failed}", p.name), "");
        }
    }
    let Some(m) = &s.mods else { return };
    if !m.extra.is_empty() {
        let text = t!("{files}. If there are errors in the game, take these out first.", files = some_files(&m.extra));
        let head = match m.extra.len() {
            1 => t!("Only you have 1 mod"),
            n => t!("Only you have {n} mods", n),
        };
        theme::note(ui, true, &head, &text);
    }
    let differing: Vec<String> = m.missing.iter().chain(&m.different).cloned().collect();
    if !differing.is_empty() {
        let head = match differing.len() {
            1 => t!("1 mod differs from the host"),
            n => t!("{n} mods differ from the host", n),
        };
        if m.copying {
            theme::note(ui, false, &head, ts!("They are being copied from the host."));
        } else {
            let text = t!("{files}. This can cause errors in the game.", files = some_files(&differing));
            theme::note(ui, true, &head, &text);
        }
    }
}

/// The first few file names without their folders.
fn some_files(paths: &[String]) -> String {
    let names: Vec<&str> = paths.iter().take(3).map(|p| p.rsplit('/').next().unwrap_or(p)).collect();
    match paths.len().saturating_sub(3) {
        0 => names.join(", "),
        more => t!("{names} and {more} more", names = names.join(", "), more),
    }
}

fn log_line(gui: &mut Gui, ui: &mut Ui) {
    if gui.log_open {
        theme::card().fill(theme::GROUND).inner_margin(12).show(ui, |ui| {
            ScrollArea::vertical().max_height(170.0).auto_shrink([false, true]).stick_to_bottom(true).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for line in &gui.log {
                    ui.add(egui::Label::new(theme::muted(line.as_str()).size(SMALL)).wrap());
                }
            });
        });
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 30.0;
        ui.spacing_mut().button_padding.x = 0.0;
        let arrow = format!("{} {}", if gui.log_open { "⏷" } else { "⏵" }, ts!("Log"));
        if ui.add(egui::Button::new(theme::muted(arrow).size(SMALL)).frame(false)).clicked() {
            gui.log_open = !gui.log_open;
        }
        if !gui.log_open {
            if let Some(last) = gui.log.last() {
                ui.add(egui::Label::new(theme::muted(last.as_str()).size(SMALL)).truncate());
            }
        }
    });
}

fn actions(gui: &mut Gui, ui: &mut Ui) {
    let Some(s) = &gui.session else { return };
    if s.leaving {
        ui.add_enabled(false, egui::Button::new(ts!("Closing")).min_size(Vec2::new(0.0, 40.0)));
        return;
    }
    let (host, locked, started, ready) = (s.role == Role::Host, s.locked(), s.started, s.lobby.is_some());
    let (status, warn) = status_text(s);
    let no_game = s.no_game;
    let reloading = !s.reload.is_empty() || s.lobby.as_ref().is_some_and(|l| l.reloading);
    // A player whose game was closed in the middle of the session does not
    // start it again alone: that would load the old state (everybody loads anew).
    let closed = !host && s.mine().is_some_and(|p| p.detail.starts_with(lobby::GAME_CLOSED));
    // Only while somebody still needs the save: in a running round the
    // players get the host's state live.
    let save_missing = host
        && (!started || reloading)
        && s.lobby.as_ref().is_some_and(|l| {
            l.players.iter().any(|p| {
                p.id != HOST_PEER
                    && p.detail != sims4friends_net::host::LOST_TEXT
                    && !lobby::has_save(p, l.save.as_ref())
            })
        });
    let leave = match (host, started) {
        (false, _) => ts!("Leave"),
        (true, true) => ts!("End session"),
        (true, false) => ts!("Close lobby"),
    };
    if theme::button(ui, leave).clicked() {
        gui.ask_to_leave(false);
    }
    if host && locked && theme::button(ui, ts!("Unlock")).clicked() {
        crate::ui::type_command("unlock");
    }
    if save_missing && theme::button(ui, ts!("Resync save")).clicked() {
        crate::ui::type_command("save");
    }
    right(ui, |ui| {
        if no_game && !reloading && !closed {
            if theme::main_button(ui, ts!("Start again"), true, 0.0).clicked() {
                crate::ui::type_command("again");
            }
        } else if host {
            let button = match (locked, started) {
                (false, _) => Some((theme::main_button(ui, ts!("Lock lobby"), ready, 0.0).clicked(), "lock")),
                (true, false) => Some((theme::main_button(ui, ts!("Start game"), true, 0.0).clicked(), "start")),
                (true, true) => None,
            };
            if let Some((clicked, command)) = button {
                if settled(ui.ctx(), "main", command) && clicked {
                    crate::ui::type_command(command);
                }
            }
        }
        ui.add(egui::Label::new(RichText::new(status).color(if warn { WARN } else { MUTED })).truncate());
    });
}

/// The sentence next to the buttons, and whether it is a warning.
fn status_text(s: &Session) -> (String, bool) {
    if !s.reload.is_empty() {
        return (format!("{}.", s.reload), false);
    }
    if s.role != Role::Host && s.lobby.as_ref().is_some_and(|l| l.reloading) {
        return (t!("Everybody loads anew: quit the game without saving. Then the newest save is shared."), true);
    }
    if s.role != Role::Host && s.mine().is_some_and(|p| p.detail.starts_with(lobby::GAME_CLOSED)) {
        return (t!("Game closed. Once everybody has closed it, the newest save is shared."), false);
    }
    let waiting = s.waiting_for();
    let (ready, all) = s.ready();
    if !waiting.is_empty() {
        return (t!("Game paused, waiting for {players}", players = waiting.join(", ")), true);
    }
    if s.lobby.is_none() {
        return (String::new(), false);
    }
    if s.started && s.no_game {
        return (String::new(), false);
    }
    if s.started {
        let load = |save: &str| match s.resume {
            true if crate::autoload::available() => t!("The household loads by itself ({save}).", save),
            true => t!("Click “{button}” in the game ({save}).", button = in_game(RESUME), save),
            false => t!("Load {save} in the game.", save),
        };
        let text = match (s.mine().map(|p| p.state), &s.load) {
            (Some(PlayerState::InWorld), _) | (_, None) => String::new(),
            (Some(PlayerState::InGame), Some(save)) => load(save),
            _ if s.steam_asks => t!("If Steam asks, click “Continue” there."),
            (_, Some(save)) => load(save),
        };
        return (text, false);
    }
    let text = match s.role {
        Role::Host => t!("{n} of {all} ready", n = ready, all),
        _ => t!("The host starts the game."),
    };
    (text, false)
}

// ------------------------------------------------------------------- dialogs

/// Returns true when the player clicked outside or pressed Escape.
fn modal(ctx: &Context, id: &str, width: f32, add: impl FnOnce(&mut Ui)) -> bool {
    let frame = Frame::new().fill(theme::GROUND).stroke(Stroke::new(1.0, theme::FIELD_LINE)).corner_radius(10).inner_margin(20);
    let width = width.min(ctx.content_rect().width() - 80.0);
    Modal::new(egui::Id::new(id))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width);
            add(ui);
        })
        .should_close()
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(theme::bold(20.0))).wrap());
    ui.add_space(2.0);
}

fn long_text(ui: &mut Ui, text: &str) {
    ScrollArea::vertical().max_height(320.0).show(ui, |ui| ui.add(egui::Label::new(text).wrap()));
    ui.add_space(8.0);
}

fn dialogs(gui: &mut Gui, ctx: &Context) {
    if gui.dialog.is_some() || gui.question.is_some() {
        settled(ctx, "knock", "");
    }
    match &gui.dialog {
        Some(Dialog::Settings(_)) => settings(gui, ctx),
        Some(Dialog::Checks) => checks_dialog(gui, ctx),
        Some(Dialog::Update) => update_dialog(gui, ctx),
        Some(Dialog::Message(head, text)) => {
            let (head, text, no_game) = (head.clone(), text.clone(), gui.app.is_err());
            let (mut close, mut open) = (false, false);
            let outside = modal(ctx, "message", 560.0, |ui| {
                heading(ui, &head);
                long_text(ui, &text);
                ui.horizontal(|ui| {
                    open = no_game && theme::button(ui, ts!("Settings")).clicked();
                    right(ui, |ui| close = theme::main_button(ui, ts!("Close"), true, 0.0).clicked());
                });
            });
            if open {
                gui.open_settings();
            } else if close || outside {
                gui.dialog = None;
            }
        }
        Some(Dialog::Leave { quit }) => {
            let quit = *quit;
            let host = gui.session.as_ref().is_some_and(|s| s.role == Role::Host);
            let (head, text, yes) = if host {
                (ts!("End the session?"), ts!("The connection to all players is closed."), ts!("End"))
            } else {
                (ts!("Leave the lobby?"), ts!("The connection to the host is closed."), ts!("Leave"))
            };
            match yes_no(ctx, "leave", head, yes, |ui| long_text(ui, text)) {
                Some(true) => gui.leave(quit),
                Some(false) => gui.dialog = None,
                None => {}
            }
        }
        None if gui.question.is_some() => question(gui, ctx),
        None => knock(gui, ctx),
    }
}

/// A question with "Cancel" and `yes`; `None` while open.
fn yes_no(ctx: &Context, id: &str, head: &str, yes: &str, add: impl FnOnce(&mut Ui)) -> Option<bool> {
    let mut answer = None;
    let outside = choice(ctx, id, head, yes, &mut answer, add);
    answer.or(outside.then_some(false))
}

/// The same, but tells clicks next to it (the result) from the buttons.
fn choice(
    ctx: &Context,
    id: &str,
    head: &str,
    yes: &str,
    answer: &mut Option<bool>,
    add: impl FnOnce(&mut Ui),
) -> bool {
    modal(ctx, id, 600.0, |ui| {
        heading(ui, head);
        add(ui);
        ui.horizontal(|ui| {
            right(ui, |ui| {
                if theme::main_button(ui, yes, true, 0.0).clicked() {
                    *answer = Some(true);
                }
                if theme::button(ui, ts!("Cancel")).clicked() {
                    *answer = Some(false);
                }
            })
        });
    })
}

/// Somebody wants to join the lobby.
fn knock(gui: &mut Gui, ctx: &Context) {
    let Some((id, name, address)) = gui.session.as_ref().filter(|s| !s.leaving).and_then(|s| s.knocks.first().cloned()) else {
        // Numbers start again with every lobby.
        settled(ctx, "knock", "");
        return;
    };
    let settled = settled(ctx, "knock", &id.to_string());
    let mut answer = None;
    modal(ctx, "knock", 520.0, |ui| {
        heading(ui, &t!("{name} wants to join", name));
        long_text(ui, &t!("Address {address}. Whoever joins gets your save.", address));
        ui.horizontal(|ui| {
            right(ui, |ui| {
                if theme::main_button(ui, ts!("Admit"), true, 0.0).clicked() {
                    answer = Some(true);
                }
                if theme::button(ui, ts!("Turn away")).clicked() {
                    answer = Some(false);
                }
            })
        });
    });
    if let Some(yes) = answer.filter(|_| settled) {
        gui.admit(yes);
    }
}

fn question(gui: &mut Gui, ctx: &Context) {
    let Some(q) = &gui.question else { return };
    // Only the buttons answer: a click next to it could be meant for something else.
    let settled = settled(ctx, "question", &gui.question_no.to_string());
    let mut answer = None;
    match q.ask.clone() {
        Ask::Plain { title, text, yes } => {
            choice(ctx, "question", &title, &yes, &mut answer, |ui| long_text(ui, &text));
        }
        Ask::GameUpdate { have, want, store } => {
            let head = t!("Update The Sims 4 through {store}?", store);
            let rows = [
                (ts!("Version"), t!("{have} to {want}. There is no way back afterwards.", have, want)),
                (
                    ts!("Mods and CC"),
                    t!("Can stop working after the update until there are new versions of them. Script mods above all."),
                ),
                (
                    ts!("Saves"),
                    t!("Are backed up first. What the new version saves, the old one no longer opens reliably."),
                ),
            ];
            choice(ctx, "update", &head, ts!("Back up and update"), &mut answer, |ui| {
                for (what, text) in rows {
                    ui.separator();
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().interact_size.y = 22.0;
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(116.0, 22.0), egui::Sense::hover());
                        ui.new_child(egui::UiBuilder::new().max_rect(rect))
                            .label(RichText::new(what).font(theme::bold(BODY)));
                        ui.add(egui::Label::new(text).wrap());
                    });
                }
                ui.add_space(10.0);
            });
        }
    }
    let answer = answer.filter(|_| settled);
    if let Some(yes) = answer {
        gui.answer(yes);
    }
}

fn settings(gui: &mut Gui, ctx: &Context) {
    enum Do {
        Save,
        Cancel,
        Search,
        Pick(Folder, String),
        Open(String),
    }
    let mut action = None;
    let packs = gui.own_pack_count();
    let current = gui.app.as_ref().ok().map(|a| a.install.game_dir.clone());
    let Some(Dialog::Settings(draft)) = &mut gui.dialog else { return };
    let outside = modal(ctx, "settings", 700.0, |ui| {
        heading(ui, ts!("Settings"));
        theme::field(ui, ts!("Your name"), &mut draft.name, 300.0);
        ui.horizontal(|ui| {
            ui.label(theme::muted(ts!("Language")));
            for l in Language::ALL {
                ui.radio_value(&mut draft.language, l, l.name());
            }
            right(ui, |ui| {
                ui.checkbox(&mut draft.update_search, ts!("Look for new versions on GitHub at the start"));
            });
        });
        ui.add_space(6.0);
        let game = std::path::PathBuf::from(draft.game_dir.trim());
        let user = std::path::PathBuf::from(draft.user_dir.trim());
        let game_state = match sims4friends_doctor::is_game_dir(&game) {
            // The packs are counted for the folder in use only.
            true if packs > 0 && current == Some(game) => (GOOD, t!("Game found, {packs} packs", packs)),
            true => (GOOD, t!("Game found")),
            false => (BAD, t!("The Sims 4 is not here")),
        };
        let user_state = match user.join("Options.ini").is_file() || user.join("saves").is_dir() {
            true => (GOOD, t!("Folder found")),
            false => (BAD, t!("No game data here")),
        };
        for (which, label, value, (color, state)) in [
            (Folder::Game, ts!("Game folder"), &mut draft.game_dir, game_state),
            (Folder::User, ts!("The Sims 4 folder in Documents"), &mut draft.user_dir, user_state),
        ] {
            let state: String = state;
            let id = ui
                .horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = 24.0;
                    let id = ui.label(RichText::new(label).font(theme::bold(BODY))).id;
                    right(ui, |ui| {
                        ui.label(RichText::new(state).color(color));
                    });
                    id
                })
                .inner;
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    if theme::button(ui, ts!("Change")).clicked() {
                        action = Some(Do::Pick(which, value.clone()));
                    }
                    let width = ui.available_width();
                    theme::input(ui, value, width).labelled_by(id);
                });
            });
            ui.add_space(6.0);
        }
        ui.horizontal(|ui| {
            if theme::button(ui, ts!("Search automatically")).clicked() {
                action = Some(Do::Search);
            }
            right(ui, |ui| {
                if theme::main_button(ui, ts!("Save settings"), true, 0.0).clicked() {
                    action = Some(Do::Save);
                }
                if theme::button(ui, ts!("Cancel")).clicked() {
                    action = Some(Do::Cancel);
                }
            });
        });
        ui.add_space(8.0);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(theme::muted(format!("Sims4Friends {}", env!("CARGO_PKG_VERSION"))));
            right(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                for (text, url) in [
                    (ts!("Report a problem"), format!("{SOURCE}/issues")),
                    (ts!("Source code"), SOURCE.to_string()),
                    (ts!("License (GPL 3.0 or later)"), LICENSE.to_string()),
                ] {
                    if ui.link(text).on_hover_text(&url).clicked() {
                        action = Some(Do::Open(url));
                    }
                }
            });
        });
        ui.label(theme::muted(ts!("Free software, without any warranty. Not by Electronic Arts or Maxis.")));
    });
    match action.or(outside.then_some(Do::Cancel)) {
        Some(Do::Save) => gui.save_settings(),
        Some(Do::Cancel) => gui.dialog = None,
        Some(Do::Search) => gui.search_folders(),
        Some(Do::Pick(which, start)) => gui.pick_folder(which, &start),
        Some(Do::Open(url)) => {
            if let Err(e) = LauncherSystem::from_env().open_url(&url) {
                log::warn!("{url} could not be opened: {e}");
            }
        }
        None => {}
    }
}

fn update_dialog(gui: &mut Gui, ctx: &Context) {
    let Some(new) = gui.update.clone() else { return };
    let size = new.zip_size;
    let head = t!("New version {version}", version = &new.version);
    if let Some(state) = &gui.installing {
        let done = state.done.load(std::sync::atomic::Ordering::Relaxed);
        let mut stop = false;
        // Stays until it is done: a click next to it means nothing.
        modal(ctx, "installing", 600.0, |ui| {
            heading(ui, &head);
            let text = match done < size {
                true => t!("{n} of {all}", n = size_text(done), all = size_text(size)),
                false => t!("Starting the new version"),
            };
            ui.label(theme::muted(text));
            let bar = egui::ProgressBar::new(done as f32 / size.max(1) as f32);
            ui.add(bar.desired_height(8.0).fill(theme::PROGRESS));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                right(ui, |ui| stop = done < size && theme::button(ui, ts!("Cancel")).clicked());
            });
        });
        if stop {
            gui.stop_installing();
        }
        return;
    }
    let answer = yes_no(ctx, "new-version", &head, ts!("Update and restart"), |ui| long_text(ui, new.news()));
    match answer {
        Some(true) => gui.install_update(),
        Some(false) => gui.dialog = None,
        None => {}
    }
}

fn checks_dialog(gui: &mut Gui, ctx: &Context) {
    let (mut close, mut again, mut fix) = (false, false, false);
    let outside = modal(ctx, "checks", 780.0, |ui| {
        heading(ui, ts!("Check installation"));
        let (Ok(app), Some(findings)) = (&gui.app, &gui.findings) else {
            ui.label(theme::muted(ts!("Checking")));
            return;
        };
        let rows: Vec<Row> = checks::rows(gui.game_version(), app.platform_text(), findings)
            .into_iter()
            .map(|c| Row {
                hint: c.detail.clone(),
                cells: vec![Cell::Strong(c.name), Cell::Dot(c.color, c.state.to_string()), Cell::Text(c.detail)],
            })
            .collect();
        let head = [ts!("Check"), ts!("Result"), ts!("Details")];
        ui.scope(|ui| theme::table(ui, "checks", &head, &[0.30, 0.18, 0.52], &rows, None));
        for text in &gui.fix_notes {
            theme::note(ui, true, text, "");
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            again = ui.add_enabled(!gui.checking, egui::Button::new(ts!("Check again"))).clicked();
            if gui.checking {
                ui.label(theme::muted(ts!("Checking")));
            }
            right(ui, |ui| {
                close = theme::button(ui, ts!("Close")).clicked();
                if !checks::fixable(findings).is_empty() {
                    fix = theme::main_button(ui, ts!("Fix all"), !gui.checking, 0.0).clicked();
                }
            });
        });
    });
    if fix {
        gui.fix_all();
    }
    if again {
        gui.check();
    }
    if close || outside {
        gui.dialog = None;
    }
}

/// "2026-12-13 20:55" (German: "13.12.2026 20:55") in local time.
fn local_time(time: SystemTime) -> String {
    super::system::local_time(time).map_or(String::new(), |[y, mo, d, h, mi]| match sims4friends_lang::current() {
        Language::English => format!("{y}-{mo:02}-{d:02} {h:02}:{mi:02}"),
        Language::German => format!("{d:02}.{mo:02}.{y} {h:02}:{mi:02}"),
    })
}
