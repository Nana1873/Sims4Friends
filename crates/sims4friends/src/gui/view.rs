//! Draws the window: a bar on the left, and next to it the start pages (host,
//! join, settings) or the lobby; the dialogs on top.

use super::checks;
use super::state::{packs_off, shown_address, Dialog, Folder, Gui, Session, Tab};
use super::theme::{self, Cell, Icon, Note, Row, BAD, BODY, EDGE, GOOD, LINE, MUTED, SMALL, SOFT, WARN};
use crate::packnames;
use crate::play::RESUME;
use crate::system::LauncherSystem;
use crate::ui::{size_text, Ask, SAVE_PROGRESS};
use crate::lobby;
use eframe::egui::{
    self, Align, CentralPanel, Color32, Context, Frame, Layout, Margin, Modal, RichText, ScrollArea, Sense, SidePanel, Stroke,
    TopBottomPanel, Ui, UiBuilder, Vec2, WidgetInfo, WidgetType,
};
use sims4friends_doctor::System;
use sims4friends_lang::{in_game, t, ts, Language};
use sims4friends_proto::version::cmp_versions;
use sims4friends_proto::{Lobby, LobbyPlayer, PlayerState, Role, HOST_PEER};
use std::cmp::Ordering;
use std::time::SystemTime;

const RAIL_WIDTH: f32 = 216.0;
/// The labels in front of the settings.
const LABELS: f32 = 190.0;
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
    format!("Sims4Friends – {}", session_title(s))
}

fn session_title(s: &Session) -> String {
    match (s.role, s.started, s.locked()) {
        (_, true, _) => t!("Session running"),
        (Role::Client, ..) => match s.host_name() {
            Some(host) => t!("{host}’s lobby", host),
            None => t!("Join"),
        },
        (_, _, true) => t!("Lobby locked"),
        _ => "Lobby".to_string(),
    }
}

fn rail_frame() -> Frame {
    Frame::new().fill(theme::RAIL).inner_margin(Margin { left: 12, right: 12, top: 18, bottom: 18 })
}

fn page_frame() -> Frame {
    Frame::new().fill(theme::GROUND).inner_margin(Margin { left: EDGE, right: EDGE, top: 22, bottom: 10 })
}

fn rail(ctx: &Context, add: impl FnOnce(&mut Ui)) {
    SidePanel::left("rail").exact_width(RAIL_WIDTH).resizable(false).frame(rail_frame()).show(ctx, |ui| {
        theme::logo(ui);
        ui.add_space(12.0);
        add(ui);
    });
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
    let settings = matches!(gui.dialog, Some(Dialog::Settings(_)));
    rail(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for (tab, icon, text) in [(Tab::Host, Icon::Host, ts!("Host a game")), (Tab::Join, Icon::Join, ts!("Join"))] {
            if theme::nav(ui, icon, text, !settings && gui.tab == tab, None).clicked() {
                gui.tab = tab;
                if settings {
                    gui.dialog = None;
                }
            }
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            installation(gui, ui, true);
            ui.add_space(6.0);
            if theme::nav(ui, Icon::Settings, ts!("Settings"), settings, None).clicked() && !settings {
                gui.open_settings();
            }
            if let Some(new) = &gui.update {
                let text = t!("New version {version}", version = &new.version);
                if theme::nav(ui, Icon::Update, &text, false, Some(GOOD)).clicked() {
                    gui.dialog = Some(Dialog::Update);
                }
            }
        });
    });
    if settings {
        settings_page(gui, ctx);
        return;
    }
    TopBottomPanel::bottom("bar").show_separator_line(false).frame(theme::bottom_bar()).show(ctx, |ui| {
        ui.horizontal(|ui| match gui.tab {
            Tab::Host => host_bar(gui, ui),
            Tab::Join => join_bar(gui, ui),
        });
    });
    CentralPanel::default().frame(page_frame()).show(ctx, |ui| match gui.tab {
        Tab::Host => {
            theme::page_title(ui, ts!("Host a game"), "");
            ui.add_space(12.0);
            ui.horizontal(|ui| labelled_field(ui, ts!("Your name"), &mut gui.cfg.name, 260.0, ""));
            ui.add_space(10.0);
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| save_list(gui, ui));
        }
        Tab::Join => join_page(gui, ui),
    });
}

