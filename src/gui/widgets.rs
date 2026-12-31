//! Custom-drawn studio widgets and vector icons (no external icon assets).

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind,
    Ui, Vec2, pos2, vec2,
};

use super::theme::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Teal,
    Secondary,
    Ghost,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Studio,
    Editor,
    Library,
    Settings,
    Doctor,
    Display,
    Region,
    Window,
    Record,
    Pause,
    Play,
    Stop,
    Camera,
    Undo,
    Redo,
    ZoomIn,
    ZoomOut,
    Fit,
    Copy,
    Save,
    Folder,
    Trash,
    Refresh,
    Check,
    Alert,
    Close,
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Highlight,
    Text,
    Pixelate,
    Crop,
    Webcam,
    DesktopAudio,
    Mic,
    Sparkle,
    Plus,
    Image,
    Film,
    SkipBack,
    SkipForward,
}

fn p(rect: Rect, x: f32, y: f32) -> Pos2 {
    pos2(
        rect.center().x + x * rect.width() / 2.0,
        rect.center().y + y * rect.height() / 2.0,
    )
}

fn sw(rect: Rect) -> f32 {
    (rect.width() * 0.085).clamp(1.35, 2.4)
}

fn line(painter: &egui::Painter, rect: Rect, a: (f32, f32), b: (f32, f32), w: f32, color: Color32) {
    painter.line_segment([p(rect, a.0, a.1), p(rect, b.0, b.1)], Stroke::new(w, color));
}

fn poly(painter: &egui::Painter, rect: Rect, pts: &[(f32, f32)], w: f32, color: Color32) {
    let points: Vec<Pos2> = pts.iter().map(|(x, y)| p(rect, *x, *y)).collect();
    painter.add(Shape::line(points, Stroke::new(w, color)));
}

fn filled_poly(painter: &egui::Painter, rect: Rect, pts: &[(f32, f32)], color: Color32) {
    let points: Vec<Pos2> = pts.iter().map(|(x, y)| p(rect, *x, *y)).collect();
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
}

fn circle(painter: &egui::Painter, rect: Rect, cx: f32, cy: f32, r: f32, fill: Color32) {
    painter.circle_filled(p(rect, cx, cy), r * rect.width() / 2.0, fill);
}

fn ring(painter: &egui::Painter, rect: Rect, cx: f32, cy: f32, r: f32, w: f32, color: Color32) {
    painter.circle_stroke(p(rect, cx, cy), r * rect.width() / 2.0, Stroke::new(w, color));
}

#[allow(clippy::too_many_arguments)]
fn boxed(
    painter: &egui::Painter,
    rect: Rect,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    radius: f32,
    stroke: Stroke,
) {
    let min = p(rect, x0, y0);
    let max = p(rect, x1, y1);
    let r = Rect::from_two_pos(min, max);
    painter.rect_stroke(
        r,
        CornerRadius::same((radius * rect.width() / 2.0).max(1.0) as u8),
        stroke,
        StrokeKind::Middle,
    );
}

#[allow(clippy::too_many_arguments)]
fn filled_box(
    painter: &egui::Painter,
    rect: Rect,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    radius: f32,
    fill: Color32,
) {
    let r = Rect::from_two_pos(p(rect, x0, y0), p(rect, x1, y1));
    painter.rect_filled(
        r,
        CornerRadius::same((radius * rect.width() / 2.0).max(1.0) as u8),
        fill,
    );
}

fn arc_points(
    center: (f32, f32),
    radius: f32,
    start_deg: f32,
    end_deg: f32,
    segments: usize,
) -> Vec<(f32, f32)> {
    (0..=segments)
        .map(|i| {
            let t = i as f32 / segments as f32;
            let angle = (start_deg + (end_deg - start_deg) * t).to_radians();
            (center.0 + radius * angle.cos(), center.1 + radius * angle.sin())
        })
        .collect()
}

