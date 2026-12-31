//! Frozen-screen region and window picker overlay.
//!
//! The main Reelix process re-executes itself with the hidden `__picker`
//! command. The helper shows a borderless, always-on-top egui window over a
//! screenshot of the desktop, lets the user drag a region or click a window,
//! and writes the chosen geometry as `x,y,w,h` to an output file. Exit code 0
//! means a selection was written; exit code 2 means the user cancelled.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, CursorIcon, FontId, Pos2, Rect as EguiRect, Sense,
    Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, pos2, vec2,
};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, MapState};

use crate::environment::{Environment, SessionType};
use crate::geometry::{Rect, topmost_at};
use crate::screenshot;
use crate::util;

/// What the picker selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerMode {
    Region,
    Window,
}

impl PickerMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PickerMode::Region => "region",
            PickerMode::Window => "window",
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        match input.trim().to_ascii_lowercase().as_str() {
            "region" => Ok(PickerMode::Region),
            "window" => Ok(PickerMode::Window),
            other => Err(format!("unknown picker mode '{other}' (use region or window)")),
        }
    }
}

/// A top-level X11 window that can be picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowCandidate {
    pub id: u32,
    pub title: String,
    pub rect: Rect,
}

/// Launch the picker overlay helper and wait for the user's selection.
/// Returns `Ok(None)` when the user cancels.
pub fn pick_with_overlay(mode: PickerMode) -> Result<Option<Rect>, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate reelix executable: {e}"))?;
    let output = util::temp_path("picker", "txt");
    let _ = fs::remove_file(&output);
    let result = Command::new(&exe)
        .arg("__picker")
        .arg("--mode")
        .arg(mode.as_str())
        .arg("--output")
        .arg(&output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("cannot launch picker overlay: {e}"))?;
    let text = fs::read_to_string(&output).ok();
    let _ = fs::remove_file(&output);
    match result.status.code() {
        Some(0) => {
            let text =
                text.ok_or_else(|| "picker exited successfully without writing a selection".to_string())?;
            let rect =
                Rect::parse(text.trim()).map_err(|e| format!("picker returned invalid geometry: {e}"))?;
            Ok(Some(rect))
        }
        Some(2) => Ok(None),
        _ => {
            let stderr = String::from_utf8_lossy(&result.stderr);
            let detail = stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(str::trim)
                .unwrap_or("picker overlay failed");
            Err(format!("picker overlay failed: {detail}"))
        }
    }
}

/// Choose an interactive selector for the current session:
/// native overlay on X11, `slurp` for wlroots Wayland regions, or a clear error.
pub fn select(env: &Environment, mode: PickerMode) -> Result<Option<Rect>, String> {
    if env.picker_supported() {
        return pick_with_overlay(mode);
    }
    if env.session.session_type == SessionType::Wayland
        && mode == PickerMode::Region
        && env.helpers.has("slurp")
    {
        return slurp_region(env);
    }
    Err(match env.session.session_type {
        SessionType::Wayland => "interactive selection on Wayland needs slurp (wlroots) — or pass --region X,Y,W,H with explicit coordinates".to_string(),
        _ => "interactive selection needs an X11 display — pass explicit coordinates instead".to_string(),
    })
}