/// The state of the installation at the lower end of the bar; outside a
/// session a click on it shows the details, and a button fixes what is wrong.
fn installation(gui: &mut Gui, ui: &mut Ui, start: bool) {
    let hosting = gui.session.as_ref().map_or(gui.tab == Tab::Host, |s| s.role == Role::Host);
    let mut dots: Vec<(Color32, String)> = match &gui.app {
        Ok(_) => checks::readiness(gui.findings.as_deref(), hosting).into_iter().map(|(c, t)| (c, t.to_string())).collect(),
        Err(_) => vec![(BAD, t!("Game not found"))],
    };
    let settings = matches!(gui.dialog, Some(Dialog::Settings(_)));
    if let (true, false, Tab::Join, Some((name, Ordering::Less))) = (start, settings, gui.tab, host_version(gui)) {
        if let Some(first) = dots.first_mut() {
            *first = (WARN, t!("Game too old for {name}", name));
        }
    }
    let bad = dots.iter().any(|(c, _)| *c == BAD);
    let trouble = bad || dots.iter().any(|(c, _)| *c == WARN);
    let fixable = start && trouble && gui.findings.as_deref().is_some_and(|f| !checks::fixable(f).is_empty());
    let card = match (bad, trouble) {
        (true, _) => theme::card().fill(Color32::from_rgb(0x33, 0x26, 0x2a)).stroke(Stroke::new(1.0, Color32::from_rgb(0x5c, 0x3a, 0x3a))),
        (_, true) => theme::card().fill(Color32::from_rgb(0x2c, 0x28, 0x20)).stroke(Stroke::new(1.0, Color32::from_rgb(0x4a, 0x3f, 0x2a))),
        _ => theme::card(),
    };
    let clickable = start && gui.app.is_ok();
    let mut fix = false;
    let sense = if clickable { Sense::click() } else { Sense::hover() };
    // The bar fills this end from the bottom up: the last line first.
    let shown = ui.scope_builder(UiBuilder::new().sense(sense), |ui| card.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.spacing_mut().interact_size.y = 22.0;
        if fixable {
            let width = ui.available_width();
            fix = theme::main_button(ui, ts!("Fix"), !gui.checking, width).clicked();
            ui.add_space(2.0);
        }
        for (color, text) in dots.iter().rev() {
            theme::dot_line(ui, *color, text);
        }
    }));
    if clickable {
        let response = shown.response;
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, ts!("Check installation")));
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.on_hover_text(ts!("Check installation")).clicked() && !fix {
            gui.dialog = None;
            gui.open_checks();
        }
    }
    if fix {
        gui.fix_notes.clear();
        gui.fix_all();
        gui.dialog = Some(Dialog::Checks);
    }
}

fn save_list(gui: &mut Gui, ui: &mut Ui) {
    let rows: Vec<Row> = gui
        .saves
        .iter()
        .map(|s| Row {
            cells: vec![Cell::Strong(gui.save_title(s).to_string()), Cell::Text(local_time(s.modified)), Cell::Soft(size_text(s.size))],
            hint: format!("{}.save", s.slot),
        })
        .collect();
    let chosen = gui.saves.iter().position(|s| Some(&s.slot) == gui.save.as_ref());
    let head = [ts!("Save"), ts!("Changed"), ts!("Size")];
    if let Some(n) = theme::table(ui, "saves", &head, &[0.48, 0.32, 0.20], &rows, Some(chosen)) {
        gui.save = Some(gui.saves[n].slot.clone());
    }
    if rows.is_empty() {
        empty(ui, ts!("No save found"));
    }
}

