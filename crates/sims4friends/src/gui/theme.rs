//! Colours, fonts and the few widgets the window is made of.

use eframe::egui::{
    self, pos2, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Layout, Margin, Painter, Pos2,
    Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, WidgetType,
};
use std::sync::Arc;

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Behind the lists.
pub const GROUND: Color32 = rgb(0x15181d);
/// The bar on the left and the bars at the bottom.
pub const RAIL: Color32 = rgb(0x1b1f26);
/// Cards in the bar on the left.
pub const PANEL: Color32 = rgb(0x242b37);
const PANEL_LINE: Color32 = rgb(0x36404f);
pub const LINE: Color32 = rgb(0x2a303a);
pub const FIELD_LINE: Color32 = rgb(0x3a4250);
pub const TEXT: Color32 = rgb(0xeef1f5);
pub const MUTED: Color32 = rgb(0xa3abb8);
/// Text that is less important than the rest of its line.
pub const SOFT: Color32 = rgb(0xb8c0cc);
pub const GOOD: Color32 = rgb(0x7fcf96);
pub const WARN: Color32 = rgb(0xeac765);
pub const BAD: Color32 = rgb(0xff9d8c);
pub const ACCENT: Color32 = rgb(0x8ab4ff);
pub const PROGRESS: Color32 = rgb(0x3b6fd8);
const ACTION: Color32 = rgb(0x3b6fd8);
const ACTION_HOVER: Color32 = rgb(0x4a7de6);
const BUTTON: Color32 = rgb(0x283142);
const BUTTON_HOVER: Color32 = rgb(0x323d52);
const SELECTED: Color32 = rgb(0x202938);
const HOVERED: Color32 = rgb(0x1e242e);
const TRACK: Color32 = rgb(0x2a303a);

const BOLD: &str = "bold";
pub const BODY: f32 = 16.0;
pub const SMALL: f32 = 14.0;
const ROW: f32 = 40.0;
/// A line of a list.
const LIST_ROW: f32 = 46.0;
/// Space at the sides of the area right of the bar.
pub const EDGE: i8 = 28;

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

/// Windows' own typeface where it exists, else the built-in one.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut strong = fallback.clone();
    let dir = std::env::var_os("WINDIR").map(|w| std::path::PathBuf::from(w).join("Fonts"));
    for (name, file, family) in [("segoe", "segoeui.ttf", None), ("segoe-strong", "seguisb.ttf", Some(()))] {
        let Some(data) = dir.as_ref().and_then(|d| std::fs::read(d.join(file)).ok()) else { continue };
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(data)));
        match family {
            Some(()) => strong.insert(0, name.into()),
            None => fonts.families.entry(FontFamily::Proportional).or_default().insert(0, name.into()),
        }
    }
    fonts.families.insert(FontFamily::Name(BOLD.into()), strong);
    fonts
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        use egui::TextStyle::*;
        for (which, size) in [(Body, BODY), (Button, BODY), (Small, SMALL), (Heading, 18.0)] {
            style.text_styles.insert(which, FontId::new(size, FontFamily::Proportional));
        }
        style.spacing.item_spacing = Vec2::new(10.0, 10.0);
        style.spacing.button_padding = Vec2::new(18.0, 8.0);
        style.spacing.interact_size.y = ROW;
        style.spacing.icon_width = 19.0;
        let v = &mut style.visuals;
        v.panel_fill = GROUND;
        v.window_fill = RAIL;
        v.window_stroke = Stroke::new(1.0, FIELD_LINE);
        v.window_corner_radius = CornerRadius::same(12);
        v.extreme_bg_color = rgb(0x101318);
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = rgb(0x2d4f8f);
        v.selection.stroke = Stroke::new(1.5, ACCENT);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        for (w, fill, line) in [
            (&mut v.widgets.inactive, BUTTON, FIELD_LINE),
            (&mut v.widgets.hovered, BUTTON_HOVER, FIELD_LINE),
            (&mut v.widgets.active, BUTTON_HOVER, ACCENT),
            (&mut v.widgets.open, BUTTON_HOVER, FIELD_LINE),
        ] {
            w.weak_bg_fill = fill;
            w.bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, line);
            w.fg_stroke = Stroke::new(1.0, TEXT);
            w.corner_radius = CornerRadius::same(4);
            w.expansion = 0.0;
        }
    });
}