/// Run `slurp` and parse its `x,y wxh` output. An empty/cancelled selection
/// returns `Ok(None)`.
pub fn slurp_region(env: &Environment) -> Result<Option<Rect>, String> {
    let slurp = env
        .helpers
        .path("slurp")
        .ok_or_else(|| "slurp is not installed".to_string())?;
    let output = Command::new(slurp)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run slurp: {e}"))?;
    if !output.status.success() {
        // slurp exits non-zero when the user presses Esc; treat that as cancel.
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(parse_slurp_geometry(text.trim()))
}

/// Parse slurp geometry such as `10,20 640x480`.
pub fn parse_slurp_geometry(text: &str) -> Option<Rect> {
    let mut parts = text.split_whitespace();
    let offset = parts.next()?;
    let size = parts.next()?;
    let (x, y) = offset.split_once(',')?;
    let (w, h) = size.split_once('x')?;
    let x: i32 = x.parse().ok()?;
    let y: i32 = y.parse().ok()?;
    let w: u32 = w.parse().ok()?;
    let h: u32 = h.parse().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some(Rect::new(x, y, w, h))
}

/// Parse `__picker` helper arguments.
pub fn parse_picker_args(args: &[String]) -> Result<(PickerMode, PathBuf), String> {
    let mut mode: Option<PickerMode> = None;
    let mut output: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--mode" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--mode needs a value (region or window)".to_string())?;
                mode = Some(PickerMode::parse(value)?);
            }
            "--output" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--output needs a file path".to_string())?;
                output = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown picker argument '{other}'")),
        }
    }
    let mode = mode.ok_or_else(|| "missing --mode region|window".to_string())?;
    let output = output.ok_or_else(|| "missing --output path".to_string())?;
    Ok((mode, output))
}