fn host_bar(gui: &mut Gui, ui: &mut Ui) {
    let chosen = gui.saves.iter().find(|s| Some(&s.slot) == gui.save.as_ref());
    let save = chosen.map_or(ts!("no save"), |s| gui.save_title(s)).to_string();
    let mut facts = vec![(t!("Save"), save)];
    if !gui.game_version().is_empty() {
        facts.push((t!("Version"), gui.game_version().to_string()));
        facts.push((t!("Packs"), gui.own_pack_count().to_string()));
    }
    let enabled = gui.can_host();
    right(ui, |ui| {
        if theme::main_button(ui, ts!("Open lobby"), enabled, 0.0).clicked() {
            gui.host();
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| theme::facts(ui, &facts));
    });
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

fn join_page(gui: &mut Gui, ui: &mut Ui) {
    theme::page_title(ui, ts!("Join"), "");
    ui.add_space(12.0);
    // Fields, button and check box line up at the bottom.
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 64.0), Layout::left_to_right(Align::Max), |ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        labelled_field(ui, ts!("Your name"), &mut gui.cfg.name, 180.0, "");
        labelled_field(ui, ts!("IP address"), &mut gui.cfg.join_addr, 200.0, ts!("The host's LAN or WireGuard address, as shown in their lobby."));
        if theme::button(ui, ts!("Search")).clicked() {
            gui.search();
        }
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 40.0), Layout::right_to_left(Align::Center), |ui| {
            theme::checkbox(ui, &mut gui.cfg.sync_mods, ts!("Copy missing mods from the host"))
                .on_hover_text(ts!("Mod files you lack or that differ from the host's are copied. Nothing is deleted."));
        });
    });
    ui.add_space(10.0);
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        host_list(gui, ui);
        let mut notes = Vec::new();
        match host_version(gui) {
            Some((name, Ordering::Less)) => {
                let theirs = gui.chosen_host().map(|f| f.announce.game_version.clone()).unwrap_or_default();
                let text = t!("To join, your game has to be updated from {ours} to {theirs}.", ours = gui.game_version(), theirs);
                notes.push(Note::warn(t!("{name} has a newer version", name), text));
            }
            Some((name, Ordering::Greater)) => {
                let text = t!("{name} has to update the game first.", name);
                notes.push(Note::warn(t!("{name} has an older version", name), text));
            }
            _ => {}
        }
        if !notes.is_empty() {
            ui.add_space(14.0);
            theme::notes(ui, "join", &notes);
        }
    });
}

/// A field with its label above it; in a row, the fields line up at the bottom.
fn labelled_field(ui: &mut Ui, label: &str, value: &mut String, width: f32, hint: &str) {
    ui.with_layout(Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 4.0;
        let id = ui.label(theme::muted(label).size(SMALL)).id;
        let field = theme::input(ui, value, width).labelled_by(id);
        if !hint.is_empty() {
            field.on_hover_text(hint);
        }
    });
}

fn host_list(gui: &mut Gui, ui: &mut Ui) {
    let rows: Vec<Row> = gui
        .found
        .iter()
        .map(|f| {
            let version = match compare(gui, &f.announce.game_version) {
                None => Cell::Soft(t!("unknown")),
                Some(Ordering::Equal) => Cell::Dot(GOOD, t!("like yours")),
                Some(Ordering::Less) => Cell::Dot(WARN, t!("newer")),
                Some(Ordering::Greater) => Cell::Dot(WARN, t!("older")),
            };
            Row {
                cells: vec![
                    Cell::Strong(f.announce.name.clone()),
                    Cell::Text(shown_address(f)),
                    version,
                    Cell::Soft(t!("{n} of {all}", n = f.announce.players, all = sims4friends_proto::MAX_CLIENTS + 1)),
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

fn join_bar(gui: &mut Gui, ui: &mut Ui) {
    let facts: Vec<(String, String)> = match gui.chosen_host() {
        Some(f) if !f.announce.game_version.is_empty() => {
            vec![(t!("Host"), f.announce.name.clone()), (t!("Version"), f.announce.game_version.clone())]
        }
        Some(f) => vec![(t!("Host"), f.announce.name.clone())],
        None => Vec::new(),
    };
    let enabled = gui.can_join();
    right(ui, |ui| {
        let join = theme::main_button(ui, ts!("Join"), enabled, 0.0);
        let join = if gui.cfg.join_addr.trim().is_empty() {
            join.on_disabled_hover_text(ts!("Enter the host's address or pick a lobby first."))
        } else {
            join
        };
        if join.clicked() {
            gui.join();
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| theme::facts(ui, &facts));
    });
}

fn empty(ui: &mut Ui, text: &str) {
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        ui.add(egui::Label::new(theme::muted(text)).wrap());
    });
}

// ------------------------------------------------------------------ settings

/// A line of the settings: the label in a column of its own.
fn form_row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui, egui::Id) -> R) -> R {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(LABELS, 40.0), Sense::hover());
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)));
        let id = child.add(egui::Label::new(theme::muted(label)).wrap()).id;
        ui.add_space(6.0);
        ui.vertical(|ui| add(ui, id)).inner
    })
    .inner
}