pub fn button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text).corner_radius(8).stroke(Stroke::NONE).min_size(Vec2::new(0.0, ROW)))
}

/// The one button of a view that moves things forward.
pub fn main_button(ui: &mut Ui, text: &str, enabled: bool, width: f32) -> Response {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (s, fill) in [(&mut w.inactive, ACTION), (&mut w.hovered, ACTION_HOVER), (&mut w.active, ACTION_HOVER)] {
            s.weak_bg_fill = fill;
            s.bg_stroke = Stroke::new(1.0, fill);
        }
        ui.spacing_mut().button_padding.x = 28.0;
        let label = RichText::new(text).font(bold(BODY)).color(Color32::WHITE);
        let button = egui::Button::new(label).corner_radius(8).stroke(Stroke::NONE);
        if width > 0.0 {
            ui.add_enabled_ui(enabled, |ui| ui.add_sized([width, 44.0], button)).inner
        } else {
            ui.add_enabled(enabled, button.min_size(Vec2::new(0.0, 44.0)))
        }
    })
    .inner
}

pub fn input(ui: &mut Ui, value: &mut String, width: f32) -> Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .desired_width(width)
            .min_size(Vec2::new(0.0, ROW))
            .vertical_align(Align::Center)
            .margin(Margin::symmetric(12, 4)),
    )
}

/// A card in the bar on the left.
pub fn card() -> egui::Frame {
    egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0, PANEL_LINE)).corner_radius(10).inner_margin(12)
}

/// The little heading of a card.
pub fn card_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text.to_uppercase()).size(12.0).color(MUTED).extra_letter_spacing(0.6));
}

/// The heading of the area right of the bar.
pub fn page_title(ui: &mut Ui, text: &str, beside: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        ui.label(RichText::new(text).font(bold(22.0)));
        if !beside.is_empty() {
            ui.label(RichText::new(beside).color(SOFT));
        }
    });
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(MUTED)
}

/// A coloured dot and a text.
pub fn dot(ui: &mut Ui, color: Color32, text: &str, text_color: Color32) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.0, color);
        ui.add(egui::Label::new(RichText::new(text).color(text_color)).truncate())
    })
    .inner
}

/// A coloured dot and a text that may take more than one line.
/// Laid out by hand: it also stands in bars filled from the bottom up.
pub fn dot_line(ui: &mut Ui, color: Color32, text: &str) {
    let width = ui.available_width();
    let galley = ui.painter().layout(text.to_string(), FontId::proportional(BODY), TEXT, width - 16.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, galley.size().y), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, text));
    let line = galley.size().y / galley.rows.len().max(1) as f32;
    ui.painter().circle_filled(pos2(rect.left() + 4.0, rect.top() + line / 2.0), 4.0, color);
    ui.painter().galley(pos2(rect.left() + 16.0, rect.top()), galley, TEXT);
}

/// "label" above "value", side by side in the bars at the bottom.
pub fn facts(ui: &mut Ui, rows: &[(String, String)]) {
    ui.spacing_mut().item_spacing.x = 28.0;
    for (n, (label, value)) in rows.iter().enumerate() {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(muted(label.as_str()).size(13.0));
            let text = RichText::new(value.as_str());
            ui.add(egui::Label::new(if n == 0 { text.font(bold(BODY)) } else { text }).truncate());
        });
    }
}

/// The bar at the bottom of the area right of the bar on the left.
pub fn bottom_bar() -> egui::Frame {
    egui::Frame::new().fill(RAIL).inner_margin(Margin::symmetric(EDGE, 16)).stroke(Stroke::new(1.0, LINE))
}

// ------------------------------------------------------------------ pictures

/// The few drawn pictures; all on a grid of 18 by 18.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Host,
    Join,
    Update,
    Settings,
    Copy,
}

