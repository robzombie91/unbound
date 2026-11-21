//! Painted widgets for the controller and A/V pages (glossy buttons, glass
//! frames, orbs). The palette was recolored to the dark neutral scheme of
//! `style`; these pages are to be rebuilt on `style` components later.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Mesh, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    Vec2,
};

pub const INK: Color32 = Color32::from_rgb(0x0e, 0x10, 0x14); // app background
pub const INDIGO: Color32 = Color32::from_rgb(0x2b, 0x31, 0x3d); // raised surface
pub const VIOLET: Color32 = Color32::from_rgb(0x4c, 0x8d, 0xff); // accent
pub const CYAN: Color32 = Color32::from_rgb(0x8a, 0xb4, 0xff); // accent light
pub const AMBER: Color32 = Color32::from_rgb(0xff, 0xc4, 0x00); // hazard stripe
pub const SILVER_HI: Color32 = Color32::from_rgb(0xe8, 0xeb, 0xf0); // text
pub const SILVER: Color32 = Color32::from_rgb(0xb4, 0xbc, 0xc8); // text mid
pub const SILVER_LO: Color32 = Color32::from_rgb(0x8b, 0x94, 0xa3); // text muted

pub fn white(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, alpha)
}

pub fn black(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(0, 0, 0, alpha)
}

fn tint(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

/// Chrome orb with an upper-left specular highlight — the Y2K bullet point.
pub fn orb(p: &egui::Painter, center: Pos2, r: f32, color: Color32) {
    p.circle_filled(center + Vec2::new(0.0, r * 0.18), r, black(70)); // soft shadow
    p.circle_filled(center, r, color);
    let mut m = Mesh::default();
    let top = center - Vec2::new(0.0, r);
    m.colored_vertex(Pos2::new(center.x - r, top.y), white(0));
    m.colored_vertex(Pos2::new(center.x + r, top.y), white(0));
    m.colored_vertex(center + Vec2::new(r, 0.0), white(90));
    m.colored_vertex(center - Vec2::new(r, 0.0), white(90));
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
    // highlight dot
    p.circle_filled(
        center + Vec2::new(-r * 0.35, -r * 0.4),
        r * 0.28,
        white(190),
    );
    p.circle_stroke(center, r, Stroke::new(1.0, black(80)));
}

/// Glossy plastic capsule button: vertical two-tone body, aqua highlight
/// band, bevel strokes, drop shadow. Selected = indigo plastic + cyan ring.
///
/// Every tone band is the full capsule clipped to a horizontal strip —
/// a band drawn as its own rounded rect gets its corner radius clamped
/// to the band's half-height by epaint, and those squarer corners poke
/// diagonally outside the capsule arc.
pub fn glossy_button(ui: &mut Ui, label: &str, selected: bool, size: Vec2) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let p = ui.painter();
    let r = (rect.height() / 2.0).min(15.0) as u8;
    let cr = CornerRadius::same(r);
    let hovered = resp.hovered();
    let pressed = resp.is_pointer_button_down_on();

    let body = if selected {
        INDIGO
    } else if hovered {
        SILVER
    } else {
        SILVER_LO
    };
    let body_hi = if selected { VIOLET } else { SILVER_HI };

    // capsule fill clipped to the strip between y0 and y1
    let band = |shape: Rect, radius: CornerRadius, y0: f32, y1: f32, color: Color32| {
        p.with_clip_rect(Rect::from_min_max(
            Pos2::new(rect.left() - 4.0, y0),
            Pos2::new(rect.right() + 4.0, y1),
        ))
        .rect_filled(shape, radius, color);
    };

    p.rect_filled(
        rect.shrink(1.0).translate(Vec2::new(0.0, 2.0)),
        cr,
        black(70),
    );
    p.rect_filled(rect, cr, body);
    // upper-body tone
    band(
        rect,
        cr,
        rect.top(),
        rect.center().y + 2.0,
        tint(body_hi, if pressed { 90 } else { 200 }),
    );
    // aqua gloss band
    band(
        rect.shrink(3.0),
        CornerRadius::same(r.saturating_sub(3)),
        rect.top(),
        rect.top() + rect.height() * 0.45,
        white(if selected { 70 } else { 120 }),
    );
    // bottom shade
    band(
        rect,
        cr,
        rect.bottom() - rect.height() * 0.28,
        rect.bottom(),
        black(26),
    );

    let edge = if selected { CYAN } else { black(90) };
    p.rect_stroke(rect, cr, Stroke::new(1.0, edge), StrokeKind::Inside);
    if selected {
        p.rect_stroke(
            rect.shrink(2.0),
            CornerRadius::same(r.saturating_sub(2)),
            Stroke::new(1.5, tint(CYAN, 70)),
            StrokeKind::Inside,
        );
    }

    let fg = if selected { Color32::WHITE } else { INK };
    let font = FontId::proportional(rect.height().mul_add(0.38, 4.0).min(16.0));
    p.text(
        rect.center() + Vec2::new(0.0, 1.0),
        Align2::CENTER_CENTER,
        label,
        font.clone(),
        if selected { black(120) } else { white(110) },
    );
    p.text(rect.center(), Align2::CENTER_CENTER, label, font, fg);
    resp
}

/// Translucent "glacier glass" content panel.
pub fn glass_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(white(16))
        .stroke(Stroke::new(1.0, white(44)))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(16.0)
}

/// Classic diagonal hazard stripes, clipped to `rect`. Currently between
/// users (the A/V video placeholder grew up); kept for the next
/// under-construction surface.
#[allow(dead_code)]
pub fn hazard_stripes(p: &egui::Painter, rect: Rect) {
    let clipped = p.with_clip_rect(rect);
    clipped.rect_filled(rect, CornerRadius::ZERO, tint(INK, 230));
    let w = 18.0;
    let mut x = rect.left() - rect.height();
    let mut on = true;
    while x < rect.right() + rect.height() {
        if on {
            let mut m = Mesh::default();
            m.colored_vertex(Pos2::new(x, rect.bottom()), AMBER);
            m.colored_vertex(Pos2::new(x + w, rect.bottom()), AMBER);
            m.colored_vertex(Pos2::new(x + w + rect.height(), rect.top()), AMBER);
            m.colored_vertex(Pos2::new(x + rect.height(), rect.top()), AMBER);
            m.add_triangle(0, 1, 2);
            m.add_triangle(0, 2, 3);
            clipped.add(m);
        }
        on = !on;
        x += w;
    }
    p.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, black(150)),
        StrokeKind::Inside,
    );
}

/// Section heading: orb bullet + spaced uppercase chrome text.
pub fn section_title(ui: &mut Ui, title: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
        orb(ui.painter(), rect.center(), 6.0, CYAN);
        let spaced: String = title.chars().flat_map(|c| [c, '\u{2009}']).collect();
        ui.label(
            egui::RichText::new(spaced.to_uppercase())
                .size(15.0)
                .strong()
                .color(SILVER_HI),
        );
    });
}
