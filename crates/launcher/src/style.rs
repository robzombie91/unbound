//! Visual language of the launcher: a calm dark desktop theme and the
//! reusable pieces every page is built from (cards, buttons, badges,
//! key/value rows, progress, navigation items).
//!
//! The older `theme` module still paints the controller and A/V pages; its
//! palette constants were recolored to match this one so the two read as a
//! single application until those pages are rebuilt on these components.

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, Response, RichText, Sense, Stroke, Ui, Vec2,
};

pub const BG: Color32 = Color32::from_rgb(0x0e, 0x10, 0x14);
pub const SIDEBAR: Color32 = Color32::from_rgb(0x12, 0x15, 0x1b);
pub const CARD: Color32 = Color32::from_rgb(0x18, 0x1c, 0x24);
pub const CARD_EDGE: Color32 = Color32::from_rgb(0x27, 0x2d, 0x39);
pub const FIELD: Color32 = Color32::from_rgb(0x1f, 0x24, 0x2e);
pub const TEXT: Color32 = Color32::from_rgb(0xe8, 0xeb, 0xf0);
pub const MUTED: Color32 = Color32::from_rgb(0x8b, 0x94, 0xa3);
pub const ACCENT: Color32 = Color32::from_rgb(0x4c, 0x8d, 0xff);
pub const OK: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x8a);
pub const WARN: Color32 = Color32::from_rgb(0xe5, 0xb3, 0x4a);
pub const ERR: Color32 = Color32::from_rgb(0xef, 0x6b, 0x6b);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Ok,
    Warn,
    Bad,
    Neutral,
}

impl Tone {
    pub fn color(self) -> Color32 {
        match self {
            Tone::Ok => OK,
            Tone::Warn => WARN,
            Tone::Bad => ERR,
            Tone::Neutral => MUTED,
        }
    }
}

pub fn install(ctx: &egui::Context) {
    let mut style = (*ctx.global_style()).clone();
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.override_text_color = Some(TEXT);
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = FIELD;
    v.selection.bg_fill = ACCENT.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    let r = CornerRadius::same(8);
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
        &mut v.widgets.noninteractive,
    ] {
        w.corner_radius = r;
    }
    v.widgets.inactive.bg_fill = FIELD;
    v.widgets.inactive.weak_bg_fill = FIELD;
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x2a, 0x31, 0x3f);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x2a, 0x31, 0x3f);
    v.widgets.active.bg_fill = ACCENT;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, CARD_EDGE);
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(14.0, 8.0);
    ctx.set_global_style(style);
}

/// Page title with a muted one-line description.
pub fn page_header(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).size(26.0).strong().color(TEXT));
    ui.label(RichText::new(subtitle).size(13.0).color(MUTED));
    ui.add_space(8.0);
}

/// A titled panel. `body` draws inside; the card spans the available width.
pub fn card<R>(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_EDGE))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !title.is_empty() {
                ui.label(RichText::new(title).size(15.0).strong().color(TEXT));
                ui.add_space(2.0);
            }
            body(ui)
        })
        .inner
}

fn label_button(ui: &mut Ui, text: RichText, fill: Color32, stroke: Stroke, enabled: bool, min: Vec2) -> Response {
    let b = egui::Button::new(text)
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(9))
        .min_size(min);
    ui.add_enabled(enabled, b)
}

/// The one prominent action on a page.
pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    label_button(
        ui,
        RichText::new(label).size(17.0).strong().color(Color32::WHITE),
        if enabled { ACCENT } else { ACCENT.gamma_multiply(0.35) },
        Stroke::NONE,
        enabled,
        Vec2::new(150.0, 46.0),
    )
}

pub fn secondary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    label_button(
        ui,
        RichText::new(label).size(14.0).color(TEXT),
        FIELD,
        Stroke::new(1.0, CARD_EDGE),
        enabled,
        Vec2::new(0.0, 34.0),
    )
}

/// Small rounded status pill.
pub fn badge(ui: &mut Ui, text: &str, tone: Tone) {
    let c = tone.color();
    egui::Frame::new()
        .fill(c.gamma_multiply(0.16))
        .stroke(Stroke::new(1.0, c.gamma_multiply(0.55)))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.0).strong().color(c));
        });
}

/// Muted, left-aligned, fixed-width key column for `kv`-style rows.
pub fn key(ui: &mut Ui, text: &str) {
    ui.allocate_ui_with_layout(
        Vec2::new(120.0, 18.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(120.0);
            ui.label(RichText::new(text).size(13.0).color(MUTED));
        },
    );
}

/// `Key   value` line with the key muted and fixed-width.
pub fn kv(ui: &mut Ui, label: &str, value: impl Into<RichText>) {
    ui.horizontal(|ui| {
        key(ui, label);
        ui.label(value.into().size(13.0));
    });
}

/// Real-progress bar: the fraction comes from the runtime, never invented.
pub fn progress(ui: &mut Ui, fraction: f32, caption: &str) {
    ui.add(
        egui::ProgressBar::new(fraction.clamp(0.0, 1.0))
            .fill(ACCENT)
            .desired_height(14.0)
            .corner_radius(CornerRadius::same(7)),
    );
    ui.label(RichText::new(caption).size(12.0).color(MUTED));
}

/// A sidebar entry. A disabled one is dimmed, tagged "soon" and inert.
pub fn nav_item(ui: &mut Ui, label: &str, selected: bool, enabled: bool) -> Response {
    let size = Vec2::new(ui.available_width(), 38.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let bg = if selected {
            ACCENT.gamma_multiply(0.20)
        } else if hovered {
            FIELD
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
        if selected {
            let bar = egui::Rect::from_min_size(rect.min + Vec2::new(0.0, 8.0), Vec2::new(3.0, 22.0));
            ui.painter().rect_filled(bar, CornerRadius::same(2), ACCENT);
        }
        let color = if !enabled {
            MUTED.gamma_multiply(0.55)
        } else if selected {
            TEXT
        } else {
            MUTED
        };
        ui.painter().text(
            rect.left_center() + Vec2::new(16.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(15.0),
            color,
        );
        if !enabled {
            ui.painter().text(
                rect.right_center() - Vec2::new(10.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                "soon",
                FontId::proportional(10.5),
                MUTED.gamma_multiply(0.55),
            );
        }
    }
    resp
}

/// Segmented switch between a few sibling views. Returns the new index.
pub fn segmented(ui: &mut Ui, labels: &[&str], current: usize) -> usize {
    let mut chosen = current;
    ui.horizontal(|ui| {
        for (i, l) in labels.iter().enumerate() {
            let sel = i == current;
            let b = egui::Button::new(RichText::new(*l).size(14.0).color(if sel { TEXT } else { MUTED }))
                .fill(if sel { ACCENT.gamma_multiply(0.25) } else { Color32::TRANSPARENT })
                .stroke(Stroke::new(1.0, if sel { ACCENT.gamma_multiply(0.6) } else { CARD_EDGE }))
                .corner_radius(CornerRadius::same(8))
                .min_size(Vec2::new(96.0, 32.0));
            if ui.add(b).clicked() {
                chosen = i;
            }
        }
    });
    chosen
}

/// `1.5 MiB`, `32 MiB`, `128 KiB`.
pub fn human_size(bytes: u64) -> String {
    const U: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else if (v - v.round()).abs() < 0.05 {
        format!("{} {}", v.round() as u64, U[i])
    } else {
        format!("{v:.1} {}", U[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(131072), "128 KiB");
        assert_eq!(human_size(33554432), "32 MiB");
        assert_eq!(human_size(54753688), "52.2 MiB");
    }
}