fn on_grid(rect: Rect) -> impl Fn(f32, f32) -> Pos2 {
    let scale = rect.width().min(rect.height()) / 18.0;
    let origin = rect.center() - Vec2::splat(9.0 * scale);
    move |x, y| origin + Vec2::new(x, y) * scale
}

fn lines(p: &Painter, at: &impl Fn(f32, f32) -> Pos2, points: &[(f32, f32)], stroke: Stroke) {
    let points: Vec<Pos2> = points.iter().map(|(x, y)| at(*x, *y)).collect();
    p.add(egui::Shape::line(points, stroke));
}

pub fn paint_icon(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let at = on_grid(rect);
    let s = Stroke::new(1.7, color);
    match icon {
        Icon::Host => {
            lines(p, &at, &[(2.0, 8.0), (9.0, 2.0), (16.0, 8.0), (16.0, 16.0), (2.0, 16.0), (2.0, 8.0)], s);
            lines(p, &at, &[(7.0, 16.0), (7.0, 11.0), (11.0, 11.0), (11.0, 16.0)], s);
        }
        Icon::Join => {
            lines(p, &at, &[(7.0, 3.0), (3.0, 3.0), (3.0, 15.0), (7.0, 15.0)], s);
            lines(p, &at, &[(8.0, 9.0), (16.0, 9.0)], s);
            lines(p, &at, &[(13.0, 6.0), (16.0, 9.0), (13.0, 12.0)], s);
        }
        Icon::Update => {
            lines(p, &at, &[(9.0, 2.0), (9.0, 12.0)], s);
            lines(p, &at, &[(5.0, 8.0), (9.0, 12.0), (13.0, 8.0)], s);
            lines(p, &at, &[(3.0, 16.0), (15.0, 16.0)], s);
        }
        Icon::Settings => {
            let scale = rect.width().min(rect.height()) / 18.0;
            p.circle_stroke(at(9.0, 9.0), 2.6 * scale, s);
            for n in 0..8 {
                let a = n as f32 * std::f32::consts::FRAC_PI_4;
                let (sin, cos) = a.sin_cos();
                lines(p, &at, &[(9.0 + 4.6 * cos, 9.0 + 4.6 * sin), (9.0 + 7.2 * cos, 9.0 + 7.2 * sin)], s);
            }
        }
        Icon::Copy => {
            lines(p, &at, &[(6.0, 6.0), (15.0, 6.0), (15.0, 16.0), (6.0, 16.0), (6.0, 6.0)], s);
            lines(p, &at, &[(3.0, 12.0), (3.0, 2.0), (12.0, 2.0)], s);
        }
    }
}

/// Two people: the sign next to the name of the program.
pub fn logo(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.add_space(10.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
        let p = ui.painter();
        let s = Stroke::new(2.0, GOOD);
        let at = |x: f32, y: f32| rect.min + Vec2::new(x, y);
        for x in [9.0, 17.0] {
            p.circle_stroke(at(x, 10.0), 4.0, s);
        }
        for (from, to) in [(2.0, 16.0), (12.0, 24.0)] {
            let points: Vec<Pos2> = (0..=12)
                .map(|n| {
                    let t = n as f32 / 12.0;
                    let x = from + (to - from) * t;
                    let y = 22.0 - (t * std::f32::consts::PI).sin() * 6.0;
                    at(x, y)
                })
                .collect();
            p.add(egui::Shape::line(points, s));
        }
        ui.label(RichText::new("Sims4Friends").font(bold(17.0)));
    });
}

