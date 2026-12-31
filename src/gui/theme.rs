//! Reelix studio visual identity: palette, typography and egui style.

use std::fs;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke,
    TextStyle, Visuals,
};

// Core surfaces
pub const BG: Color32 = Color32::from_rgb(11, 14, 20);
pub const SIDEBAR: Color32 = Color32::from_rgb(8, 10, 15);
pub const PANEL: Color32 = Color32::from_rgb(17, 22, 33);
pub const PANEL_ALT: Color32 = Color32::from_rgb(22, 28, 41);
pub const PANEL_HOVER: Color32 = Color32::from_rgb(28, 36, 52);
pub const PANEL_DEEP: Color32 = Color32::from_rgb(13, 17, 26);
pub const BORDER: Color32 = Color32::from_rgb(35, 43, 58);
pub const BORDER_SOFT: Color32 = Color32::from_rgb(25, 32, 46);
pub const CANVAS_BG: Color32 = Color32::from_rgb(7, 9, 14);

// Text
pub const TEXT: Color32 = Color32::from_rgb(242, 245, 250);
pub const MUTED: Color32 = Color32::from_rgb(154, 164, 184);
pub const FAINT: Color32 = Color32::from_rgb(102, 112, 133);

// Accents
pub const ACCENT: Color32 = Color32::from_rgb(255, 107, 87);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(255, 128, 110);
pub const ACCENT_PRESSED: Color32 = Color32::from_rgb(232, 88, 70);
pub const ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(48, 24, 22, 255);
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(30, 10, 7);
pub const TEAL: Color32 = Color32::from_rgb(62, 214, 197);
pub const TEAL_TEXT: Color32 = Color32::from_rgb(5, 31, 29);
pub const RECORD: Color32 = Color32::from_rgb(255, 77, 90);
pub const SUCCESS: Color32 = Color32::from_rgb(78, 222, 147);
pub const SUCCESS_SOFT: Color32 = Color32::from_rgb(17, 42, 32);
pub const WARNING: Color32 = Color32::from_rgb(250, 190, 70);
pub const WARNING_SOFT: Color32 = Color32::from_rgb(48, 38, 18);
pub const DANGER: Color32 = Color32::from_rgb(255, 122, 122);
pub const DANGER_SOFT: Color32 = Color32::from_rgb(55, 22, 26);
pub const INFO: Color32 = Color32::from_rgb(110, 178, 255);
pub const INFO_SOFT: Color32 = Color32::from_rgb(20, 34, 54);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Studio,
    Video,
    Editor,
    Library,
    Settings,
    Doctor,
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Page::Studio => "Capture Studio",
            Page::Video => "Video Studio",
            Page::Editor => "Screenshot Editor",
            Page::Library => "Capture Library",
            Page::Settings => "Settings",
            Page::Doctor => "System Doctor",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Page::Studio => "Record your screen or grab a screenshot — ready when you are.",
            Page::Video => "Play, trim, combine, crop and title your recordings — then export an MP4.",
            Page::Editor => "Annotate, crop, redact and polish screenshots before sharing.",
            Page::Library => "Every recording and screenshot you have captured with Reelix.",
            Page::Settings => "Defaults for recording, audio, webcam and screenshots.",
            Page::Doctor => "Check your display, FFmpeg, encoders, audio and capture folders.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

pub fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub fn to_egui_color(rgba: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3])
}

pub fn apply_theme(ctx: &Context) {
    install_fonts(ctx);

    let mut style = (*ctx.style()).clone();
    style.visuals = build_visuals();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size = egui::vec2(36.0, 32.0);
    style.spacing.window_margin = egui::Margin::same(18);
    style.spacing.menu_margin = egui::Margin::same(8);
    style.spacing.combo_width = 260.0;
    style.spacing.scroll = egui::style::ScrollStyle::thin();
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(14.0));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(14.0));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(12.0));
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(24.0));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(14.0));
    ctx.set_style(style);
}

fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let mut changed = false;
    let candidates: [(&str, &str, FontFamily); 3] = [
        (
            "reelix-sans",
            "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
            FontFamily::Proportional,
        ),
        (
            "reelix-mono",
            "/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf",
            FontFamily::Monospace,
        ),
        (
            "reelix-sans-fallback",
            "/usr/share/fonts/gnu-free/FreeSans.otf",
            FontFamily::Proportional,
        ),
    ];
    for (name, path, family) in candidates {
        if let Ok(bytes) = fs::read(path) {
            fonts
                .font_data
                .insert(name.to_string(), Arc::new(FontData::from_owned(bytes)));
            if let Some(list) = fonts.families.get_mut(&family) {
                if name == "reelix-sans-fallback" {
                    list.push(name.to_string());
                } else {
                    list.insert(0, name.to_string());
                }
            }
            changed = true;
        }
    }
    if changed {
        ctx.set_fonts(fonts);
    }
}

fn build_visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.dark_mode = true;
    v.override_text_color = None;
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = PANEL_DEEP;
    v.faint_bg_color = PANEL_ALT;
    v.code_bg_color = PANEL_DEEP;
    v.hyperlink_color = TEAL;
    v.warn_fg_color = WARNING;
    v.error_fg_color = DANGER;
    v.window_stroke = Stroke::new(1.0_f32, BORDER);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_shadow = Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    v.popup_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(255, 107, 87, 70);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.weak_bg_fill = PANEL;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SOFT);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(10);
    v.widgets.inactive.bg_fill = PANEL_ALT;
    v.widgets.inactive.weak_bg_fill = PANEL_ALT;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.inactive.corner_radius = CornerRadius::same(9);
    v.widgets.hovered.bg_fill = PANEL_HOVER;
    v.widgets.hovered.weak_bg_fill = PANEL_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(58, 70, 94));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.hovered.corner_radius = CornerRadius::same(9);
    v.widgets.active.bg_fill = Color32::from_rgb(34, 44, 64);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(34, 44, 64);
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.active.corner_radius = CornerRadius::same(9);
    v.widgets.open.bg_fill = PANEL_HOVER;
    v.widgets.open.weak_bg_fill = PANEL_HOVER;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.open.corner_radius = CornerRadius::same(9);
    v
}

/// Blend two opaque colors. Used for smooth, deterministic gradient shapes
/// (opaque concentric fills render identically on every GL driver).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Paint a smooth radial glow by stacking opaque circles from the outside in,
/// blending from `base` toward `tint` with a soft falloff.
pub fn radial_glow(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    base: Color32,
    tint: Color32,
    strength: f32,
) {
    const STEPS: usize = 40;
    for step in (1..=STEPS).rev() {
        let t = step as f32 / STEPS as f32;
        let falloff = (1.0 - t).powf(1.7);
        let color = mix(base, tint, strength * falloff);
        painter.circle_filled(center, radius * t, color);
    }
}

/// Draw a subtle studio backdrop: base fill plus two soft ambient glows.
pub fn paint_backdrop(ui: &egui::Ui) {
    let rect = ui.max_rect();
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::ZERO, BG);
    radial_glow(
        painter,
        egui::pos2(rect.left() + 150.0, rect.bottom() + 40.0),
        430.0,
        BG,
        Color32::from_rgb(28, 112, 110),
        0.22,
    );
    radial_glow(
        painter,
        egui::pos2(rect.right() - 30.0, rect.top() - 10.0),
        390.0,
        BG,
        Color32::from_rgb(150, 62, 50),
        0.20,
    );
}