/// A line between the parts of the settings.
fn divider(ui: &mut Ui) {
    ui.add_space(6.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, LINE));
    ui.add_space(6.0);
}

fn settings_page(gui: &mut Gui, ctx: &Context) {
    enum Do {
        Save,
        Cancel,
        Search,
        Pick(Folder, String),
        Open(String),
    }
    let mut action = None;
    TopBottomPanel::bottom("settings-bar").show_separator_line(false).frame(theme::bottom_bar()).show(ctx, |ui| {
        ui.horizontal(|ui| {
            right(ui, |ui| {
                if theme::main_button(ui, ts!("Save settings"), true, 0.0).clicked() {
                    action = Some(Do::Save);
                }
                if theme::button(ui, ts!("Cancel")).clicked() {
                    action = Some(Do::Cancel);
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(RichText::new(format!("Sims4Friends {}", env!("CARGO_PKG_VERSION"))).font(theme::bold(SMALL)));
                        for (text, url) in [
                            (ts!("Report a problem"), format!("{SOURCE}/issues")),
                            (ts!("Source code"), SOURCE.to_string()),
                            (ts!("License (GPL 3.0 or later)"), LICENSE.to_string()),
                        ] {
                            ui.label(theme::muted("·").size(SMALL));
                            if ui.link(RichText::new(text).size(SMALL)).on_hover_text(&url).clicked() {
                                action = Some(Do::Open(url));
                            }
                        }
                    });
                    let notice = ts!("Free software, without any warranty. Not by Electronic Arts or Maxis.");
                    ui.add(egui::Label::new(RichText::new(notice).size(SMALL).color(SOFT)).wrap());
                });
            });
        });
    });
    let own = gui.own_packs().to_vec();
    let current = gui.app.as_ref().ok().map(|a| a.install.game_dir.clone());
    let Some(Dialog::Settings(draft)) = &mut gui.dialog else { return };
    CentralPanel::default().frame(page_frame()).show(ctx, |ui| {
        theme::page_title(ui, ts!("Settings"), "");
        ui.add_space(14.0);
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(760.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            form_row(ui, ts!("Language"), |ui, _| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;
                    for l in Language::ALL {
                        theme::radio(ui, &mut draft.language, l, l.name());
                    }
                });
            });
            form_row(ui, "", |ui, _| {
                theme::checkbox(ui, &mut draft.update_search, ts!("Look for new versions on GitHub at the start"))
                    .on_hover_text(ts!("Only asks GitHub for the newest version. Nothing is installed without your click."))
            });
            divider(ui);
            let game = std::path::PathBuf::from(draft.game_dir.trim());
            let user = std::path::PathBuf::from(draft.user_dir.trim());
            let packs = own.len();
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
                form_row(ui, label, |ui, id| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        right(ui, |ui| {
                            if theme::button(ui, ts!("Change")).clicked() {
                                action = Some(Do::Pick(which, value.clone()));
                            }
                            let width = ui.available_width();
                            theme::input(ui, value, width).labelled_by(id);
                        });
                    });
                    ui.label(RichText::new(state).size(SMALL).color(color));
                });
            }
            form_row(ui, "", |ui, _| {
                if theme::button(ui, ts!("Search automatically")).clicked() {
                    action = Some(Do::Search);
                }
            });
            if !own.is_empty() {
                divider(ui);
                ui.horizontal_top(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(LABELS, 24.0), Sense::hover());
                    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Min)));
                    child.label(theme::muted(ts!("Packs")));
                    child.label(packs.to_string());
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::splat(6.0);
                            for code in &own {
                                theme::pack_tile(ui, code, packnames::name(code), 44.0);
                            }
                        });
                    });
                });
            }
        });
    });
    match action {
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

// --------------------------------------------------------------------- lobby

fn session_view(gui: &mut Gui, ctx: &Context) {
    rail(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = 12.0;
        if let Some(s) = &gui.session {
            if s.role == Role::Host && !s.locked() && !s.addresses.is_empty() {
                addresses(s, ui);
            }
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                theme::card_title(ui, ts!("This session"));
                session_facts(s, ui);
            });
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| installation(gui, ui, false));
    });
    TopBottomPanel::bottom("actions").show_separator_line(false).frame(theme::bottom_bar()).show(ctx, |ui| {
        ui.horizontal(|ui| actions(gui, ui));
    });
    let log = Frame::new().fill(theme::GROUND).inner_margin(Margin { left: EDGE, right: EDGE, top: 4, bottom: 10 });
    TopBottomPanel::bottom("log").show_separator_line(false).frame(log).show(ctx, |ui| log_line(gui, ui));
    CentralPanel::default().frame(page_frame()).show(ctx, |ui| {
        let last = gui.log.last().cloned();
        let Some(s) = &mut gui.session else { return };
        let (ready, all) = s.ready();
        let beside = match s.role == Role::Host && !s.started && s.lobby.is_some() {
            true => t!("{n} of {all} ready", n = ready, all),
            false => String::new(),
        };
        theme::page_title(ui, &session_title(s), &beside);
        ui.add_space(12.0);
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            match &s.lobby {
                Some(l) => {
                    let rows: Vec<Row> = l.players.iter().map(|p| player_row(p, l, s)).collect();
                    let head = [ts!("Player"), ts!("Status"), ts!("Save"), ts!("Packs off")];
                    ui.scope(|ui| theme::table(ui, "players", &head, &[0.26, 0.32, 0.14, 0.28], &rows, None));
                }
                None => empty(ui, last.as_deref().unwrap_or(ts!("Preparing"))),
            }
            ui.add_space(14.0);
            notes(s, ui);
        });
    });
}