/// An entry of the bar on the left.
pub fn nav(ui: &mut Ui, icon: Icon, text: &str, active: bool, color: Option<Color32>) -> Response {
    let height = if matches!(icon, Icon::Host | Icon::Join) { 44.0 } else { 40.0 };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, active, text));
    let p = ui.painter();
    if active {
        p.rect_filled(rect, 8.0, BUTTON);
    } else if response.hovered() {
        p.rect_filled(rect, 8.0, HOVERED);
    }
    if response.has_focus() {
        p.rect_stroke(rect.shrink(1.0), 8.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
    }
    let text_color = color.unwrap_or(if active { TEXT } else { SOFT });
    let icon_color = color.unwrap_or(if active { ACCENT } else { SOFT });
    let icon_rect = Rect::from_center_size(pos2(rect.left() + 21.0, rect.center().y), Vec2::splat(18.0));
    paint_icon(p, icon_rect, icon, icon_color);
    let font = if active { bold(BODY) } else { FontId::proportional(BODY) };
    p.text(pos2(rect.left() + 42.0, rect.center().y), egui::Align2::LEFT_CENTER, text, font, text_color);
    response
}

/// A check box: blue with a white tick when on.
pub fn checkbox(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    choice(ui, *on, text, false).on_clicked(|| *on = !*on)
}

/// A round choice of several: a blue ring with a dot when chosen.
pub fn radio<T: PartialEq + Copy>(ui: &mut Ui, current: &mut T, value: T, text: &str) -> Response {
    choice(ui, *current == value, text, true).on_clicked(|| *current = value)
}

trait Clicked {
    fn on_clicked(self, then: impl FnOnce()) -> Self;
}

impl Clicked for Response {
    fn on_clicked(mut self, then: impl FnOnce()) -> Self {
        if self.clicked() {
            then();
            self.mark_changed();
        }
        self
    }
}

fn choice(ui: &mut Ui, on: bool, text: &str, round: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(BODY), TEXT);
    let size = Vec2::new(18.0 + 10.0 + galley.size().x, 28.0f32.max(galley.size().y));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let kind = if round { WidgetType::RadioButton } else { WidgetType::Checkbox };
    response.widget_info(|| WidgetInfo::selected(kind, ui.is_enabled(), on, text));
    let p = ui.painter();
    let mark = Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), Vec2::splat(18.0));
    let line = if response.hovered() { ACCENT } else { rgb(0x56607a) };
    if round {
        p.circle_stroke(mark.center(), 8.0, Stroke::new(1.8, if on { ACTION } else { line }));
        if on {
            p.circle_filled(mark.center(), 4.2, ACCENT);
        }
    } else if on {
        p.rect_filled(mark, 4.0, ACTION);
        lines(p, &on_grid(mark.shrink(2.0)), &[(3.5, 9.5), (7.0, 13.0), (14.5, 5.0)], Stroke::new(2.2, Color32::WHITE));
    } else {
        p.rect_stroke(mark, 4.0, Stroke::new(1.5, line), StrokeKind::Inside);
    }
    if response.has_focus() {
        p.rect_stroke(mark.expand(3.0), 6.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
    }
    p.galley(pos2(mark.right() + 10.0, rect.center().y - galley.size().y / 2.0), galley, TEXT);
    response
}

/// A square button that shows only `icon`; `label` is for the pointer and screen readers.
pub fn icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    let fill = if response.hovered() { BUTTON_HOVER } else { BUTTON };
    ui.painter().rect_filled(rect, 6.0, fill);
    paint_icon(ui.painter(), rect.shrink(9.0), icon, SOFT);
    response.on_hover_text(label)
}

/// A tile for a pack: its code until the game's own pictures can be shown.
pub fn pack_tile(ui: &mut Ui, code: &str, name: &str, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, name));
    let p = ui.painter();
    p.rect_filled(rect, size / 5.0, rgb(0x232a35));
    p.rect_stroke(rect, size / 5.0, Stroke::new(1.0, rgb(0x4a5568)), StrokeKind::Inside);
    let font = FontId::proportional(if size > 36.0 { 12.0 } else { 10.0 });
    p.text(rect.center(), egui::Align2::CENTER_CENTER, code, font, SOFT);
    response.on_hover_text(name)
}

// --------------------------------------------------------------------- notes