/// Draw a crisp vector icon inside `rect`.
pub fn draw_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let w = sw(rect);
    let stroke = Stroke::new(w, color);
    match icon {
        Icon::Studio => {
            ring(painter, rect, 0.0, 0.0, 0.56, w, color);
            circle(painter, rect, 0.0, 0.0, 0.25, color);
            circle(painter, rect, 0.58, -0.58, 0.19, color);
        }
        Icon::Editor => {
            line(painter, rect, (-0.5, 0.55), (0.38, -0.33), w, color);
            poly(
                painter,
                rect,
                &[(-0.62, 0.64), (-0.5, 0.24), (-0.24, 0.5), (-0.62, 0.64)],
                w,
                color,
            );
            line(painter, rect, (0.24, -0.56), (0.56, -0.24), w, color);
        }
        Icon::Library => {
            filled_box(painter, rect, -0.6, -0.6, -0.08, -0.08, 0.12, color);
            boxed(painter, rect, 0.08, -0.6, 0.6, -0.08, 0.12, stroke);
            boxed(painter, rect, -0.6, 0.08, -0.08, 0.6, 0.12, stroke);
            boxed(painter, rect, 0.08, 0.08, 0.6, 0.6, 0.12, stroke);
        }
        Icon::Settings => {
            for (y, knob) in [(-0.42, -0.2), (0.0, 0.3), (0.42, -0.42)] {
                line(painter, rect, (-0.62, y), (0.62, y), w, color);
                circle(painter, rect, knob, y, 0.17, PANEL);
                ring(painter, rect, knob, y, 0.17, w, color);
            }
        }
        Icon::Doctor => {
            poly(
                painter,
                rect,
                &[
                    (-0.66, 0.04),
                    (-0.32, 0.04),
                    (-0.14, -0.46),
                    (0.1, 0.46),
                    (0.28, 0.04),
                    (0.66, 0.04),
                ],
                w,
                color,
            );
        }
        Icon::Display => {
            boxed(painter, rect, -0.66, -0.56, 0.66, 0.32, 0.14, stroke);
            line(painter, rect, (0.0, 0.32), (0.0, 0.58), w, color);
            line(painter, rect, (-0.32, 0.6), (0.32, 0.6), w, color);
        }
        Icon::Region => {
            poly(
                painter,
                rect,
                &[(-0.6, -0.22), (-0.6, -0.6), (-0.22, -0.6)],
                w,
                color,
            );
            poly(
                painter,
                rect,
                &[(0.22, -0.6), (0.6, -0.6), (0.6, -0.22)],
                w,
                color,
            );
            poly(
                painter,
                rect,
                &[(-0.6, 0.22), (-0.6, 0.6), (-0.22, 0.6)],
                w,
                color,
            );
            poly(painter, rect, &[(0.22, 0.6), (0.6, 0.6), (0.6, 0.22)], w, color);
            filled_poly(painter, rect, &[(0.0, -0.14), (0.14, 0.12), (-0.14, 0.12)], color);
        }
        Icon::Window => {
            boxed(painter, rect, -0.64, -0.56, 0.64, 0.56, 0.12, stroke);
            line(painter, rect, (-0.62, -0.24), (0.62, -0.24), w, color);
            circle(painter, rect, -0.44, -0.4, 0.065, color);
            circle(painter, rect, -0.24, -0.4, 0.065, color);
        }
        Icon::Record => circle(painter, rect, 0.0, 0.0, 0.56, color),
        Icon::Pause => {
            filled_box(painter, rect, -0.48, -0.52, -0.14, 0.52, 0.08, color);
            filled_box(painter, rect, 0.14, -0.52, 0.48, 0.52, 0.08, color);
        }
        Icon::Play => filled_poly(
            painter,
            rect,
            &[(0.62, 0.0), (-0.44, -0.56), (-0.44, 0.56)],
            color,
        ),
        Icon::Stop => filled_box(painter, rect, -0.46, -0.46, 0.46, 0.46, 0.14, color),
        Icon::Camera => {
            boxed(painter, rect, -0.66, -0.38, 0.66, 0.54, 0.16, stroke);
            poly(
                painter,
                rect,
                &[(-0.3, -0.38), (-0.18, -0.6), (0.18, -0.6), (0.3, -0.38)],
                w,
                color,
            );
            ring(painter, rect, 0.0, 0.08, 0.28, w, color);
        }
        Icon::Undo | Icon::Redo => {
            let dir = if icon == Icon::Undo { 1.0 } else { -1.0 };
            let pts: Vec<(f32, f32)> = arc_points((0.0, 0.14), 0.48, 200.0, 340.0, 14)
                .into_iter()
                .map(|(x, y)| (x * dir, y))
                .collect();
            poly(painter, rect, &pts, w, color);
            let tip = (if icon == Icon::Undo { -0.48 } else { 0.48 }, -0.04);
            poly(
                painter,
                rect,
                &[
                    (tip.0 + 0.26 * dir, tip.1 - 0.22),
                    tip,
                    (tip.0 - 0.02 * dir, tip.1 + 0.3),
                ],
                w,
                color,
            );
        }
        Icon::ZoomIn | Icon::ZoomOut => {
            ring(painter, rect, -0.12, -0.12, 0.42, w, color);
            line(painter, rect, (0.2, 0.2), (0.62, 0.62), w * 1.15, color);
            line(painter, rect, (-0.34, -0.12), (0.1, -0.12), w, color);
            if icon == Icon::ZoomIn {
                line(painter, rect, (-0.12, -0.34), (-0.12, 0.1), w, color);
            }
        }
        Icon::Fit => {
            poly(
                painter,
                rect,
                &[(-0.58, -0.24), (-0.58, -0.58), (-0.24, -0.58)],
                w,
                color,
            );
            poly(
                painter,
                rect,
                &[(0.24, -0.58), (0.58, -0.58), (0.58, -0.24)],
                w,
                color,
            );
            poly(
                painter,
                rect,
                &[(-0.58, 0.24), (-0.58, 0.58), (-0.24, 0.58)],
                w,
                color,
            );
            poly(
                painter,
                rect,
                &[(0.24, 0.58), (0.58, 0.58), (0.58, 0.24)],
                w,
                color,
            );
        }
        Icon::Copy => {
            boxed(painter, rect, -0.58, -0.24, 0.24, 0.58, 0.1, stroke);
            boxed(painter, rect, -0.24, -0.58, 0.58, 0.24, 0.1, stroke);
        }
        Icon::Save => {
            boxed(painter, rect, -0.6, -0.6, 0.6, 0.6, 0.1, stroke);
            boxed(painter, rect, -0.34, -0.6, 0.3, -0.22, 0.04, stroke);
            boxed(painter, rect, -0.36, 0.12, 0.36, 0.6, 0.06, stroke);
        }
        Icon::Folder => {
            poly(
                painter,
                rect,
                &[
                    (-0.62, -0.42),
                    (-0.16, -0.42),
                    (0.0, -0.24),
                    (0.62, -0.24),
                    (0.62, 0.5),
                    (-0.62, 0.5),
                    (-0.62, -0.42),
                ],
                w,
                color,
            );
        }
        Icon::Trash => {
            line(painter, rect, (-0.56, -0.42), (0.56, -0.42), w, color);
            poly(
                painter,
                rect,
                &[(-0.2, -0.42), (-0.2, -0.6), (0.2, -0.6), (0.2, -0.42)],
                w,
                color,
            );
            poly(
                painter,
                rect,
                &[(-0.44, -0.42), (-0.36, 0.58), (0.36, 0.58), (0.44, -0.42)],
                w,
                color,
            );
            line(painter, rect, (-0.14, -0.18), (-0.1, 0.36), w, color);
            line(painter, rect, (0.14, -0.18), (0.1, 0.36), w, color);
        }
        Icon::Refresh => {
            let pts = arc_points((0.0, 0.0), 0.5, 40.0, 320.0, 16);
            poly(painter, rect, &pts, w, color);
            poly(
                painter,
                rect,
                &[(0.24, -0.42), (0.4, 0.08), (-0.08, -0.12)],
                w,
                color,
            );
        }
        Icon::Check => poly(
            painter,
            rect,
            &[(-0.55, 0.04), (-0.14, 0.44), (0.58, -0.4)],
            w * 1.15,
            color,
        ),
        Icon::Alert => {
            poly(
                painter,
                rect,
                &[(0.0, -0.58), (0.62, 0.54), (-0.62, 0.54), (0.0, -0.58)],
                w,
                color,
            );
            line(painter, rect, (0.0, -0.2), (0.0, 0.16), w, color);
            circle(painter, rect, 0.0, 0.34, 0.07, color);
        }
        Icon::Close => {
            line(painter, rect, (-0.5, -0.5), (0.5, 0.5), w, color);
            line(painter, rect, (0.5, -0.5), (-0.5, 0.5), w, color);
        }
        Icon::Rect => boxed(painter, rect, -0.62, -0.46, 0.62, 0.46, 0.06, stroke),
        Icon::Ellipse => ring(painter, rect, 0.0, 0.0, 0.56, w, color),
        Icon::Arrow => {
            line(painter, rect, (-0.56, 0.56), (0.48, -0.48), w, color);
            poly(
                painter,
                rect,
                &[(0.06, -0.56), (0.58, -0.58), (0.56, -0.06)],
                w,
                color,
            );
        }
        Icon::Pen => {
            filled_poly(
                painter,
                rect,
                &[
                    (-0.56, 0.56),
                    (-0.36, 0.0),
                    (0.32, -0.56),
                    (0.56, -0.32),
                    (0.0, 0.36),
                ],
                color,
            );
            line(painter, rect, (-0.44, 0.42), (0.46, -0.42), w * 0.7, PANEL_DEEP);
        }
        Icon::Highlight => {
            painter.line_segment(
                [p(rect, -0.56, 0.42), p(rect, 0.42, -0.5)],
                Stroke::new(
                    rect.width() * 0.26,
                    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 150),
                ),
            );
            line(painter, rect, (-0.6, 0.62), (0.06, 0.62), w, color);
            line(painter, rect, (0.24, 0.62), (0.6, 0.62), w, color);
        }
        Icon::Text => {
            line(painter, rect, (-0.5, -0.5), (0.5, -0.5), w * 1.1, color);
            line(painter, rect, (0.0, -0.5), (0.0, 0.56), w * 1.1, color);
            line(painter, rect, (-0.22, 0.56), (0.22, 0.56), w * 1.1, color);
        }
        Icon::Pixelate => {
            let cells = [
                (-0.56, -0.56, true),
                (-0.17, -0.56, false),
                (0.22, -0.56, true),
                (-0.56, -0.17, false),
                (-0.17, -0.17, true),
                (0.22, -0.17, false),
                (-0.56, 0.22, true),
                (-0.17, 0.22, false),
                (0.22, 0.22, true),
            ];
            for (x, y, filled) in cells {
                if filled {
                    filled_box(painter, rect, x, y, x + 0.36, y + 0.36, 0.04, color);
                } else {
                    boxed(painter, rect, x, y, x + 0.36, y + 0.36, 0.04, stroke);
                }
            }
        }
        Icon::Crop => {
            poly(
                painter,
                rect,
                &[(-0.38, -0.62), (-0.38, 0.38), (0.62, 0.38)],
                w,
                color,
            );
            poly(
                painter,
                rect,
                &[
                    (0.38, -0.38),
                    (-0.62, -0.38),
                    (-0.62, 0.62),
                    (0.38, 0.62),
                    (0.38, -0.38),
                ],
                w,
                color,
            );
        }
        Icon::Webcam => {
            boxed(painter, rect, -0.58, -0.4, 0.58, 0.22, 0.14, stroke);
            ring(painter, rect, 0.0, -0.09, 0.22, w, color);
            line(painter, rect, (0.0, 0.22), (0.0, 0.5), w, color);
            line(painter, rect, (-0.34, 0.58), (0.34, 0.58), w, color);
        }
        Icon::DesktopAudio => {
            filled_poly(
                painter,
                rect,
                &[
                    (-0.62, -0.16),
                    (-0.36, -0.16),
                    (-0.04, -0.46),
                    (-0.04, 0.46),
                    (-0.36, 0.16),
                    (-0.62, 0.16),
                ],
                color,
            );
            let pts1 = arc_points((-0.06, 0.0), 0.3, -48.0, 48.0, 8);
            poly(painter, rect, &pts1, w, color);
            let pts2 = arc_points((-0.06, 0.0), 0.56, -48.0, 48.0, 10);
            poly(painter, rect, &pts2, w, color);
        }
        Icon::Mic => {
            boxed(painter, rect, -0.2, -0.62, 0.2, 0.12, 0.2, stroke);
            let pts = arc_points((0.0, -0.06), 0.38, 0.0, 180.0, 12);
            poly(painter, rect, &pts, w, color);
            line(painter, rect, (0.0, 0.32), (0.0, 0.62), w, color);
            line(painter, rect, (-0.24, 0.62), (0.24, 0.62), w, color);
        }
        Icon::Sparkle => {
            filled_poly(
                painter,
                rect,
                &[
                    (0.0, -0.64),
                    (0.16, -0.16),
                    (0.64, 0.0),
                    (0.16, 0.16),
                    (0.0, 0.64),
                    (-0.16, 0.16),
                    (-0.64, 0.0),
                    (-0.16, -0.16),
                ],
                color,
            );
        }
        Icon::Plus => {
            line(painter, rect, (-0.5, 0.0), (0.5, 0.0), w, color);
            line(painter, rect, (0.0, -0.5), (0.0, 0.5), w, color);
        }
        Icon::Image => {
            boxed(painter, rect, -0.62, -0.52, 0.62, 0.52, 0.12, stroke);
            circle(painter, rect, -0.28, -0.2, 0.12, color);
            poly(
                painter,
                rect,
                &[(-0.54, 0.4), (-0.14, 0.0), (0.1, 0.22), (0.3, 0.02), (0.56, 0.34)],
                w,
                color,
            );
        }
        Icon::Film => {
            boxed(painter, rect, -0.62, -0.5, 0.62, 0.5, 0.1, stroke);
            line(painter, rect, (-0.62, -0.2), (0.62, -0.2), w, color);
            line(painter, rect, (-0.62, 0.2), (0.62, 0.2), w, color);
            filled_poly(
                painter,
                rect,
                &[(0.34, 0.0), (-0.16, -0.18), (-0.16, 0.18)],
                color,
            );
        }
        Icon::SkipBack => {
            filled_box(painter, rect, -0.62, -0.5, -0.44, 0.5, 0.06, color);
            filled_poly(painter, rect, &[(0.52, -0.52), (-0.2, 0.0), (0.52, 0.52)], color);
        }
        Icon::SkipForward => {
            filled_box(painter, rect, 0.44, -0.5, 0.62, 0.5, 0.06, color);
            filled_poly(painter, rect, &[(-0.52, -0.52), (0.2, 0.0), (-0.52, 0.52)], color);
        }
    }
}

