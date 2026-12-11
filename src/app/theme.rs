//! Colors, fonts and widget styling.

use crate::model::VmState;
use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    /// Window background (central area).
    pub bg: Color32,
    /// Side and top panels.
    pub panel: Color32,
    /// Cards and grouped content.
    pub card: Color32,
    pub card_hover: Color32,
    pub stroke: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub running: Color32,
    pub off: Color32,
    pub paused: Color32,
    pub saved: Color32,
    pub busy: Color32,
    pub danger: Color32,
    pub warn: Color32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                dark,
                bg: Color32::from_rgb(0x16, 0x18, 0x1d),
                panel: Color32::from_rgb(0x1b, 0x1e, 0x24),
                card: Color32::from_rgb(0x22, 0x26, 0x2e),
                card_hover: Color32::from_rgb(0x2a, 0x2f, 0x39),
                stroke: Color32::from_rgb(0x30, 0x35, 0x40),
                text: Color32::from_rgb(0xe6, 0xe9, 0xef),
                text_dim: Color32::from_rgb(0x95, 0x9c, 0xab),
                accent: Color32::from_rgb(0x5b, 0x9d, 0xff),
                on_accent: Color32::from_rgb(0x0b, 0x12, 0x20),
                running: Color32::from_rgb(0x3f, 0xcf, 0x8e),
                off: Color32::from_rgb(0x7d, 0x85, 0x94),
                paused: Color32::from_rgb(0xf2, 0xb1, 0x3c),
                saved: Color32::from_rgb(0x6c, 0xb2, 0xf5),
                busy: Color32::from_rgb(0xc5, 0x8a, 0xf9),
                danger: Color32::from_rgb(0xf0, 0x61, 0x5d),
                warn: Color32::from_rgb(0xf2, 0xb1, 0x3c),
            }
        } else {
            Self {
                dark,
                bg: Color32::from_rgb(0xf6, 0xf7, 0xf9),
                panel: Color32::from_rgb(0xec, 0xee, 0xf2),
                card: Color32::from_rgb(0xff, 0xff, 0xff),
                card_hover: Color32::from_rgb(0xf0, 0xf4, 0xfb),
                stroke: Color32::from_rgb(0xd6, 0xda, 0xe2),
                text: Color32::from_rgb(0x1c, 0x21, 0x2b),
                text_dim: Color32::from_rgb(0x5e, 0x67, 0x78),
                accent: Color32::from_rgb(0x1f, 0x6f, 0xeb),
                on_accent: Color32::WHITE,
                running: Color32::from_rgb(0x1a, 0x9b, 0x5f),
                off: Color32::from_rgb(0x7a, 0x83, 0x94),
                paused: Color32::from_rgb(0xb7, 0x79, 0x0a),
                saved: Color32::from_rgb(0x1f, 0x78, 0xc8),
                busy: Color32::from_rgb(0x8a, 0x4f, 0xd0),
                danger: Color32::from_rgb(0xd1, 0x34, 0x38),
                warn: Color32::from_rgb(0xb7, 0x79, 0x0a),
            }
        }
    }

    pub fn state(&self, state: VmState) -> Color32 {
        match state {
            VmState::Running => self.running,
            VmState::Off | VmState::Other => self.off,
            VmState::Paused => self.paused,
            VmState::Saved => self.saved,
            _ => self.busy,
        }
    }

    /// A translucent version of `color` for badge and selection backgrounds.
    pub fn tint(&self, color: Color32) -> Color32 {
        color.gamma_multiply(if self.dark { 0.18 } else { 0.14 })
    }
}

/// Installs fonts. Called once at startup.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    // Use the platform UI font when it is available so the application
    // looks at home on Windows.
    let candidates = [
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "/mnt/c/Windows/Fonts/segoeui.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "ui".to_owned());
            break;
        }
    }
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context, dark: bool) {
    let p = Palette::new(dark);
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Heading, FontId::proportional(21.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        let s = &mut style.spacing;
        s.item_spacing = egui::vec2(8.0, 7.0);
        s.button_padding = egui::vec2(11.0, 5.0);
        s.interact_size.y = 28.0;
        s.menu_margin = egui::Margin::same(6);
        s.window_margin = egui::Margin::same(16);
        s.indent = 18.0;
        s.combo_width = 160.0;
        s.scroll.bar_width = 8.0;
        s.scroll.floating = true;

        let radius = CornerRadius::same(6);
        let v = &mut style.visuals;
        *v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.panel_fill = p.bg;
        v.window_fill = p.panel;
        v.window_stroke = Stroke::new(1.0, p.stroke);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.extreme_bg_color = if dark { Color32::from_rgb(0x11, 0x13, 0x17) } else { Color32::WHITE };
        v.faint_bg_color = p.card;
        v.hyperlink_color = p.accent;
        v.selection.bg_fill = p.tint(p.accent).gamma_multiply(2.0);
        v.selection.stroke = Stroke::new(1.0, p.accent);
        v.warn_fg_color = p.warn;
        v.error_fg_color = p.danger;
        v.override_text_color = None;

        let w = &mut v.widgets;
        w.noninteractive.bg_fill = p.card;
        w.noninteractive.weak_bg_fill = p.card;
        w.noninteractive.bg_stroke = Stroke::new(1.0, p.stroke);
        w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
        w.noninteractive.corner_radius = radius;

        w.inactive.bg_fill = p.card_hover;
        w.inactive.weak_bg_fill = p.card_hover;
        w.inactive.bg_stroke = Stroke::new(1.0, p.stroke);
        w.inactive.fg_stroke = Stroke::new(1.0, p.text);
        w.inactive.corner_radius = radius;

        let hover = if dark { Color32::from_rgb(0x34, 0x3a, 0x47) } else { Color32::from_rgb(0xe3, 0xe9, 0xf4) };
        w.hovered.bg_fill = hover;
        w.hovered.weak_bg_fill = hover;
        w.hovered.bg_stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.7));
        w.hovered.fg_stroke = Stroke::new(1.0, p.text);
        w.hovered.corner_radius = radius;
        w.hovered.expansion = 0.0;

        let active = if dark { Color32::from_rgb(0x3d, 0x45, 0x55) } else { Color32::from_rgb(0xd5, 0xde, 0xee) };
        w.active.bg_fill = active;
        w.active.weak_bg_fill = active;
        w.active.bg_stroke = Stroke::new(1.0, p.accent);
        w.active.fg_stroke = Stroke::new(1.0, p.text);
        w.active.corner_radius = radius;
        w.active.expansion = 0.0;

        w.open.bg_fill = active;
        w.open.weak_bg_fill = active;
        w.open.bg_stroke = Stroke::new(1.0, p.stroke);
        w.open.fg_stroke = Stroke::new(1.0, p.text);
        w.open.corner_radius = radius;
    });
}