/// Something the player should know, as one line of a box of such lines.
pub struct Note {
    pub head: String,
    pub text: String,
    /// Something wrong (yellow) or only for information.
    pub warning: bool,
    /// Stays until the player closes it.
    pub closable: bool,
    /// Something to do about it, and whether that is possible right now. Makes the note stand out.
    pub button: Option<(&'static str, bool)>,
}

impl Note {
    pub fn warn(head: impl Into<String>, text: impl Into<String>) -> Note {
        Note { head: head.into(), text: text.into(), warning: true, closable: false, button: None }
    }

    pub fn info(head: impl Into<String>, text: impl Into<String>) -> Note {
        Note { head: head.into(), text: text.into(), warning: false, closable: false, button: None }
    }
}

fn badge(p: &Painter, center: Pos2, warning: bool) {
    let color = if warning { WARN } else { ACCENT };
    p.circle_filled(center, 12.0, color.gamma_multiply(0.16));
    let s = Stroke::new(2.0, color);
    if warning {
        p.line_segment([center + Vec2::new(0.0, -5.0), center + Vec2::new(0.0, 1.5)], s);
        p.circle_filled(center + Vec2::new(0.0, 4.8), 1.2, color);
    } else {
        p.line_segment([center + Vec2::new(0.0, -1.0), center + Vec2::new(0.0, 5.0)], s);
        p.circle_filled(center + Vec2::new(0.0, -4.6), 1.2, color);
    }
}

/// All notes in one box, one line each; a click on a line shows all of its
/// text. Returns the one whose button was pressed, its own or the one to close it.
pub fn notes(ui: &mut Ui, id: &str, notes: &[Note]) -> Option<usize> {
    if notes.is_empty() {
        return None;
    }
    let warning = notes.iter().any(|n| n.warning);
    let (fill, line) = match warning {
        true if notes.iter().any(|n| n.button.is_some()) => (rgb(0x2f2a1e), WARN.gamma_multiply(0.6)),
        true => (rgb(0x1d222a), rgb(0x3d3626)),
        false => (rgb(0x1d222a), LINE),
    };
    let mut pressed = None;
    egui::Frame::new().fill(fill).stroke(Stroke::new(1.0, line)).corner_radius(10).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        for (n, note) in notes.iter().enumerate() {
            let open_id = ui.id().with((id, "open", n, &note.head));
            let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false) && !note.text.is_empty();
            if n > 0 {
                let y = ui.cursor().top();
                ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, rgb(0x2c323c)));
            }
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, if note.button.is_some() { 64.0 } else { 42.0 }), Sense::hover());
            let row = ui.interact(rect, ui.id().with((id, n)), if note.text.is_empty() { Sense::hover() } else { Sense::click() });
            let p = ui.painter();
            badge(p, pos2(rect.left() + 24.0, rect.center().y), note.warning);
            let head_color = if note.warning { rgb(0xf3e2b3) } else { TEXT };
            let mut words = Rect::from_min_max(pos2(rect.left() + 48.0, rect.top()), pos2(rect.right() - 40.0, rect.bottom()));
            if let Some((text, enabled)) = note.button {
                let mut place = ui.new_child(UiBuilder::new().max_rect(words).layout(Layout::right_to_left(Align::Center)));
                let button = main_button(&mut place, text, enabled, 0.0);
                words.max.x = button.rect.left() - 12.0;
                if button.clicked() {
                    pressed = Some(n);
                }
            }
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(words)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            child.spacing_mut().item_spacing.x = 12.0;
            child.add(egui::Label::new(RichText::new(&note.head).font(bold(BODY)).color(head_color)).selectable(false).truncate());
            if !open && !note.text.is_empty() {
                child.add(egui::Label::new(RichText::new(&note.text).size(SMALL).color(rgb(0xc3c9d1))).selectable(false).truncate());
            }
            let end = Rect::from_center_size(pos2(rect.right() - 22.0, rect.center().y), Vec2::splat(24.0));
            if note.closable {
                let mut close = ui.new_child(UiBuilder::new().max_rect(end).layout(Layout::left_to_right(Align::Center)));
                close.spacing_mut().button_padding = Vec2::new(6.0, 2.0);
                close.spacing_mut().interact_size.y = 22.0;
                let x = close.add(egui::Button::new(muted("×")).frame(false));
                if x.on_hover_text(sims4friends_lang::ts!("Close")).clicked() {
                    pressed = Some(n);
                }
            } else if !note.text.is_empty() {
                let at = on_grid(end.shrink(5.0));
                let s = Stroke::new(1.8, rgb(0x8b93a1));
                let points: &[(f32, f32)] = if open { &[(4.0, 7.0), (9.0, 12.0), (14.0, 7.0)] } else { &[(7.0, 4.0), (12.0, 9.0), (7.0, 14.0)] };
                lines(ui.painter(), &at, points, s);
            }
            let row = if open || note.text.is_empty() { row } else { row.on_hover_text(&note.text) };
            if row.clicked() {
                ui.data_mut(|d| d.insert_temp(open_id, !open));
            }
            if open {
                ui.horizontal(|ui| {
                    ui.add_space(48.0);
                    ui.vertical(|ui| {
                        ui.set_width(width - 88.0);
                        ui.add(egui::Label::new(RichText::new(&note.text).size(SMALL).color(rgb(0xc3c9d1))).wrap());
                        ui.add_space(12.0);
                    });
                });
            }
        }
    });
    pressed
}