/// Entry point for the hidden `__picker` helper. Returns the process exit code
/// (0 = selected and written, 2 = cancelled).
pub fn run_picker_helper(args: &[String]) -> Result<u8, String> {
    let (mode, output_path) = parse_picker_args(args)?;
    let image = screenshot::capture_x11()?;
    let (screen_w, screen_h) = image.dimensions();
    let screen = Rect::new(0, 0, screen_w, screen_h);
    let windows = if mode == PickerMode::Window {
        let list: Vec<WindowCandidate> = list_x11_windows()?
            .into_iter()
            .filter(|w| {
                let clamped = w.rect.clamp_to(&screen);
                clamped.width >= 64 && clamped.height >= 48
            })
            .collect();
        if list.is_empty() {
            return Err("no selectable windows found on this desktop".to_string());
        }
        list
    } else {
        Vec::new()
    };

    let result_slot: Arc<Mutex<Option<Rect>>> = Arc::new(Mutex::new(None));
    let options = eframe::NativeOptions {
        // Fullscreen (rather than just position 0,0) makes the window manager
        // cover panels too, so egui-local pointer coordinates equal screen
        // coordinates and the frozen screenshot aligns 1:1 with the desktop.
        viewport: egui::ViewportBuilder::default()
            .with_title("Reelix Picker")
            .with_decorations(false)
            .with_fullscreen(true)
            .with_inner_size([screen_w as f32, screen_h as f32])
            .with_clamp_size_to_monitor_size(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_app_id("reelix-picker")
            .with_icon(std::sync::Arc::new(crate::icon::app_icon(64))),
        ..Default::default()
    };
    let app_result = Arc::clone(&result_slot);
    let run = eframe::run_native(
        "Reelix Picker",
        options,
        Box::new(move |cc| Ok(Box::new(PickerApp::new(cc, mode, image, windows, app_result)))),
    );
    run.map_err(|e| format!("could not start picker overlay: {e}"))?;

    let selected = *result_slot.lock().unwrap_or_else(|e| e.into_inner());
    match selected {
        Some(rect) => {
            fs::write(&output_path, rect.to_string())
                .map_err(|e| format!("cannot write picker result {}: {e}", output_path.display()))?;
            Ok(0)
        }
        None => Ok(2),
    }
}

/// Enumerate top-level windows in topmost-first order with root coordinates.
pub fn list_x11_windows() -> Result<Vec<WindowCandidate>, String> {
    let (conn, screen_num) =
        x11rb::connect(None).map_err(|e| format!("cannot connect to X11 display: {e}"))?;
    let screen = conn
        .setup()
        .roots
        .get(screen_num)
        .cloned()
        .ok_or_else(|| "X11 screen number is out of range".to_string())?;
    let root = screen.root;
    let atom = |name: &[u8]| -> Result<u32, String> {
        conn.intern_atom(false, name)
            .map_err(|e| format!("intern_atom failed: {e}"))?
            .reply()
            .map(|r| r.atom)
            .map_err(|e| format!("intern_atom reply failed: {e}"))
    };
    let stacking_atom = atom(b"_NET_CLIENT_LIST_STACKING")?;
    let types_atom = atom(b"_NET_WM_WINDOW_TYPE")?;
    let dock_atom = atom(b"_NET_WM_WINDOW_TYPE_DOCK")?;
    let desktop_atom = atom(b"_NET_WM_WINDOW_TYPE_DESKTOP")?;
    let net_wm_name = atom(b"_NET_WM_NAME")?;
    let utf8_atom = atom(b"UTF8_STRING")?;

    let reply = conn
        .get_property(false, root, stacking_atom, AtomEnum::WINDOW, 0, 4096)
        .map_err(|e| format!("cannot read _NET_CLIENT_LIST_STACKING: {e}"))?
        .reply()
        .map_err(|e| format!("cannot read _NET_CLIENT_LIST_STACKING: {e}"))?;
    let mut ids: Vec<u32> = reply.value32().map(|it| it.collect()).unwrap_or_default();
    ids.reverse(); // _NET_CLIENT_LIST_STACKING is bottom-to-top; pick topmost first.

    let mut windows = Vec::new();
    for id in ids {
        let Some(attrs) = conn.get_window_attributes(id).ok().and_then(|c| c.reply().ok()) else {
            continue;
        };
        if attrs.map_state != MapState::VIEWABLE || attrs.override_redirect {
            continue;
        }
        let Some(geom) = conn.get_geometry(id).ok().and_then(|c| c.reply().ok()) else {
            continue;
        };
        if geom.width < 48 || geom.height < 48 {
            continue;
        }
        let Some(trans) = conn
            .translate_coordinates(id, root, 0, 0)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            continue;
        };
        let rect = Rect::new(
            trans.dst_x as i32,
            trans.dst_y as i32,
            geom.width as u32,
            geom.height as u32,
        );
        let screen_rect = Rect::new(
            0,
            0,
            screen.width_in_pixels as u32,
            screen.height_in_pixels as u32,
        );
        let clamped = rect.clamp_to(&screen_rect);
        if clamped.width < 64 || clamped.height < 48 {
            continue;
        }
        if clamped == screen_rect {
            continue; // desktop/root-sized window
        }

        // Skip docks, panels and desktop windows when their type is advertised.
        let mut skip = false;
        if let Some(types_reply) = conn
            .get_property(false, id, types_atom, AtomEnum::ATOM, 0, 32)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            let types: Vec<u32> = types_reply.value32().map(|it| it.collect()).unwrap_or_default();
            if types.iter().any(|t| *t == dock_atom || *t == desktop_atom) {
                skip = true;
            }
        }
        if skip {
            continue;
        }

        let title =
            read_window_title(&conn, id, net_wm_name, utf8_atom).unwrap_or_else(|| "Window".to_string());
        windows.push(WindowCandidate {
            id,
            title,
            rect: clamped,
        });
    }
    Ok(windows)
}

fn read_window_title(
    conn: &x11rb::rust_connection::RustConnection,
    id: u32,
    net_wm_name: u32,
    utf8_atom: u32,
) -> Option<String> {
    if let Ok(reply) = conn
        .get_property(false, id, net_wm_name, utf8_atom, 0, 512)
        .ok()?
        .reply()
        && !reply.value.is_empty()
    {
        let title = String::from_utf8_lossy(&reply.value).trim().to_string();
        if !title.is_empty() {
            return Some(util::truncate_chars(&title, 80));
        }
    }
    if let Ok(reply) = conn
        .get_property(false, id, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 512)
        .ok()?
        .reply()
        && !reply.value.is_empty()
    {
        let title = String::from_utf8_lossy(&reply.value).trim().to_string();
        if !title.is_empty() {
            return Some(util::truncate_chars(&title, 80));
        }
    }
    None
}

