//! Colours, fonts and the few widgets the window is made of.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Layout, Margin, Response, RichText,
    Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, WidgetType,
};
use std::sync::Arc;

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const GROUND: Color32 = rgb(0x1c1e21);
pub const PANEL: Color32 = rgb(0x26292d);
pub const LINE: Color32 = rgb(0x373b41);
pub const FIELD_LINE: Color32 = rgb(0x4a4f57);
pub const TEXT: Color32 = rgb(0xf0f2f4);
pub const MUTED: Color32 = rgb(0xa9afb7);
pub const GOOD: Color32 = rgb(0x7fcf96);
pub const WARN: Color32 = rgb(0xeac765);
pub const BAD: Color32 = rgb(0xff9d8c);
pub const PROGRESS: Color32 = rgb(0x4faa6c);
const ACTION: Color32 = rgb(0x2f8250);
const ACTION_HOVER: Color32 = rgb(0x38975e);
const BUTTON: Color32 = rgb(0x33373c);
const BUTTON_HOVER: Color32 = rgb(0x3f444a);
const SELECTED: Color32 = rgb(0x323c48);
const HOVERED: Color32 = rgb(0x2c3035);

const BOLD: &str = "bold";
pub const BODY: f32 = 16.0;
pub const SMALL: f32 = 15.0;
const ROW: f32 = 40.0;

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
        v.window_fill = GROUND;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = CornerRadius::same(10);
        v.extreme_bg_color = GROUND;
        v.hyperlink_color = GOOD;
        v.selection.bg_fill = rgb(0x3d5c86);
        v.selection.stroke = Stroke::new(1.5, GOOD);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        for (w, fill, line) in [
            (&mut v.widgets.inactive, BUTTON, FIELD_LINE),
            (&mut v.widgets.hovered, BUTTON_HOVER, FIELD_LINE),
            (&mut v.widgets.active, BUTTON_HOVER, GOOD),
            (&mut v.widgets.open, BUTTON_HOVER, FIELD_LINE),
        ] {
            w.weak_bg_fill = fill;
            w.bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, line);
            w.fg_stroke = Stroke::new(1.0, TEXT);
            w.corner_radius = CornerRadius::same(7);
            w.expansion = 0.0;
        }
    });
}

pub fn button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text).min_size(Vec2::new(0.0, ROW)))
}

/// The one button of a view that moves things forward.
pub fn main_button(ui: &mut Ui, text: &str, enabled: bool, width: f32) -> Response {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (s, fill) in [(&mut w.inactive, ACTION), (&mut w.hovered, ACTION_HOVER), (&mut w.active, ACTION_HOVER)] {
            s.weak_bg_fill = fill;
            s.bg_stroke = Stroke::new(1.0, fill);
        }
        let label = RichText::new(text).font(bold(BODY)).color(Color32::WHITE);
        let button = egui::Button::new(label);
        if width > 0.0 {
            ui.add_enabled_ui(enabled, |ui| ui.add_sized([width, ROW], button)).inner
        } else {
            ui.add_enabled(enabled, button.min_size(Vec2::new(0.0, ROW)))
        }
    })
    .inner
}

pub fn field(ui: &mut Ui, label: &str, value: &mut String, width: f32) -> Response {
    let id = ui.label(RichText::new(label).color(MUTED)).id;
    input(ui, value, width).labelled_by(id)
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

pub fn card() -> egui::Frame {
    egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0, LINE)).corner_radius(9).inner_margin(18)
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(bold(17.5)));
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(MUTED)
}

/// A coloured dot and a text.
pub fn dot(ui: &mut Ui, color: Color32, text: &str, text_color: Color32) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.5, color);
        ui.add(egui::Label::new(RichText::new(text).color(text_color)).truncate())
    })
    .inner
}

/// "label  value" lines.
pub fn facts(ui: &mut Ui, rows: &[(String, String)]) {
    for (label, value) in rows {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().interact_size.y = 22.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(88.0, 22.0), Sense::hover());
            ui.new_child(UiBuilder::new().max_rect(rect)).label(muted(label.as_str()));
            ui.add(egui::Label::new(value.as_str()).wrap());
        });
    }
}

/// A box for something the player should know.
pub fn note(ui: &mut Ui, warning: bool, head: &str, text: &str) {
    note_box(ui, warning, head, text, false);
}

/// A warning that stays until the player closes it; true once they do.
pub fn closable_note(ui: &mut Ui, text: &str) -> bool {
    note_box(ui, true, text, "", true)
}