// --------------------------------------------------------------------- lists

pub enum Cell {
    Strong(String),
    /// A name with a small yellow mark: the number, and what it means.
    Marked(String, String, String),
    Text(String),
    /// Less important than the rest of the line.
    Soft(String),
    Dot(Color32, String),
    /// A bar for something being loaded: share done, and what it is.
    Bar(f32, String),
    /// Yes or no as a sign, with the word for screen readers.
    Mark(bool, String),
    /// Packs as tiles: code and name.
    Packs(Vec<(String, String)>),
}

pub struct Row {
    pub cells: Vec<Cell>,
    /// Shown when the pointer rests on the row.
    pub hint: String,
}

fn bar(ui: &mut Ui, share: f32, label: &str) {
    let width = ui.available_width().min(150.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 8.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::ProgressIndicator, true, label));
    let p = ui.painter();
    p.rect_filled(rect, 4.0, TRACK);
    let mut done = rect;
    done.set_width(rect.width() * share.clamp(0.0, 1.0));
    p.rect_filled(done, 4.0, WARN);
    response.on_hover_text(label);
}

fn mark(ui: &mut Ui, yes: bool, label: &str) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, label));
    let at = on_grid(rect);
    if yes {
        lines(ui.painter(), &at, &[(3.5, 9.5), (7.0, 13.0), (15.0, 5.0)], Stroke::new(2.2, GOOD));
    } else {
        lines(ui.painter(), &at, &[(5.0, 9.0), (13.0, 9.0)], Stroke::new(2.2, rgb(0x8b93a1)));
    }
}