/// Reelix brand mark.
pub fn draw_logo(painter: &egui::Painter, rect: Rect) {
    let radius = (rect.width() * 0.28) as u8;
    painter.rect_filled(rect, CornerRadius::same(radius), ACCENT);
    painter.rect_stroke(
        rect,
        CornerRadius::same(radius),
        Stroke::new(1.0_f32, Color32::from_white_alpha(35)),
        StrokeKind::Inside,
    );
    let c = rect.center();
    let r = rect.width() * 0.27;
    painter.circle_stroke(c, r, Stroke::new(rect.width() * 0.1, ACCENT_TEXT));
    painter.circle_filled(c, r * 0.46, ACCENT_TEXT);
    let dot = pos2(
        rect.right() - rect.width() * 0.26,
        rect.top() + rect.height() * 0.26,
    );
    painter.circle_filled(dot, rect.width() * 0.095, Color32::from_rgb(255, 244, 226));
}

struct ButtonStyle {
    fill: Color32,
    hover: Color32,
    pressed: Color32,
    text: Color32,
    border: Color32,
    border_hover: Color32,
}

fn button_style(kind: ButtonKind, enabled: bool) -> ButtonStyle {
    if !enabled {
        return ButtonStyle {
            fill: match kind {
                ButtonKind::Ghost => Color32::TRANSPARENT,
                _ => Color32::from_rgb(20, 25, 36),
            },
            hover: Color32::from_rgb(20, 25, 36),
            pressed: Color32::from_rgb(20, 25, 36),
            text: FAINT,
            border: BORDER_SOFT,
            border_hover: BORDER_SOFT,
        };
    }
    match kind {
        ButtonKind::Primary => ButtonStyle {
            fill: ACCENT,
            hover: ACCENT_HOVER,
            pressed: ACCENT_PRESSED,
            text: ACCENT_TEXT,
            border: Color32::TRANSPARENT,
            border_hover: Color32::TRANSPARENT,
        },
        ButtonKind::Teal => ButtonStyle {
            fill: TEAL,
            hover: Color32::from_rgb(88, 226, 212),
            pressed: Color32::from_rgb(48, 190, 175),
            text: TEAL_TEXT,
            border: Color32::TRANSPARENT,
            border_hover: Color32::TRANSPARENT,
        },
        ButtonKind::Secondary => ButtonStyle {
            fill: PANEL_ALT,
            hover: PANEL_HOVER,
            pressed: Color32::from_rgb(32, 42, 60),
            text: TEXT,
            border: BORDER,
            border_hover: Color32::from_rgb(58, 70, 94),
        },
        ButtonKind::Ghost => ButtonStyle {
            fill: Color32::TRANSPARENT,
            hover: PANEL_HOVER,
            pressed: Color32::from_rgb(32, 42, 60),
            text: MUTED,
            border: Color32::TRANSPARENT,
            border_hover: BORDER_SOFT,
        },
        ButtonKind::Danger => ButtonStyle {
            fill: DANGER_SOFT,
            hover: Color32::from_rgb(76, 28, 33),
            pressed: Color32::from_rgb(60, 22, 26),
            text: DANGER,
            border: Color32::from_rgb(104, 40, 46),
            border_hover: Color32::from_rgb(150, 58, 66),
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_button(
    ui: &mut Ui,
    label: &str,
    kind: ButtonKind,
    icon: Option<Icon>,
    enabled: bool,
    min_width: f32,
    height: f32,
    font_size: f32,
    pad_x: f32,
) -> Response {
    let font = FontId::proportional(font_size);
    let style = button_style(kind, enabled);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, style.text);
    let icon_size = if icon.is_some() { font_size * 1.15 } else { 0.0 };
    let gap = if icon.is_some() { 7.0 } else { 0.0 };
    let width = (galley.size().x + icon_size + gap + pad_x * 2.0).max(min_width);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if pressed {
            style.pressed
        } else if hovered {
            style.hover
        } else {
            style.fill
        };
        let radius = (height * 0.3).clamp(8.0, 14.0);
        if fill != Color32::TRANSPARENT {
            painter.rect_filled(rect, CornerRadius::same(radius as u8), fill);
        }
        let border = if hovered { style.border_hover } else { style.border };
        if border != Color32::TRANSPARENT {
            painter.rect_stroke(
                rect,
                CornerRadius::same(radius as u8),
                Stroke::new(1.0_f32, border),
                StrokeKind::Inside,
            );
        }
        if response.has_focus() && enabled {
            painter.rect_stroke(
                rect.expand(1.5),
                CornerRadius::same((radius + 2.0) as u8),
                Stroke::new(1.2_f32, Color32::from_white_alpha(110)),
                StrokeKind::Middle,
            );
        }
        let content_w = icon_size + gap + galley.size().x;
        let start_x = rect.center().x - content_w / 2.0;
        let y_off = if pressed { 1.0 } else { 0.0 };
        if let Some(icon) = icon {
            let ir = Rect::from_center_size(
                pos2(start_x + icon_size / 2.0, rect.center().y + y_off),
                Vec2::splat(icon_size),
            );
            draw_icon(painter, ir, icon, style.text);
        }
        let text_pos = pos2(
            start_x + icon_size + gap,
            rect.center().y - galley.size().y / 2.0 + y_off,
        );
        painter.galley(text_pos, galley, style.text);
    }
    response.on_hover_cursor(if enabled {
        CursorIcon::PointingHand
    } else {
        CursorIcon::Default
    })
}

pub fn button(ui: &mut Ui, label: &str, kind: ButtonKind) -> Response {
    let enabled = ui.is_enabled();
    draw_button(ui, label, kind, None, enabled, 0.0, 36.0, 13.5, 16.0)
}

pub fn button_enabled(ui: &mut Ui, label: &str, kind: ButtonKind, enabled: bool) -> Response {
    draw_button(ui, label, kind, None, enabled, 0.0, 36.0, 13.5, 16.0)
}

pub fn button_icon(ui: &mut Ui, label: &str, kind: ButtonKind, icon: Icon) -> Response {
    let enabled = ui.is_enabled();
    draw_button(ui, label, kind, Some(icon), enabled, 0.0, 36.0, 13.5, 16.0)
}

pub fn button_large(
    ui: &mut Ui,
    label: &str,
    kind: ButtonKind,
    icon: Option<Icon>,
    enabled: bool,
    min_width: f32,
) -> Response {
    draw_button(ui, label, kind, icon, enabled, min_width, 48.0, 15.0, 22.0)
}

pub fn button_small(
    ui: &mut Ui,
    label: &str,
    kind: ButtonKind,
    icon: Option<Icon>,
    enabled: bool,
) -> Response {
    draw_button(ui, label, kind, icon, enabled, 0.0, 30.0, 12.5, 12.0)
}

/// A square icon-only button. `selected` highlights it with the accent tint.
pub fn icon_button(ui: &mut Ui, icon: Icon, tooltip: &str, selected: bool, enabled: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(34.0, 34.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hovered = enabled && response.hovered();
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if selected {
            ACCENT_SOFT
        } else if hovered {
            PANEL_HOVER
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            painter.rect_filled(rect, CornerRadius::same(9), fill);
        }
        if selected {
            painter.rect_stroke(
                rect,
                CornerRadius::same(9),
                Stroke::new(1.0_f32, rgb(120, 56, 46)),
                StrokeKind::Inside,
            );
        }
        let color = if !enabled {
            FAINT
        } else if selected {
            ACCENT
        } else if hovered {
            TEXT
        } else {
            MUTED
        };
        let ir = Rect::from_center_size(rect.center(), Vec2::splat(18.0));
        draw_icon(painter, ir, icon, color);
    }
    let response = response.on_hover_cursor(if enabled {
        CursorIcon::PointingHand
    } else {
        CursorIcon::Default
    });
    if !tooltip.is_empty() {
        response.on_hover_text(tooltip)
    } else {
        response
    }
}

/// Animated-feeling on/off switch.
pub fn toggle(ui: &mut Ui, value: &mut bool) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(42.0, 24.0), Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool(response.id, *value);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let track = lerp_color(rgb(38, 47, 64), ACCENT, t);
        let radius = CornerRadius::same(12);
        painter.rect_filled(rect, radius, track);
        if response.hovered() {
            painter.rect_stroke(
                rect.expand(1.5),
                CornerRadius::same(13),
                Stroke::new(1.0_f32, Color32::from_white_alpha(45)),
                StrokeKind::Middle,
            );
        }
        let knob_x = rect.left() + 12.0 + t * (rect.width() - 24.0);
        painter.circle_filled(
            pos2(knob_x, rect.center().y + 1.0),
            9.0,
            Color32::from_black_alpha(70),
        );
        painter.circle_filled(
            pos2(knob_x, rect.center().y),
            8.5,
            if *value {
                Color32::from_rgb(255, 248, 240)
            } else {
                rgb(205, 214, 228)
            },
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// Row of single-select chips. Returns the newly selected value when clicked.
pub fn chips<T: Copy + PartialEq>(ui: &mut Ui, options: &[(T, &str)], selected: T) -> Option<T> {
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (value, label) in options {
            let is_selected = *value == selected;
            let clicked = chip(ui, label, is_selected, true);
            if clicked && !is_selected {
                chosen = Some(*value);
            }
        }
    });
    chosen
}