/// What the other players type in if the search does not find this lobby.
fn addresses(s: &Session, ui: &mut Ui) {
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        theme::card_title(ui, ts!("Your address"));
        for (kind, address) in &s.addresses {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(theme::muted(kind).size(13.0));
                    ui.label(address);
                });
                right(ui, |ui| {
                    if theme::icon_button(ui, Icon::Copy, ts!("Copy address")).clicked() {
                        ui.ctx().copy_text(address.clone());
                    }
                });
            });
        }
    });
}

fn session_facts(s: &Session, ui: &mut Ui) {
    let Some(l) = &s.lobby else { return };
    let save = l.save.as_ref().map_or(t!("no save"), |x| if x.name.is_empty() { x.slot.clone() } else { x.name.clone() });
    ui.add(egui::Label::new(RichText::new(save).font(theme::bold(BODY))).wrap());
    let lines = match &l.packs {
        Some(plan) => vec![
            format!("{}: {}", t!("Packs on"), plan.enabled.len()),
            format!("{}: {}", t!("Packs off"), packnames::list(&s.packs_off(), 6)),
        ],
        None => vec![format!("{}: {}", t!("Packs"), t!("not known yet"))],
    };
    for line in lines {
        ui.add(egui::Label::new(RichText::new(line).color(SOFT)).wrap());
    }
}