/// Convert a drag between two points into a clamped integer screen rectangle.
pub fn drag_rect(start: Pos2, end: Pos2, width: u32, height: u32) -> Rect {
    let clamp_x = |x: f32| x.round().clamp(0.0, width as f32) as i32;
    let clamp_y = |y: f32| y.round().clamp(0.0, height as f32) as i32;
    Rect::from_corners(clamp_x(start.x), clamp_y(start.y), clamp_x(end.x), clamp_y(end.y))
}

/// A drag smaller than this (in pixels) is treated as a click, not a region.
pub const MIN_SELECTION_SIZE: u32 = 8;

struct PickerApp {
    mode: PickerMode,
    width: u32,
    height: u32,
    texture: TextureHandle,
    windows: Vec<WindowCandidate>,
    windows_hit: Vec<Rect>,
    drag_start: Option<Pos2>,
    drag_current: Option<Pos2>,
    hovered_window: Option<usize>,
    result: Arc<Mutex<Option<Rect>>>,
    done: bool,
    focus_requested: bool,
}

impl PickerApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        mode: PickerMode,
        image: image::RgbaImage,
        windows: Vec<WindowCandidate>,
        result: Arc<Mutex<Option<Rect>>>,
    ) -> Self {
        let (width, height) = image.dimensions();
        let color_image =
            ColorImage::from_rgba_unmultiplied([width as usize, height as usize], image.as_raw());
        let texture = cc
            .egui_ctx
            .load_texture("picker-screen", color_image, TextureOptions::LINEAR);
        let windows_hit = windows.iter().map(|w| w.rect).collect();
        Self {
            mode,
            width,
            height,
            texture,
            windows,
            windows_hit,
            drag_start: None,
            drag_current: None,
            hovered_window: None,
            result,
            done: false,
            focus_requested: false,
        }
    }

    fn finish(&mut self, ctx: &egui::Context, rect: Rect) {
        if self.done {
            return;
        }
        self.done = true;
        *self.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(rect);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn cancel(&mut self, ctx: &egui::Context) {
        if self.done {
            return;
        }
        self.done = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn full_rect(&self) -> EguiRect {
        EguiRect::from_min_size(Pos2::ZERO, vec2(self.width as f32, self.height as f32))
    }

    fn uv_for(&self, rect: Rect) -> EguiRect {
        let w = self.width as f32;
        let h = self.height as f32;
        EguiRect::from_min_max(
            pos2(rect.x as f32 / w, rect.y as f32 / h),
            pos2(
                (rect.x + rect.width as i32) as f32 / w,
                (rect.y + rect.height as i32) as f32 / h,
            ),
        )
    }

    fn egui_rect(rect: Rect) -> EguiRect {
        EguiRect::from_min_size(
            pos2(rect.x as f32, rect.y as f32),
            vec2(rect.width as f32, rect.height as f32),
        )
    }
}

fn accent() -> Color32 {
    Color32::from_rgb(255, 107, 87)
}

fn panel_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(12, 15, 22, 242)
}