/// A selectable pill chip (also used for nav filters and tools).
pub fn chip(ui: &mut Ui, label: &str, selected: bool, enabled: bool) -> bool {
    let (fg, bg, border) = if !enabled {
        (FAINT, Color32::from_rgb(19, 24, 35), BORDER_SOFT)
    } else if selected {
        (ACCENT, ACCENT_SOFT, rgb(116, 54, 45))
    } else {
        (MUTED, PANEL_ALT, BORDER)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.5), fg);
    let width = galley.size().x + 24.0;
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, 30.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let hovered = enabled && response.hovered();
        let fill = if hovered && !selected { PANEL_HOVER } else { bg };
        painter.rect_filled(rect, CornerRadius::same(9), fill);
        painter.rect_stroke(
            rect,
            CornerRadius::same(9),
            Stroke::new(
                1.0_f32,
                if hovered && !selected {
                    rgb(58, 70, 94)
                } else {
                    border
                },
            ),
            StrokeKind::Inside,
        );
        let text_color = if hovered && !selected && enabled { TEXT } else { fg };
        painter.galley(
            pos2(
                rect.center().x - galley.size().x / 2.0,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            text_color,
        );
    }
    response.clicked() && enabled
}

/// Small rounded status pill. Returns the response for optional clicks.
pub fn pill(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(12.0), fg);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 20.0, 26.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(13), bg);
    painter.galley(
        pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        fg,
    );
    response
}