fn note_box(ui: &mut Ui, warning: bool, head: &str, text: &str, closable: bool) -> bool {
    let mut closed = false;
    let (fill, color) = if warning { (rgb(0x35322a), WARN) } else { (rgb(0x2e3238), MUTED) };
    egui::Frame::new().fill(fill).corner_radius(7).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), Sense::hover());
            let c = rect.center();
            let p = ui.painter();
            let s = Stroke::new(1.7, color);
            if warning {
                let tip = [c + Vec2::new(0.0, -8.0), c + Vec2::new(9.0, 8.0), c + Vec2::new(-9.0, 8.0)];
                p.add(egui::Shape::closed_line(tip.to_vec(), s));
                p.line_segment([c + Vec2::new(0.0, -3.0), c + Vec2::new(0.0, 2.5)], s);
                p.circle_filled(c + Vec2::new(0.0, 5.3), 1.1, color);
            } else {
                p.circle_stroke(c, 8.5, s);
                p.line_segment([c + Vec2::new(0.0, -0.5), c + Vec2::new(0.0, 4.5)], s);
                p.circle_filled(c + Vec2::new(0.0, -4.0), 1.1, color);
            }
            let width = ui.available_width() - if closable { 40.0 } else { 0.0 };
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(RichText::new(head).font(bold(SMALL))).wrap());
                if !text.is_empty() {
                    ui.add(egui::Label::new(RichText::new(text).size(SMALL).color(rgb(0xc9ced4))).wrap());
                }
            });
            if closable {
                ui.spacing_mut().button_padding = Vec2::new(6.0, 2.0);
                ui.spacing_mut().interact_size.y = 22.0;
                closed = ui.add(egui::Button::new(muted("×")).frame(false)).on_hover_text(sims4friends_lang::ts!("Close")).clicked();
            }
        });
    });
    closed
}

pub enum Cell {
    Strong(String),
    Text(String),
    Dot(Color32, String),
}

pub struct Row {
    pub cells: Vec<Cell>,
    /// Shown when the pointer rests on the row.
    pub hint: String,
}

/// A table over the full width. `widths` are shares of it. With `selected`
/// the rows can be chosen; returns the one clicked.
pub fn table(ui: &mut Ui, id: &str, head: &[&str], widths: &[f32], rows: &[Row], selected: Option<Option<usize>>) -> Option<usize> {
    const PAD: f32 = 12.0;
    let total = ui.available_width();
    let place = |ui: &mut Ui, rect: egui::Rect, n: usize, add: &mut dyn FnMut(&mut Ui)| {
        let left = rect.left() + widths[..n].iter().sum::<f32>() * total;
        let cell = egui::Rect::from_min_max(
            egui::pos2(left + PAD, rect.top()),
            egui::pos2(left + widths[n] * total - 4.0, rect.bottom()),
        );
        let mut child = ui.new_child(UiBuilder::new().max_rect(cell).layout(Layout::left_to_right(Align::Center)));
        add(&mut child);
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total, 34.0), Sense::hover());
    for (n, h) in head.iter().enumerate() {
        place(ui, rect, n, &mut |ui| {
            ui.add(egui::Label::new(muted(*h).size(SMALL)).truncate());
        });
    }
    ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, LINE));
    let mut clicked = None;
    for (r, row) in rows.iter().enumerate() {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(total, 42.0), Sense::hover());
        let chosen = selected == Some(Some(r));
        let sense = if selected.is_some() { Sense::click() } else { Sense::hover() };
        let mut response = ui.interact(rect, ui.id().with((id, r)), sense);
        if selected.is_some() {
            let name = match &row.cells[0] {
                Cell::Strong(t) | Cell::Text(t) | Cell::Dot(_, t) => t.clone(),
            };
            response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, chosen, &name));
        }
        if !row.hint.is_empty() {
            response = response.on_hover_text(&row.hint);
        }
        if chosen || (selected.is_some() && response.hovered()) {
            ui.painter().rect_filled(rect.shrink2(Vec2::new(0.0, 1.0)), 7.0, if chosen { SELECTED } else { HOVERED });
        }
        if response.has_focus() {
            ui.painter().rect_stroke(rect.shrink(1.0), 7.0, Stroke::new(1.5, GOOD), StrokeKind::Inside);
        }
        for (n, cell) in row.cells.iter().enumerate() {
            place(ui, rect, n, &mut |ui| match cell {
                Cell::Strong(t) => {
                    ui.add(egui::Label::new(RichText::new(t).font(bold(BODY))).selectable(false).truncate());
                }
                Cell::Text(t) => {
                    ui.add(egui::Label::new(t.as_str()).selectable(false).truncate());
                }
                Cell::Dot(c, t) => {
                    dot(ui, *c, t, *c);
                }
            });
        }
        if response.clicked() {
            clicked = Some(r);
        }
    }
    clicked
}