impl eframe::App for PickerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.focus_requested {
            self.focus_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.cancel(ctx);
            return;
        }
        if self.done {
            return;
        }

        let full = self.full_rect();
        let mode = self.mode;
        ctx.set_cursor_icon(match mode {
            PickerMode::Region => CursorIcon::Crosshair,
            PickerMode::Window => CursorIcon::PointingHand,
        });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let _ = ui.allocate_rect(full, Sense::click_and_drag());
                let painter = ui.painter_at(full);
                let (pointer, down, pressed, released) = ui.input(|i| {
                    (
                        i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()),
                        i.pointer.primary_down(),
                        i.pointer.primary_pressed(),
                        i.pointer.primary_released(),
                    )
                });
                let pointer_clamped = pointer.map(|p| {
                    pos2(
                        p.x.clamp(0.0, self.width as f32),
                        p.y.clamp(0.0, self.height as f32),
                    )
                });

                // Frozen desktop underneath everything (dimmed and re-revealed per mode).
                painter.image(
                    self.texture.id(),
                    full,
                    EguiRect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );

                match mode {
                    PickerMode::Region => {
                        if pressed && let Some(p) = pointer_clamped {
                            self.drag_start = Some(p);
                            self.drag_current = Some(p);
                        }
                        if down
                            && let Some(p) = pointer_clamped
                            && self.drag_start.is_some()
                        {
                            self.drag_current = Some(p);
                        }
                        let active_rect = match (self.drag_start, self.drag_current) {
                            (Some(start), Some(end)) => Some(drag_rect(start, end, self.width, self.height)),
                            _ => None,
                        };
                        if released && let Some(start) = self.drag_start.take() {
                            let end = pointer_clamped.or(self.drag_current);
                            self.drag_current = None;
                            if let Some(end) = end {
                                let rect = drag_rect(start, end, self.width, self.height);
                                if rect.width >= MIN_SELECTION_SIZE && rect.height >= MIN_SELECTION_SIZE {
                                    self.finish(ctx, rect);
                                    return;
                                }
                            }
                        }

                        // Dim everything, then reveal the active selection with the sharp screenshot.
                        painter.rect_filled(full, CornerRadius::ZERO, Color32::from_black_alpha(150));
                        if let Some(rect) = active_rect.filter(|r| !r.is_empty()) {
                            let er = Self::egui_rect(rect);
                            painter.image(self.texture.id(), er, self.uv_for(rect), Color32::WHITE);
                            // Rule-of-thirds guides.
                            let guide = Stroke::new(1.0_f32, Color32::from_white_alpha(55));
                            for i in 1..3 {
                                let x = er.left() + er.width() * i as f32 / 3.0;
                                let y = er.top() + er.height() * i as f32 / 3.0;
                                painter.line_segment([pos2(x, er.top()), pos2(x, er.bottom())], guide);
                                painter.line_segment([pos2(er.left(), y), pos2(er.right(), y)], guide);
                            }
                            painter.rect_stroke(
                                er,
                                CornerRadius::ZERO,
                                Stroke::new(2.0_f32, accent()),
                                StrokeKind::Inside,
                            );
                            for corner in [er.left_top(), er.right_top(), er.left_bottom(), er.right_bottom()]
                            {
                                painter.circle_filled(corner, 5.0, accent());
                                painter.circle_filled(corner, 2.5, Color32::WHITE);
                            }
                            self.draw_size_badge(&painter, full, rect);
                        } else if let Some(p) = pointer_clamped {
                            self.draw_lens(&painter, full, p);
                        }
                        self.draw_instruction(
                            &painter,
                            full,
                            "Drag to select a region",
                            "Release to capture  ·  Esc to cancel",
                        );
                    }
                    PickerMode::Window => {
                        // Hover detection uses topmost-first window rectangles.
                        let hovered = pointer_clamped.and_then(|p| {
                            topmost_at(&self.windows_hit, p.x.round() as i32, p.y.round() as i32)
                        });
                        self.hovered_window = hovered;
                        if pressed
                            && let Some(p) = pointer_clamped
                            && let Some(index) =
                                topmost_at(&self.windows_hit, p.x.round() as i32, p.y.round() as i32)
                            && let Some(window) = self.windows.get(index)
                        {
                            self.finish(ctx, window.rect);
                            return;
                        }

                        painter.rect_filled(full, CornerRadius::ZERO, Color32::from_black_alpha(158));
                        // Faint outlines help users see candidates.
                        for window in &self.windows {
                            let er = Self::egui_rect(window.rect);
                            painter.rect_stroke(
                                er,
                                CornerRadius::ZERO,
                                Stroke::new(1.0_f32, Color32::from_white_alpha(45)),
                                StrokeKind::Inside,
                            );
                        }
                        if let Some(index) = self.hovered_window
                            && let Some(window) = self.windows.get(index)
                        {
                            let er = Self::egui_rect(window.rect);
                            painter.image(self.texture.id(), er, self.uv_for(window.rect), Color32::WHITE);
                            painter.rect_stroke(
                                er,
                                CornerRadius::ZERO,
                                Stroke::new(2.5_f32, accent()),
                                StrokeKind::Inside,
                            );
                            self.draw_window_label(&painter, full, er, window);
                        }
                        self.draw_instruction(
                            &painter,
                            full,
                            "Click a window to capture it",
                            "Hover to preview  ·  Esc to cancel",
                        );
                    }
                }
            });
    }
}