/// A softly tinted card for quick toggle rows.
pub fn option_row(ui: &mut Ui, icon: Icon, title: &str, subtitle: &str, enabled: &mut bool) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(PANEL_DEEP)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::same(10),
                    if *enabled { ACCENT_SOFT } else { PANEL_ALT },
                );
                draw_icon(
                    ui.painter(),
                    Rect::from_center_size(rect.center(), Vec2::splat(19.0)),
                    icon,
                    if *enabled { ACCENT } else { MUTED },
                );
                ui.add_space(2.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(egui::RichText::new(title).size(13.5).color(TEXT));
                    ui.label(egui::RichText::new(subtitle).size(11.5).color(MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if toggle(ui, enabled).changed() {
                        changed = true;
                    }
                });
            });
        });
    changed
}

/// Horizontal divider line.
pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0_f32, BORDER_SOFT),
    );
}

/// A labelled custom progress bar.
pub fn progress_bar(ui: &mut Ui, fraction: f32, color: Color32, height: f32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same((height / 2.0) as u8), rgb(24, 31, 45));
    let f = fraction.clamp(0.0, 1.0);
    if f > 0.001 {
        let fill = Rect::from_min_size(rect.min, vec2(rect.width() * f, rect.height()));
        painter.rect_filled(fill, CornerRadius::same((height / 2.0) as u8), color);
    }
}