/// A table over the full width. `widths` are shares of it. With `selected`
/// the rows can be chosen; returns the one clicked.
pub fn table(ui: &mut Ui, id: &str, head: &[&str], widths: &[f32], rows: &[Row], selected: Option<Option<usize>>) -> Option<usize> {
    const PAD: f32 = 14.0;
    let total = ui.available_width();
    let place = |ui: &mut Ui, rect: Rect, n: usize, add: &mut dyn FnMut(&mut Ui)| {
        let left = rect.left() + widths[..n].iter().sum::<f32>() * total;
        let cell = Rect::from_min_max(pos2(left + PAD, rect.top()), pos2(left + widths[n] * total - 4.0, rect.bottom()));
        let mut child = ui.new_child(UiBuilder::new().max_rect(cell).layout(Layout::left_to_right(Align::Center)));
        add(&mut child);
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total, 34.0), Sense::hover());
    for (n, h) in head.iter().enumerate() {
        place(ui, rect, n, &mut |ui| {
            ui.add(egui::Label::new(muted(h.to_uppercase()).size(12.5).extra_letter_spacing(0.5)).truncate());
        });
    }
    ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, LINE));
    let mut clicked = None;
    for (r, row) in rows.iter().enumerate() {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(total, LIST_ROW), Sense::hover());
        let chosen = selected == Some(Some(r));
        let sense = if selected.is_some() { Sense::click() } else { Sense::hover() };
        let mut response = ui.interact(rect, ui.id().with((id, r)), sense);
        if selected.is_some() {
            let name = match &row.cells[0] {
                Cell::Strong(t) | Cell::Marked(t, ..) | Cell::Text(t) | Cell::Soft(t) | Cell::Dot(_, t) => t.clone(),
                _ => String::new(),
            };
            response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, chosen, &name));
        }
        let p = ui.painter();
        if chosen {
            p.rect_filled(rect, 0.0, SELECTED);
            p.rect_filled(Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height())), 0.0, ACCENT);
        } else if selected.is_some() && response.hovered() {
            p.rect_filled(rect, 0.0, HOVERED);
        }
        p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, LINE));
        if response.has_focus() {
            p.rect_stroke(rect.shrink(1.0), 4.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
        }
        // Whether a part of the row with a tooltip of its own is under the pointer.
        let mut own_tip = false;
        for (n, cell) in row.cells.iter().enumerate() {
            place(ui, rect, n, &mut |ui| match cell {
                Cell::Strong(t) => {
                    ui.add(egui::Label::new(RichText::new(t).font(bold(BODY))).selectable(false).truncate());
                }
                Cell::Text(t) => {
                    ui.add(egui::Label::new(t.as_str()).selectable(false).truncate());
                }
                Cell::Marked(t, count, meaning) => {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let mark = ui.painter().layout_no_wrap(count.clone(), bold(12.0), WARN);
                    let room = ui.available_width() - mark.size().x - 34.0;
                    ui.scope(|ui| {
                        ui.set_max_width(room.max(20.0));
                        ui.add(egui::Label::new(RichText::new(t).font(bold(BODY))).selectable(false).truncate());
                    });
                    let (rect, response) = ui.allocate_exact_size(Vec2::new(mark.size().x + 26.0, 20.0), Sense::hover());
                    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, meaning));
                    let p = ui.painter();
                    p.rect_filled(rect, 10.0, WARN.gamma_multiply(0.16));
                    let c = pos2(rect.left() + 10.0, rect.center().y);
                    p.line_segment([c + Vec2::new(0.0, -4.5), c + Vec2::new(0.0, 1.5)], Stroke::new(1.8, WARN));
                    p.circle_filled(c + Vec2::new(0.0, 4.2), 1.1, WARN);
                    p.galley(pos2(rect.left() + 17.0, rect.center().y - mark.size().y / 2.0), mark, WARN);
                    own_tip |= response.on_hover_text(meaning).hovered();
                }
                Cell::Soft(t) => {
                    ui.add(egui::Label::new(RichText::new(t).color(SOFT)).selectable(false).truncate());
                }
                Cell::Dot(c, t) => {
                    dot(ui, *c, t, *c);
                }
                Cell::Bar(share, label) => {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.0, WARN);
                    bar(ui, *share, label);
                }
                Cell::Mark(yes, label) => mark(ui, *yes, label),
                Cell::Packs(packs) => {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let room = ((ui.available_width() + 4.0) / 34.0).floor().max(1.0) as usize;
                    let shown = if packs.len() > room { room.saturating_sub(1) } else { packs.len() };
                    for (code, name) in &packs[..shown] {
                        own_tip |= pack_tile(ui, code, name, 30.0).hovered();
                    }
                    if packs.len() > shown {
                        let rest: Vec<&str> = packs[shown..].iter().map(|(_, n)| n.as_str()).collect();
                        let more = egui::Label::new(RichText::new(format!("+{}", packs.len() - shown)).color(SOFT)).selectable(false);
                        own_tip |= ui.add(more).on_hover_text(rest.join(", ")).hovered();
                    }
                }
            });
        }
        // The row's own hint follows the pointer, and only one tooltip shows.
        if !own_tip && !row.hint.is_empty() {
            response = response.on_hover_text_at_pointer(&row.hint);
        }
        if response.clicked() {
            clicked = Some(r);
        }
    }
    clicked
}