fn player_row(p: &LobbyPlayer, l: &Lobby, s: &Session) -> Row {
    let name = if p.id == HOST_PEER { format!("{} ({})", p.name, ts!("Host")) } else { p.name.clone() };
    // Once the game was started, being "ready" is no longer enough.
    let done = if s.started { p.state == PlayerState::InWorld } else { lobby::is_ready(p, l.save.as_ref()) };
    let status = match (&s.progress, p.state) {
        (Some((what, done, total)), PlayerState::Syncing) if p.id == s.me && *total > 0 => {
            let percent = done * 100 / total;
            let text = match what == SAVE_PROGRESS {
                true => t!("loading the save, {percent}%", percent),
                false => t!("loading mods, {percent}%", percent),
            };
            Cell::Bar(*done as f32 / *total as f32, text)
        }
        // A player of the locked lobby who may come back.
        (_, PlayerState::Checking) if p.detail == sims4friends_net::host::LOST_TEXT => {
            Cell::Dot(WARN, lobby::detail_text(&p.detail))
        }
        (_, PlayerState::Starting) if p.detail.starts_with(lobby::NO_GAME) => Cell::Dot(WARN, lobby::detail_text(lobby::NO_GAME)),
        (_, PlayerState::Starting) if p.detail.starts_with(lobby::GAME_CLOSED) => {
            Cell::Dot(WARN, lobby::detail_text(lobby::GAME_CLOSED))
        }
        (_, state) => Cell::Dot(if done { GOOD } else { WARN }, lobby::state_text(state).to_string()),
    };
    let save = match &l.save {
        None => Cell::Soft(t!("no save")),
        save if lobby::has_save(p, save.as_ref()) => Cell::Mark(true, t!("yes")),
        _ => Cell::Mark(false, t!("no")),
    };
    let off = match packs_off(Some(l), Some(p)) {
        None => Cell::Soft(t!("unknown")),
        Some(off) if off.is_empty() => Cell::Soft(t!("none")),
        Some(off) => Cell::Packs(off.iter().map(|c| (c.clone(), packnames::name(c).to_string())).collect()),
    };
    // Mods of another player the game could not load: a mark with the number.
    let name = match lobby::failed_mods(p).filter(|_| p.id != s.me) {
        Some(sentence) => {
            let count: String = sentence.chars().take_while(|c| c.is_ascii_digit()).collect();
            Cell::Marked(name, count, sentence)
        }
        None => Cell::Strong(name),
    };
    // That packs are only guessed is no news in the window.
    let shown: Vec<&str> = p.detail.split("; ").filter(|part| *part != lobby::PACKS_GUESSED).collect();
    let hint = lobby::detail_text(&shown.join("; "));
    Row { cells: vec![name, status, save, off], hint }
}

fn notes(s: &mut Session, ui: &mut Ui) {
    let mut list: Vec<Note> =
        s.alerts.iter().map(|text| Note { head: text.clone(), text: String::new(), warning: true, closable: true }).collect();
    if s.no_game {
        let text = ts!("If Steam asks something, click “Continue” there. If Steam is updating the game, wait for it.");
        list.push(Note::warn(ts!("The Sims 4 is not running"), text));
    }
    let off = s.my_packs_off();
    if s.locked() && !s.started && !off.is_empty() {
        let head = match off.len() {
            1 => t!("{pack} is off this time", pack = packnames::name(&off[0])),
            n if n <= 3 => t!("{packs} are off this time", packs = packnames::list(&off, 3)),
            n => t!("{n} packs are off this time", n),
        };
        list.push(Note::warn(head, ts!("Things from them can vanish from the save. A backup is made before the start.")));
    }
    if !s.failed_mods.is_empty() {
        let head = match s.failed_mods.len() {
            1 => t!("1 mod did not load"),
            n => t!("{n} mods did not load", n),
        };
        let text = format!("{}. {}", some_files(&s.failed_mods), ts!("An update for this version of the game may be needed."));
        list.push(Note::warn(head, text));
    }
    if let Some(m) = &s.mods {
        if !m.extra.is_empty() {
            let text = t!("{files}. If there are errors in the game, take these out first.", files = some_files(&m.extra));
            let head = match m.extra.len() {
                1 => t!("Only you have 1 mod"),
                n => t!("Only you have {n} mods", n),
            };
            list.push(Note::warn(head, text));
        }
        let differing: Vec<String> = m.missing.iter().chain(&m.different).cloned().collect();
        if !differing.is_empty() {
            let head = match differing.len() {
                1 => t!("1 mod differs from the host"),
                n => t!("{n} mods differ from the host", n),
            };
            if m.copying {
                list.push(Note::info(head, ts!("They are being copied from the host.")));
            } else {
                list.push(Note::warn(head, t!("{files}. This can cause errors in the game.", files = some_files(&differing))));
            }
        }
    }
    // The alerts come first, so the number is theirs.
    if let Some(n) = theme::notes(ui, "lobby", &list) {
        s.alerts.remove(n);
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
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 28.0;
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
    if gui.log_open {
        let frame = Frame::new().fill(Color32::from_rgb(0x10, 0x13, 0x18)).stroke(Stroke::new(1.0, LINE)).corner_radius(8);
        frame.inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
            ScrollArea::vertical().max_height(150.0).auto_shrink([false, true]).stick_to_bottom(true).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for line in &gui.log {
                    ui.add(egui::Label::new(theme::muted(line.as_str()).size(13.5)).wrap());
                }
            });
        });
    }
}