impl PickerApp {
    fn draw_size_badge(&self, painter: &egui::Painter, full: EguiRect, rect: Rect) {
        let text = format!("{} × {}  ·  {},{}", rect.width, rect.height, rect.x, rect.y);
        let galley = painter.layout_no_wrap(text, FontId::proportional(14.0), Color32::WHITE);
        let size = galley.size() + vec2(28.0, 16.0);
        let mut x = Self::egui_rect(rect).left();
        let mut y = Self::egui_rect(rect).bottom() + 12.0;
        if y + size.y > full.bottom() - 8.0 {
            y = (Self::egui_rect(rect).bottom() - size.y - 12.0).max(full.top() + 8.0);
        }
        x = x.clamp(
            full.left() + 8.0,
            (full.right() - size.x - 8.0).max(full.left() + 8.0),
        );
        let badge = EguiRect::from_min_size(pos2(x, y), size);
        painter.rect_filled(
            badge.translate(vec2(0.0, 3.0)),
            CornerRadius::same(8),
            Color32::from_black_alpha(90),
        );
        painter.rect_filled(badge, CornerRadius::same(8), panel_bg());
        painter.rect_stroke(
            badge,
            CornerRadius::same(8),
            Stroke::new(1.0_f32, accent()),
            StrokeKind::Inside,
        );
        painter.galley(badge.min + vec2(14.0, 8.0), galley, Color32::WHITE);
    }

    fn draw_instruction(&self, painter: &egui::Painter, full: EguiRect, title: &str, hint: &str) {
        let title_galley =
            painter.layout_no_wrap(title.to_string(), FontId::proportional(16.0), Color32::WHITE);
        let hint_galley = painter.layout_no_wrap(
            hint.to_string(),
            FontId::proportional(12.5),
            Color32::from_gray(170),
        );
        let gap = 18.0;
        let width = 20.0 + title_galley.size().x + gap + hint_galley.size().x + 22.0;
        let height = 46.0;
        let rect = EguiRect::from_min_size(
            pos2(full.center().x - width / 2.0, full.top() + 24.0),
            vec2(width, height),
        );
        painter.rect_filled(
            rect.translate(vec2(0.0, 5.0)),
            CornerRadius::same(14),
            Color32::from_black_alpha(100),
        );
        painter.rect_filled(rect, CornerRadius::same(14), panel_bg());
        painter.rect_stroke(
            rect,
            CornerRadius::same(14),
            Stroke::new(1.0_f32, Color32::from_white_alpha(30)),
            StrokeKind::Inside,
        );
        painter.circle_filled(pos2(rect.left() + 20.0, rect.center().y), 5.0, accent());
        let tx = rect.left() + 34.0;
        let ty = rect.center().y;
        painter.galley(
            pos2(tx, ty - title_galley.size().y / 2.0),
            title_galley.clone(),
            Color32::WHITE,
        );
        let hint_x = tx + title_galley.size().x + gap;
        painter.galley(
            pos2(hint_x, ty - hint_galley.size().y / 2.0),
            hint_galley,
            Color32::from_gray(170),
        );
    }

