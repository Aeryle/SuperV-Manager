//! Small reusable widgets.

use super::theme::Palette;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use egui_phosphor::regular as icons;
use std::collections::VecDeque;

/// Limits how wide the following content may grow, without ever exceeding
/// the space that is actually available.
pub fn cap_width(ui: &mut Ui, max: f32) {
    let width = ui.available_width().min(max);
    ui.set_max_width(width);
}

/// A rounded container for grouped content.
pub fn card_frame(p: &Palette) -> Frame {
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.stroke))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
}

pub fn card<R>(ui: &mut Ui, p: &Palette, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    card_frame(p)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

/// A card with an icon + title header.
pub fn section<R>(
    ui: &mut Ui,
    p: &Palette,
    icon: &str,
    title: &str,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    card(ui, p, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon).size(17.0).color(p.accent));
            ui.label(RichText::new(title).size(15.0).strong());
        });
        ui.add_space(4.0);
        add_contents(ui)
    })
}

/// A small colored pill, used for VM states and tags.
pub fn badge(ui: &mut Ui, p: &Palette, text: &str, color: Color32) -> Response {
    Frame::new()
        .fill(p.tint(color))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 3.5, color);
                ui.label(RichText::new(text).size(12.0).color(color));
            });
        })
        .response
}

/// A plain text tag without the state dot.
pub fn tag(ui: &mut Ui, p: &Palette, text: &str, color: Color32) -> Response {
    Frame::new()
        .fill(p.tint(color))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).color(color));
        })
        .response
}

pub fn primary_button(ui: &mut Ui, p: &Palette, text: impl Into<String>) -> Response {
    ui.add(primary(p, text))
}

pub fn primary<'a>(p: &Palette, text: impl Into<String>) -> egui::Button<'a> {
    egui::Button::new(RichText::new(text).color(p.on_accent).strong()).fill(p.accent)
}

pub fn danger<'a>(p: &Palette, text: impl Into<String>) -> egui::Button<'a> {
    egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(if p.dark {
        Color32::from_rgb(0xb8, 0x3b, 0x3b)
    } else {
        p.danger
    })
}

/// A borderless icon-only button with a tooltip.
pub fn icon_button(ui: &mut Ui, icon: &str, tooltip: &str) -> Response {
    ui.add(egui::Button::new(RichText::new(icon).size(16.0)).frame_when_inactive(false))
        .on_hover_text(tooltip)
}

/// "Icon  Label" button text.
pub fn icon_text(icon: &str, text: &str) -> String {
    format!("{icon}  {text}")
}

/// A thin horizontal usage bar.
pub fn meter(ui: &mut Ui, p: &Palette, fraction: f32, width: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 6.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let radius = CornerRadius::same(3);
        ui.painter().rect_filled(rect, radius, p.stroke);
        let mut fill = rect;
        fill.set_width(rect.width() * fraction.clamp(0.0, 1.0));
        if fill.width() >= 1.0 {
            ui.painter().rect_filled(fill, radius, color);
        }
    }
    response
}

/// A filled line chart of recent samples (0..=100).
pub fn sparkline(ui: &mut Ui, p: &Palette, samples: &VecDeque<f32>, size: Vec2, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(4), p.tint(color).gamma_multiply(0.5));
    if samples.len() < 2 {
        return response;
    }
    // Leave headroom so a flat low line is still visible.
    let peak = samples.iter().copied().fold(25.0_f32, f32::max).min(100.0);
    let capacity = super::HISTORY_LEN.max(samples.len());
    let step = rect.width() / (capacity - 1) as f32;
    let offset = (capacity - samples.len()) as f32 * step;
    let points: Vec<egui::Pos2> = samples
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = rect.left() + offset + i as f32 * step;
            let y = rect.bottom() - 1.0 - (v / peak).clamp(0.0, 1.0) * (rect.height() - 3.0);
            egui::pos2(x, y)
        })
        .collect();
    // Area fill as a strip of quads, then the line on top.
    let fill = color.gamma_multiply(0.22);
    let mut mesh = egui::Mesh::default();
    for pair in points.windows(2) {
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(pair[0], fill);
        mesh.colored_vertex(pair[1], fill);
        mesh.colored_vertex(egui::pos2(pair[1].x, rect.bottom()), fill);
        mesh.colored_vertex(egui::pos2(pair[0].x, rect.bottom()), fill);
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    painter.add(egui::Shape::mesh(mesh));
    painter.add(egui::Shape::line(points, Stroke::new(1.5, color)));
    response
}

/// Centered placeholder for empty lists and missing data.
pub fn empty_state(ui: &mut Ui, p: &Palette, icon: &str, title: &str, hint: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(28.0);
        ui.label(RichText::new(icon).size(44.0).color(p.text_dim));
        ui.add_space(6.0);
        ui.label(RichText::new(title).size(17.0).strong());
        if !hint.is_empty() {
            ui.label(RichText::new(hint).color(p.text_dim));
        }
        ui.add_space(16.0);
    });
}

/// A row in a two-column key/value grid.
pub fn kv(ui: &mut Ui, p: &Palette, key: &str, value: impl Into<egui::WidgetText>) {
    ui.label(RichText::new(key).color(p.text_dim));
    ui.add(egui::Label::new(value).wrap());
    ui.end_row();
}

/// An inline notice with an icon; `color` conveys severity.
pub fn notice(ui: &mut Ui, p: &Palette, icon: &str, color: Color32, text: &str) {
    Frame::new()
        .fill(p.tint(color))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(icon).size(17.0).color(color));
                ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
            });
        });
}

pub fn info(ui: &mut Ui, p: &Palette, text: &str) {
    notice(ui, p, icons::INFO, p.accent, text);
}

pub fn warning(ui: &mut Ui, p: &Palette, text: &str) {
    notice(ui, p, icons::WARNING, p.warn, text);
}

/// Dimmed helper text under a control.
pub fn hint(ui: &mut Ui, p: &Palette, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.text_dim)).wrap());
}

/// A text field with a trailing "Browse" button. Returns `true` when the
/// button was clicked.
pub fn path_field(ui: &mut Ui, value: &mut String, hint_text: &str, width: f32) -> bool {
    let mut browse = false;
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint_text)
                .desired_width(width),
        );
        browse = ui
            .button(icons::FOLDER_OPEN)
            .on_hover_text(t!("Browse…"))
            .clicked();
    });
    browse
}

/// Size editor in GB backed by a byte count.
pub fn size_gb(ui: &mut Ui, bytes: &mut u64, range: std::ops::RangeInclusive<f64>) -> Response {
    let mut gb = *bytes as f64 / crate::util::GB as f64;
    let response = ui.add(
        egui::DragValue::new(&mut gb)
            .range(range)
            .speed(0.5)
            .max_decimals(1)
            .suffix(format!(" {}", t!("GB"))),
    );
    if response.changed() {
        // Hyper-V wants memory in multiples of 2 MB; this keeps sizes tidy.
        let mb = (gb * 1024.0 / 2.0).round() as u64 * 2;
        *bytes = mb * crate::util::MB;
    }
    response
}

/// Paints a hover/selection background behind a full-width row.
pub fn row_background(ui: &Ui, p: &Palette, rect: egui::Rect, selected: bool, hovered: bool) {
    if selected {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), p.tint(p.accent).gamma_multiply(1.5));
    } else if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), p.card_hover);
    }
}

/// Outline used to highlight drop targets.
pub fn drop_outline(ui: &Ui, p: &Palette, rect: egui::Rect) {
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.5, p.accent),
        StrokeKind::Inside,
    );
}