fn actions(gui: &mut Gui, ui: &mut Ui) {
    let Some(s) = &gui.session else { return };
    if s.leaving {
        ui.add_enabled(false, egui::Button::new(ts!("Closing")).min_size(Vec2::new(0.0, 44.0)));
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
    ui.spacing_mut().interact_size.y = 44.0;
    if theme::button(ui, leave).clicked() {
        gui.ask_to_leave(false);
    }
    if host && locked && theme::button(ui, ts!("Unlock")).clicked() {
        crate::ui::type_command("unlock");
    }
    // Always there for the host, so it is found when it is needed.
    if host {
        let why = match (started && !reloading, save_missing) {
            (_, true) => None,
            (true, false) => Some(ts!("In a running round the players get your state live.")),
            (false, false) => Some(ts!("The saves are in sync already.")),
        };
        let button = ui.add_enabled(why.is_none(), egui::Button::new(ts!("Resync save")).corner_radius(8).stroke(Stroke::NONE).min_size(Vec2::new(0.0, 40.0)));
        let button = match why {
            Some(why) => button.on_disabled_hover_text(why),
            None => button,
        };
        if button.clicked() {
            crate::ui::type_command("save");
        }
    }
    right(ui, |ui| {
        if no_game && !reloading && !closed {
            if theme::main_button(ui, ts!("Start again"), true, 0.0).on_hover_text(ts!("Starts The Sims 4 again through Steam.")).clicked() {
                crate::ui::type_command("again");
            }
        } else if host {
            let button = match (locked, started) {
                (false, _) => {
                    let lock = theme::main_button(ui, ts!("Lock lobby"), ready, 0.0)
                        .on_hover_text(ts!("Nobody else can join. Then you can start the game."))
                        .on_disabled_hover_text(ts!("Not everybody is ready yet."));
                    Some((lock.clicked(), "lock"))
                }
                (true, false) => {
                    let start = theme::main_button(ui, ts!("Start game"), true, 0.0);
                    Some((start.clicked(), "start"))
                }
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
    // The host sees how many are ready next to the title.
    match s.role {
        Role::Host => (String::new(), false),
        _ => (t!("The host starts the game."), false),
    }
}

// ------------------------------------------------------------------- dialogs

/// Returns true when the player clicked outside or pressed Escape.
fn modal(ctx: &Context, id: &str, width: f32, add: impl FnOnce(&mut Ui)) -> bool {
    let frame = Frame::new().fill(theme::RAIL).stroke(Stroke::new(1.0, theme::FIELD_LINE)).corner_radius(12).inner_margin(24);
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
        // A page of its own outside a session, where it is opened.
        Some(Dialog::Settings(_)) if gui.session.is_some() => gui.dialog = None,
        Some(Dialog::Settings(_)) => {}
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
    let (mut close, mut fix) = (false, false);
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
        let fixed: Vec<Note> = gui.fix_notes.iter().map(|text| Note::warn(text.clone(), "")).collect();
        if !fixed.is_empty() {
            ui.add_space(10.0);
            theme::notes(ui, "fixed", &fixed);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            // Opening it checks anew; nothing to press for that.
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