    fn draw_window_label(
        &self,
        painter: &egui::Painter,
        full: EguiRect,
        er: EguiRect,
        window: &WindowCandidate,
    ) {
        let text = format!(
            "{}  ·  {} × {}",
            window.title, window.rect.width, window.rect.height
        );
        let galley = painter.layout_no_wrap(text, FontId::proportional(14.0), Color32::WHITE);
        let size = galley.size() + vec2(28.0, 16.0);
        let size_x = size.x.min(full.width() - 16.0);
        let mut x = er.left();
        let mut y = er.top() - size.y - 10.0;
        if y < full.top() + 8.0 {
            y = (er.top() + 10.0).min(full.bottom() - size.y - 8.0);
        }
        x = x.clamp(
            full.left() + 8.0,
            (full.right() - size_x - 8.0).max(full.left() + 8.0),
        );
        let label = EguiRect::from_min_size(pos2(x, y), vec2(size_x, size.y));
        painter.rect_filled(label, CornerRadius::same(8), panel_bg());
        painter.rect_stroke(
            label,
            CornerRadius::same(8),
            Stroke::new(1.0_f32, accent()),
            StrokeKind::Inside,
        );
        painter.galley(label.min + vec2(14.0, 8.0), galley, Color32::WHITE);
    }

    fn draw_lens(&self, painter: &egui::Painter, full: EguiRect, pointer: Pos2) {
        let lens_size = 150.0;
        let half_source = 36.0;
        let w = self.width as f32;
        let h = self.height as f32;
        // Keep the lens away from the cursor and inside the screen.
        let mut lens_center = pointer + vec2(112.0, 112.0);
        if lens_center.x + lens_size / 2.0 > full.right() - 12.0 {
            lens_center.x = pointer.x - 112.0;
        }
        if lens_center.y + lens_size / 2.0 > full.bottom() - 12.0 {
            lens_center.y = pointer.y - 112.0;
        }
        lens_center.x = lens_center
            .x
            .clamp(lens_size / 2.0 + 12.0, w - lens_size / 2.0 - 12.0);
        lens_center.y = lens_center
            .y
            .clamp(lens_size / 2.0 + 12.0, h - lens_size / 2.0 - 12.0);
        let lens = EguiRect::from_center_size(lens_center, Vec2::splat(lens_size));
        let cx = pointer.x.clamp(half_source, (w - half_source).max(half_source));
        let cy = pointer.y.clamp(half_source, (h - half_source).max(half_source));
        let uv = EguiRect::from_min_max(
            pos2((cx - half_source) / w, (cy - half_source) / h),
            pos2((cx + half_source) / w, (cy + half_source) / h),
        );
        painter.rect_filled(lens.expand(4.0), CornerRadius::same(14), panel_bg());
        painter.image(self.texture.id(), lens, uv, Color32::WHITE);
        painter.rect_stroke(
            lens.expand(4.0),
            CornerRadius::same(14),
            Stroke::new(1.5_f32, accent()),
            StrokeKind::Inside,
        );
        let cross = Stroke::new(1.0_f32, Color32::from_white_alpha(210));
        painter.line_segment(
            [
                pos2(lens.center().x - 10.0, lens.center().y),
                pos2(lens.center().x + 10.0, lens.center().y),
            ],
            cross,
        );
        painter.line_segment(
            [
                pos2(lens.center().x, lens.center().y - 10.0),
                pos2(lens.center().x, lens.center().y + 10.0),
            ],
            cross,
        );
        painter.text(
            pos2(lens.center().x, lens.bottom() + 16.0),
            Align2::CENTER_CENTER,
            format!("{},{}", pointer.x.round() as i32, pointer.y.round() as i32),
            FontId::monospace(12.0),
            Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(x: f32, y: f32) -> Pos2 {
        pos2(x, y)
    }

    #[test]
    fn drag_rect_normalizes_all_directions_and_clamps() {
        assert_eq!(
            drag_rect(pos(10.4, 20.6), pos(110.0, 80.0), 1600, 900),
            Rect::new(10, 21, 100, 59)
        );
        assert_eq!(
            drag_rect(pos(110.0, 80.0), pos(10.0, 20.0), 1600, 900),
            Rect::new(10, 20, 100, 60)
        );
        assert_eq!(
            drag_rect(pos(-50.0, -20.0), pos(2000.0, 1200.0), 1600, 900),
            Rect::new(0, 0, 1600, 900)
        );
        assert!(drag_rect(pos(5.0, 5.0), pos(5.0, 5.0), 1600, 900).is_empty());
    }

    #[test]
    fn picker_mode_and_args_parse() {
        assert_eq!(PickerMode::parse("Region").unwrap(), PickerMode::Region);
        assert_eq!(PickerMode::parse("window").unwrap(), PickerMode::Window);
        assert!(PickerMode::parse("monitor").is_err());
        let args = [
            "--mode".to_string(),
            "window".to_string(),
            "--output".to_string(),
            "/tmp/out.txt".to_string(),
        ];
        let (mode, path) = parse_picker_args(&args).unwrap();
        assert_eq!(mode, PickerMode::Window);
        assert_eq!(path, PathBuf::from("/tmp/out.txt"));
        assert!(parse_picker_args(&["--mode".to_string()]).is_err());
        assert!(parse_picker_args(&["--output".to_string(), "/tmp/x".to_string()]).is_err());
        assert!(parse_picker_args(&["--weird".to_string()]).is_err());
    }

    #[test]
    fn slug_geometry_from_slurp_is_parsed() {
        assert_eq!(
            parse_slurp_geometry("10,20 640x480"),
            Some(Rect::new(10, 20, 640, 480))
        );
        assert_eq!(
            parse_slurp_geometry("  -5,0 100x50 "),
            Some(Rect::new(-5, 0, 100, 50))
        );
        assert_eq!(parse_slurp_geometry("10,20 0x480"), None);
        assert_eq!(parse_slurp_geometry("junk"), None);
        assert_eq!(parse_slurp_geometry(""), None);
    }

    #[test]
    fn window_hit_testing_uses_topmost_first_rects() {
        let windows = [
            WindowCandidate {
                id: 1,
                title: "Top".into(),
                rect: Rect::new(100, 100, 300, 200),
            },
            WindowCandidate {
                id: 2,
                title: "Under".into(),
                rect: Rect::new(50, 50, 500, 400),
            },
        ];
        let rects: Vec<Rect> = windows.iter().map(|w| w.rect).collect();
        assert_eq!(topmost_at(&rects, 150, 150), Some(0));
        assert_eq!(topmost_at(&rects, 60, 60), Some(1));
        assert_eq!(topmost_at(&rects, 1000, 800), None);
    }

    #[test]
    fn real_window_enumeration_returns_only_valid_rects() {
        let env = Environment::detect();
        if env.session.session_type != SessionType::X11 || env.session.display.is_none() {
            return;
        }
        let Ok(windows) = list_x11_windows() else {
            return;
        };
        let (sw, sh) = screenshot::x11_screen_size().unwrap_or((0, 0));
        let screen = Rect::new(0, 0, sw, sh);
        for window in &windows {
            assert!(window.rect.width >= 64 && window.rect.height >= 48, "{window:?}");
            assert_eq!(
                window.rect,
                window.rect.clamp_to(&screen),
                "{window:?} outside screen"
            );
            assert!(!window.title.is_empty());
        }
    }

    #[test]
    fn picker_helper_rejects_bad_arguments() {
        let err = run_picker_helper(&[]).unwrap_err();
        assert!(err.contains("--mode") || err.contains("missing"));
        let err = run_picker_helper(&["--mode".into(), "nope".into(), "--output".into(), "/tmp/x".into()])
            .unwrap_err();
        assert!(err.contains("unknown picker mode"));
    }
}
