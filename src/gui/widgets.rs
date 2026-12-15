//! Reusable UI controls and Lucide icon glyphs.

use eframe::egui::{self, CornerRadius, Sense, Stroke};

use super::theme;

pub const POWER: &str = "\u{e143}";
pub const CHECK: &str = "\u{e070}";
pub const REFRESH: &str = "\u{e148}";
pub const PROXY: &str = "\u{e41b}";
pub const MOON: &str = "\u{e121}";
pub const SUN: &str = "\u{e17b}";
pub const FOLDER: &str = "\u{e246}";
pub const LOG: &str = "\u{e10b}";
pub const SEND: &str = "\u{e155}";

pub fn icon_text(icon: &str, label: &str, color: egui::Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        icon,
        0.0,
        egui::TextFormat::simple(theme::icon_font(15.0), color),
    );
    if !label.is_empty() {
        job.append(
            label,
            7.0,
            egui::TextFormat::simple(egui::FontId::proportional(13.5), color),
        );
    }
    job
}

pub fn command(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    highlighted: bool,
    enabled: bool,
) -> egui::Response {
    let colors = theme::palette(ui);
    let (ink, fill, border) = if highlighted {
        (colors.on_accent, colors.accent, colors.accent)
    } else {
        (colors.text, colors.sunken, colors.line)
    };
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(icon_text(icon, label, ink))
            .fill(fill)
            .stroke(Stroke::new(1.0, border))
            .min_size(egui::vec2(0.0, 32.0)),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    response
}

pub fn switch(ui: &mut egui::Ui, on: &mut bool, enabled: bool, label: &str) -> egui::Response {
    let size = egui::vec2(38.0, 26.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut resp) = ui.allocate_exact_size(size, sense);
    if enabled && resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, *on, label)
    });

    if ui.is_rect_visible(rect) {
        let colors = theme::palette(ui);
        let rect = rect.shrink2(egui::vec2(3.0, 4.0));
        let how = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
        let track = if *on { colors.accent } else { colors.line };
        let track = if enabled {
            track
        } else {
            track.gamma_multiply(0.55)
        };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same((rect.height() / 2.0) as u8), track);

        let r = rect.height() / 2.0 - 2.0;
        let x = egui::lerp((rect.left() + r + 2.0)..=(rect.right() - r - 2.0), how);
        let knob = if *on { colors.on_accent } else { colors.sunken };
        painter.circle_filled(egui::pos2(x, rect.center().y), r, knob);
    }
    resp
}

pub fn card_frame(colors: &theme::Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(colors.card)
        .stroke(Stroke::new(1.0, colors.line))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(egui::Margin::same(14))
}
