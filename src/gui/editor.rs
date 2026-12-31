//! Screenshot editor page: interactive canvas wired to the pure-Rust editor core.

use std::path::PathBuf;

use eframe::egui::{
    self, Align, Align2, Color32, Context, CornerRadius, CursorIcon, FontId, Id, Key, Layout, Modal,
    PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
    pos2, vec2,
};

use crate::config::{Config, ScreenshotFormat};
use crate::editor::{
    Annotation, COLOR_CORAL, COLOR_CYAN, COLOR_GREEN, COLOR_HIGHLIGHT, COLOR_WHITE, COLOR_YELLOW,
    DEFAULT_TEXT_SIZE, EditorDocument, FRect, HIGHLIGHT_WIDTH_FACTOR, TEXT_PILL_COLOR, TEXT_PILL_PAD_X,
    TEXT_PILL_PAD_Y, TEXT_PILL_RADIUS, Tool,
};
use crate::geometry::Rect as ScreenRect;
use crate::util;

use super::theme::*;
use super::widgets::{self, ButtonKind, Icon};

const PINK: [u8; 4] = [255, 107, 200, 255];

pub enum EditorEvent {
    Notice(ToastKind, String),
    Saved(PathBuf),
    CaptureScreenshot,
    OpenLibrary,
}

struct SaveDialog {
    path: String,
    format: ScreenshotFormat,
    error: Option<String>,
    focus: bool,
    save_as: bool,
}

pub struct EditorState {
    doc: Option<EditorDocument>,
    texture: Option<TextureHandle>,
    rendered_revision: Option<u64>,
    tool: Tool,
    color: [u8; 4],
    width: f32,
    text_size: f32,
    zoom: f32,
    fit_mode: bool,
    pan: Vec2,
    defaults_loaded: bool,
    drag_start: Option<(f32, f32)>,
    drag_current: Option<(f32, f32)>,
    live_points: Vec<(f32, f32)>,
    panning: bool,
    text_anchor: Option<(f32, f32)>,
    text_buffer: String,
    text_focus_requested: bool,
    crop_draft: Option<ScreenRect>,
    save_dialog: Option<SaveDialog>,
    cursor_full: Option<(f32, f32)>,
}

impl Default for EditorState {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            doc: None,
            texture: None,
            rendered_revision: None,
            tool: Tool::Rect,
            color: COLOR_CORAL,
            width: 4.0,
            text_size: DEFAULT_TEXT_SIZE,
            zoom: 1.0,
            fit_mode: true,
            pan: Vec2::ZERO,
            defaults_loaded: false,
            drag_start: None,
            drag_current: None,
            live_points: Vec::new(),
            panning: false,
            text_anchor: None,
            text_buffer: String::new(),
            text_focus_requested: false,
            crop_draft: None,
            save_dialog: None,
            cursor_full: None,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.is_dirty())
    }

    /// Load an image into the editor and reset transient interaction state.
    pub fn open_path(
        &mut self,
        ctx: &Context,
        path: &std::path::Path,
        config: &Config,
    ) -> Result<(), String> {
        let doc = EditorDocument::from_path(path)?;
        self.doc = Some(doc);
        self.texture = None;
        self.rendered_revision = None;
        self.zoom = 1.0;
        self.fit_mode = true;
        self.pan = Vec2::ZERO;
        self.reset_transient();
        self.crop_draft = None;
        self.save_dialog = None;
        if !self.defaults_loaded {
            if let Some(rgb) = util::parse_hex_rgb(&config.annotation_color) {
                self.color = [rgb[0], rgb[1], rgb[2], 255];
            }
            self.width = config.annotation_width;
            self.defaults_loaded = true;
        }
        self.ensure_texture(ctx);
        Ok(())
    }

    fn reset_transient(&mut self) {
        self.drag_start = None;
        self.drag_current = None;
        self.live_points.clear();
        self.panning = false;
        self.text_anchor = None;
        self.text_buffer.clear();
        self.text_focus_requested = false;
    }

    fn ensure_texture(&mut self, ctx: &Context) {
        let Some(doc) = &self.doc else { return };
        if self.rendered_revision == Some(doc.revision()) && self.texture.is_some() {
            return;
        }
        let image = doc.render();
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        );
        if let Some(texture) = &mut self.texture {
            texture.set(color, TextureOptions::LINEAR);
        } else {
            self.texture = Some(ctx.load_texture("reelix-editor-preview", color, TextureOptions::LINEAR));
        }
        self.rendered_revision = Some(doc.revision());
    }

    fn set_tool(&mut self, tool: Tool) {
        if self.tool == tool {
            return;
        }
        if self.tool == Tool::Text {
            self.text_anchor = None;
            self.text_buffer.clear();
        }
        if self.tool == Tool::Crop && tool != Tool::Crop {
            self.crop_draft = None;
        }
        self.reset_transient();
        self.tool = tool;
    }

    fn undo(&mut self, ctx: &Context) -> bool {
        let changed = self.doc.as_mut().is_some_and(|d| d.undo());
        if changed {
            self.after_history(ctx);
        }
        changed
    }

    fn redo(&mut self, ctx: &Context) -> bool {
        let changed = self.doc.as_mut().is_some_and(|d| d.redo());
        if changed {
            self.after_history(ctx);
        }
        changed
    }

    fn after_history(&mut self, ctx: &Context) {
        self.crop_draft = None;
        self.reset_transient();
        self.ensure_texture(ctx);
    }

    fn apply_crop(&mut self, ctx: &Context) -> Result<(), String> {
        let Some(draft) = self.crop_draft else {
            return Ok(());
        };
        let Some(doc) = &mut self.doc else { return Ok(()) };
        doc.set_crop(Some(draft))?;
        self.crop_draft = None;
        self.fit_mode = true;
        self.pan = Vec2::ZERO;
        self.reset_transient();
        self.ensure_texture(ctx);
        Ok(())
    }

    fn reset_crop(&mut self, ctx: &Context) -> Result<(), String> {
        if let Some(doc) = &mut self.doc {
            doc.set_crop(None)?;
        }
        self.crop_draft = None;
        self.fit_mode = true;
        self.pan = Vec2::ZERO;
        self.ensure_texture(ctx);
        Ok(())
    }

    fn commit_drag(&mut self, ctx: &Context) {
        let (Some(start), Some(end)) = (self.drag_start.take(), self.drag_current.take()) else {
            self.live_points.clear();
            return;
        };
        let is_crop = self.tool == Tool::Crop;
        let annotation = match self.tool {
            Tool::Rect => Some(Annotation::rect(
                FRect::from_corners(start.0, start.1, end.0, end.1),
                self.color,
                self.width,
            )),
            Tool::Ellipse => Some(Annotation::ellipse(
                FRect::from_corners(start.0, start.1, end.0, end.1),
                self.color,
                self.width,
            )),
            Tool::Arrow => Some(Annotation::arrow(start, end, self.color, self.width)),
            Tool::Pen => {
                let mut points = std::mem::take(&mut self.live_points);
                if points.is_empty() {
                    points.push(start);
                }
                points.push(end);
                Some(Annotation::pen(points, self.color, self.width))
            }
            Tool::Highlight => {
                let mut points = std::mem::take(&mut self.live_points);
                if points.is_empty() {
                    points.push(start);
                }
                points.push(end);
                Some(Annotation::highlight(points, self.width))
            }
            Tool::Pixelate => Some(Annotation::pixelate(FRect::from_corners(
                start.0, start.1, end.0, end.1,
            ))),
            Tool::Crop | Tool::Text => None,
        };
        self.live_points.clear();
        if is_crop {
            let rect = ScreenRect::from_corners(
                start.0.round() as i32,
                start.1.round() as i32,
                end.0.round() as i32,
                end.1.round() as i32,
            );
            if rect.width >= 8 && rect.height >= 8 {
                self.crop_draft = Some(rect);
            }
            return;
        }
        if let Some(annotation) = annotation
            && let Some(doc) = &mut self.doc
            && doc.add_annotation(annotation)
        {
            self.ensure_texture(ctx);
        }
    }

    fn commit_text(&mut self, ctx: &Context) {
        let Some(anchor) = self.text_anchor.take() else {
            return;
        };
        let text = self.text_buffer.trim().to_string();
        self.text_buffer.clear();
        self.text_focus_requested = false;
        if text.is_empty() {
            return;
        }
        if let Some(doc) = &mut self.doc {
            let annotation = Annotation::text(anchor, text, self.color, self.text_size);
            if doc.add_annotation(annotation) {
                self.ensure_texture(ctx);
            }
        }
    }

    fn cancel_text(&mut self) {
        self.text_anchor = None;
        self.text_buffer.clear();
        self.text_focus_requested = false;
    }

    fn save_current(&mut self, ctx: &Context, config: &Config) -> Result<PathBuf, String> {
        let Some(doc) = &mut self.doc else {
            return Err("Nothing to save — open a screenshot first".to_string());
        };
        let Some(path) = doc.saved_path().map(|p| p.to_path_buf()) else {
            return Err("This screenshot has no saved path yet".to_string());
        };
        let format = crate::screenshot::format_from_path(&path);
        doc.save_to(&path, format, config.jpeg_quality)?;
        self.ensure_texture(ctx);
        Ok(path)
    }

    fn open_save_dialog(&mut self, save_as: bool, config: &Config) {
        let Some(doc) = &self.doc else { return };
        let (path, format) = match (save_as, doc.saved_path()) {
            (false, Some(saved)) => (saved.to_path_buf(), crate::screenshot::format_from_path(saved)),
            (true, Some(saved)) => {
                let dir = saved
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| Config::resolved_dir(&config.screenshot_dir));
                let stem = saved
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "reelix".to_string());
                let ext = saved.extension().and_then(|e| e.to_str()).unwrap_or("png");
                (
                    util::unique_path(&dir, &format!("{stem}-edited"), ext),
                    crate::screenshot::format_from_path(saved),
                )
            }
            (_, None) => {
                let dir = Config::resolved_dir(&config.screenshot_dir);
                let _ = std::fs::create_dir_all(&dir);
                let ext = config.screenshot_format.extension();
                (
                    util::unique_path(&dir, &format!("reelix-{}", util::file_stamp()), ext),
                    config.screenshot_format,
                )
            }
        };
        self.save_dialog = Some(SaveDialog {
            path: path.to_string_lossy().into_owned(),
            format,
            error: None,
            focus: true,
            save_as,
        });
    }

    /// Render the editor page.
    pub fn show(&mut self, ui: &mut Ui, ctx: &Context, config: &Config) -> Vec<EditorEvent> {
        let mut events = Vec::new();
        if self.doc.is_none() {
            return self.show_empty(ui, ctx, events);
        }
        self.ensure_texture(ctx);

        // Keyboard shortcuts (suppressed while typing or while a modal is open).
        let modal_open = self.save_dialog.is_some();
        if !modal_open && !ctx.wants_keyboard_input() {
            let (tool_keys, undo, redo, save, save_as, copy, fit, hundred) = ctx.input(|i| {
                let cmd = i.modifiers.command;
                let shift = i.modifiers.shift;
                (
                    [
                        (Key::R, Tool::Rect),
                        (Key::E, Tool::Ellipse),
                        (Key::A, Tool::Arrow),
                        (Key::P, Tool::Pen),
                        (Key::H, Tool::Highlight),
                        (Key::T, Tool::Text),
                        (Key::X, Tool::Pixelate),
                        (Key::C, Tool::Crop),
                    ],
                    cmd && !shift && i.key_pressed(Key::Z),
                    cmd && ((shift && i.key_pressed(Key::Z)) || (!shift && i.key_pressed(Key::Y))),
                    cmd && !shift && i.key_pressed(Key::S),
                    cmd && shift && i.key_pressed(Key::S),
                    cmd && !shift && i.key_pressed(Key::C),
                    i.key_pressed(Key::F),
                    i.key_pressed(Key::Num1),
                )
            });
            for (key, tool) in tool_keys {
                if ctx.input(|i| i.key_pressed(key)) {
                    self.set_tool(tool);
                }
            }
            if undo {
                self.undo(ctx);
            }
            if redo {
                self.redo(ctx);
            }
            if save {
                self.handle_save_button(ctx, config, &mut events);
            }
            if save_as {
                self.open_save_dialog(true, config);
            }
            if copy {
                self.handle_copy(ctx, &mut events);
            }
            if fit {
                self.fit_mode = true;
                self.pan = Vec2::ZERO;
            }
            if hundred {
                self.fit_mode = false;
                self.zoom = 1.0;
                self.pan = Vec2::ZERO;
            }
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                if self.drag_start.take().is_some() {
                    self.drag_current = None;
                    self.live_points.clear();
                } else if self.text_anchor.is_some() {
                    self.cancel_text();
                } else if self.crop_draft.is_some() {
                    self.crop_draft = None;
                }
            }
        }
        if modal_open {
            // Escape closes the save dialog.
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.save_dialog = None;
            }
        }

        // Toolbar actions collected while drawing.
        #[derive(Default)]
        struct ToolbarActions {
            undo: bool,
            redo: bool,
            zoom_in: bool,
            zoom_out: bool,
            fit: bool,
            hundred: bool,
            copy: bool,
            save: bool,
            save_as: bool,
        }
        let mut actions = ToolbarActions::default();

        // --- Top toolbar -------------------------------------------------
        ui.horizontal(|ui| {
            let (name, meta, dirty) = {
                let doc = self.doc.as_ref().unwrap();
                let name = doc
                    .saved_path()
                    .or_else(|| doc.source_path())
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Untitled screenshot".to_string());
                let (w, h) = doc.output_size();
                let (bw, bh) = (doc.base().width(), doc.base().height());
                let meta = if (w, h) == (bw, bh) {
                    format!("{w}×{h}")
                } else {
                    format!("{w}×{h} · cropped from {bw}×{bh}")
                };
                (name, meta, doc.is_dirty())
            };
            ui.label(
                egui::RichText::new(util::truncate_chars(&name, 34))
                    .size(14.0)
                    .color(TEXT),
            );
            if dirty {
                let (rect, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 3.0, WARNING);
            }
            widgets::pill(ui, &meta, MUTED, PANEL_ALT);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if widgets::button_small(ui, "Save as", ButtonKind::Secondary, Some(Icon::Save), true)
                    .clicked()
                {
                    actions.save_as = true;
                }
                if widgets::button_small(ui, "Save", ButtonKind::Primary, Some(Icon::Save), true).clicked() {
                    actions.save = true;
                }
                if widgets::button_small(ui, "Copy", ButtonKind::Secondary, Some(Icon::Copy), true).clicked()
                {
                    actions.copy = true;
                }
                ui.add_space(3.0);
                ui.label(egui::RichText::new("|").size(14.0).color(BORDER));
                ui.add_space(3.0);
                if widgets::button_small(
                    ui,
                    "Fit",
                    if self.fit_mode {
                        ButtonKind::Secondary
                    } else {
                        ButtonKind::Ghost
                    },
                    Some(Icon::Fit),
                    true,
                )
                .clicked()
                {
                    actions.fit = true;
                }
                if widgets::button_small(ui, "100%", ButtonKind::Ghost, None, true).clicked() {
                    actions.hundred = true;
                }
                if widgets::icon_button(ui, Icon::ZoomIn, "Zoom in", false, true).clicked() {
                    actions.zoom_in = true;
                }
                ui.label(
                    egui::RichText::new(format!("{:.0}%", self.zoom * 100.0))
                        .size(12.0)
                        .color(MUTED),
                );
                if widgets::icon_button(ui, Icon::ZoomOut, "Zoom out", false, true).clicked() {
                    actions.zoom_out = true;
                }
                ui.add_space(3.0);
                ui.label(egui::RichText::new("|").size(14.0).color(BORDER));
                ui.add_space(3.0);
                let (can_undo, can_redo) = self
                    .doc
                    .as_ref()
                    .map(|d| (d.can_undo(), d.can_redo()))
                    .unwrap_or((false, false));
                if widgets::icon_button(ui, Icon::Redo, "Redo (Ctrl+Shift+Z)", false, can_redo).clicked() {
                    actions.redo = true;
                }
                if widgets::icon_button(ui, Icon::Undo, "Undo (Ctrl+Z)", false, can_undo).clicked() {
                    actions.undo = true;
                }
            });
        });

        // Apply toolbar/hotkey actions.
        if actions.undo || actions.redo {
            if actions.undo {
                self.undo(ctx);
            }
            if actions.redo {
                self.redo(ctx);
            }
        }
        if actions.zoom_in || actions.zoom_out {
            let factor = if actions.zoom_in { 1.25 } else { 0.8 };
            self.fit_mode = false;
            self.zoom = (self.zoom * factor).clamp(0.05, 8.0);
        }
        if actions.fit {
            self.fit_mode = true;
            self.pan = Vec2::ZERO;
        }
        if actions.hundred {
            self.fit_mode = false;
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }
        if actions.copy {
            self.handle_copy(ctx, &mut events);
        }
        if actions.save {
            self.handle_save_button(ctx, config, &mut events);
        }
        if actions.save_as {
            self.open_save_dialog(true, config);
        }

        ui.add_space(4.0);

        // --- Tool row ----------------------------------------------------
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            for tool in Tool::ALL {
                if tool_button(ui, tool, self.tool == tool).clicked() {
                    self.set_tool(tool);
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let color_enabled = self.tool.uses_color();
            for swatch in [
                COLOR_CORAL,
                COLOR_WHITE,
                COLOR_YELLOW,
                COLOR_CYAN,
                COLOR_GREEN,
                PINK,
            ] {
                if color_dot(ui, swatch, self.color == swatch, color_enabled).clicked() {
                    self.color = swatch;
                }
            }
            ui.add_space(2.0);
            if color_enabled {
                let rgb = &self.color[..3];
                let (rect, _) = ui.allocate_exact_size(vec2(12.0, 16.0), Sense::hover());
                ui.painter()
                    .circle_filled(rect.center(), 5.0, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                ui.label(egui::RichText::new("Color").size(11.5).color(FAINT));
            } else {
                ui.label(
                    egui::RichText::new(match self.tool {
                        Tool::Highlight => "Marker uses translucent yellow",
                        Tool::Pixelate => "Mosaic blocks hide sensitive text",
                        Tool::Crop => "Crop changes the output image",
                        _ => "",
                    })
                    .size(11.5)
                    .color(FAINT),
                );
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new("|").size(14.0).color(BORDER));
            ui.add_space(2.0);
            if self.tool == Tool::Text {
                ui.label(egui::RichText::new("Text size").size(11.5).color(MUTED));
                ui.spacing_mut().slider_width = 110.0;
                ui.add(egui::Slider::new(&mut self.text_size, 14.0..=72.0).show_value(false));
                ui.label(
                    egui::RichText::new(format!("{:.0} px", self.text_size))
                        .size(11.5)
                        .color(TEXT),
                );
            } else {
                let width_enabled = self.tool.uses_color() || self.tool == Tool::Highlight;
                ui.add_enabled_ui(width_enabled, |ui| {
                    ui.label(egui::RichText::new("Width").size(11.5).color(MUTED));
                    ui.spacing_mut().slider_width = 110.0;
                    ui.add(egui::Slider::new(&mut self.width, 1.0..=24.0).show_value(false));
                    ui.label(
                        egui::RichText::new(format!("{:.0} px", self.width))
                            .size(11.5)
                            .color(TEXT),
                    );
                });
            }
        });

        // Crop action bar.
        if self.tool == Tool::Crop {
            ui.add_space(4.0);
            let (cw, ch) = self.doc.as_ref().unwrap().output_size();
            let draft = self.crop_draft;
            let has_crop = self.doc.as_ref().is_some_and(|d| d.crop().is_some());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                match draft {
                    Some(rect) => {
                        ui.label(
                            egui::RichText::new(format!(
                                "New crop: {}×{} at {},{}",
                                rect.width, rect.height, rect.x, rect.y
                            ))
                            .size(12.0)
                            .color(TEAL),
                        );
                        if widgets::button_small(
                            ui,
                            "Apply crop",
                            ButtonKind::Primary,
                            Some(Icon::Crop),
                            true,
                        )
                        .clicked()
                        {
                            match self.apply_crop(ctx) {
                                Ok(()) => events.push(EditorEvent::Notice(
                                    ToastKind::Info,
                                    "Crop applied — original pixels are preserved".to_string(),
                                )),
                                Err(err) => events.push(EditorEvent::Notice(ToastKind::Error, err)),
                            }
                        }
                        if widgets::button_small(ui, "Cancel", ButtonKind::Secondary, Some(Icon::Close), true)
                            .clicked()
                        {
                            self.crop_draft = None;
                        }
                    }
                    None => {
                        ui.label(
                            egui::RichText::new("Drag on the image to mark a crop area.")
                                .size(12.0)
                                .color(MUTED),
                        );
                        if has_crop {
                            ui.label(
                                egui::RichText::new(format!("Current output: {cw}×{ch}"))
                                    .size(12.0)
                                    .color(TEAL),
                            );
                            if widgets::button_small(
                                ui,
                                "Reset crop",
                                ButtonKind::Secondary,
                                Some(Icon::Refresh),
                                true,
                            )
                            .clicked()
                            {
                                match self.reset_crop(ctx) {
                                    Ok(()) => events.push(EditorEvent::Notice(
                                        ToastKind::Info,
                                        "Crop reset to the full screenshot".to_string(),
                                    )),
                                    Err(err) => events.push(EditorEvent::Notice(ToastKind::Error, err)),
                                }
                            }
                        }
                    }
                }
            });
        }

        ui.add_space(6.0);
        self.show_canvas(ui, ctx, &mut events);
        self.show_text_entry(ctx, &mut events);
        self.show_save_dialog(ctx, config, &mut events);
        events
    }

    fn handle_save_button(&mut self, ctx: &Context, config: &Config, events: &mut Vec<EditorEvent>) {
        let saved = self
            .doc
            .as_ref()
            .and_then(|d| d.saved_path())
            .map(|p| p.to_path_buf());
        if saved.is_some() {
            match self.save_current(ctx, config) {
                Ok(path) => {
                    events.push(EditorEvent::Saved(path.clone()));
                    events.push(EditorEvent::Notice(
                        ToastKind::Success,
                        format!("Saved {}", path.display()),
                    ));
                }
                Err(err) => events.push(EditorEvent::Notice(ToastKind::Error, err)),
            }
        } else {
            self.open_save_dialog(false, config);
        }
    }

    fn handle_copy(&mut self, ctx: &Context, events: &mut Vec<EditorEvent>) {
        let _ = ctx;
        let Some(doc) = &self.doc else { return };
        match doc.copy_to_clipboard() {
            Ok(()) => events.push(EditorEvent::Notice(
                ToastKind::Success,
                "Screenshot copied to clipboard".to_string(),
            )),
            Err(err) => events.push(EditorEvent::Notice(ToastKind::Error, err)),
        }
    }

    fn show_empty(&mut self, ui: &mut Ui, ctx: &Context, mut events: Vec<EditorEvent>) -> Vec<EditorEvent> {
        let _ = ctx;
        egui::Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
            .corner_radius(CornerRadius::same(20))
            .inner_margin(egui::Margin::same(30))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(34.0);
                    let (rect, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
                    ui.painter().rect_filled(rect, CornerRadius::same(26), ACCENT_SOFT);
                    widgets::draw_icon(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(38.0)), Icon::Editor, ACCENT);
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("A blank canvas, for now").size(24.0).color(TEXT));
                    ui.label(
                        egui::RichText::new("Take a screenshot or open one from your Library, then annotate it with boxes, arrows, text and privacy pixelation.")
                            .size(13.5)
                            .color(MUTED),
                    );
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        let total = 330.0;
                        ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
                        if widgets::button_icon(ui, "Capture screenshot", ButtonKind::Teal, Icon::Camera).clicked() {
                            events.push(EditorEvent::CaptureScreenshot);
                        }
                        if widgets::button_icon(ui, "Open Library", ButtonKind::Secondary, Icon::Library).clicked() {
                            events.push(EditorEvent::OpenLibrary);
                        }
                    });
                    ui.add_space(22.0);
                    ui.horizontal(|ui| {
                        ui.add_space(((ui.available_width() - 520.0) / 2.0).max(0.0));
                        for (icon, label) in [
                            (Icon::Rect, "Boxes & ellipses"),
                            (Icon::Arrow, "Arrows & pen"),
                            (Icon::Text, "Text labels"),
                            (Icon::Pixelate, "Pixelate secrets"),
                            (Icon::Crop, "Crop & export"),
                        ] {
                            widgets::draw_icon(
                                ui.painter(),
                                Rect::from_center_size(ui.cursor().min + vec2(7.0, 9.0), Vec2::splat(14.0)),
                                icon,
                                MUTED,
                            );
                            ui.add_space(17.0);
                            ui.label(egui::RichText::new(label).size(11.5).color(FAINT));
                            ui.add_space(4.0);
                        }
                    });
                    ui.add_space(34.0);
                });
            });
        events
    }

    fn show_canvas(&mut self, ui: &mut Ui, ctx: &Context, events: &mut Vec<EditorEvent>) {
        let _ = events;
        self.ensure_texture(ctx);
        let Some(doc) = &self.doc else { return };
        let (out_w, out_h) = doc.output_size();
        let out_rect = doc.output_rect();
        let texture = self.texture.clone();
        let base_size = (doc.base().width(), doc.base().height());

        let avail = ui.available_size();
        let status_h = 28.0;
        let total_h = avail.y.max(300.0);
        let (full_area, _) = ui.allocate_exact_size(vec2(avail.x, total_h), Sense::hover());
        let canvas_rect =
            Rect::from_min_max(full_area.min, pos2(full_area.max.x, full_area.max.y - status_h));
        let status_rect = Rect::from_min_max(pos2(full_area.min.x, canvas_rect.max.y), full_area.max);
        let response = ui.interact(
            canvas_rect,
            ui.id().with("reelix-editor-canvas"),
            Sense::click_and_drag(),
        );

        // Fit zoom automatically when requested.
        let fit_zoom = ((canvas_rect.width() - 56.0) / out_w.max(1) as f32)
            .min((canvas_rect.height() - 56.0) / out_h.max(1) as f32)
            .clamp(0.03, 8.0);
        if self.fit_mode {
            self.zoom = fit_zoom;
            self.pan = Vec2::ZERO;
        }
        self.zoom = self.zoom.clamp(0.03, 8.0);
        let zoom = self.zoom;

        // Clamp pan so the image cannot be lost off-screen.
        let disp = vec2(out_w as f32 * zoom, out_h as f32 * zoom);
        let max_pan_x = (disp.x * 0.5 + canvas_rect.width() * 0.5 - 70.0).max(24.0);
        let max_pan_y = (disp.y * 0.5 + canvas_rect.height() * 0.5 - 70.0).max(24.0);
        self.pan.x = self.pan.x.clamp(-max_pan_x, max_pan_x);
        self.pan.y = self.pan.y.clamp(-max_pan_y, max_pan_y);
        let img_center = canvas_rect.center() + self.pan;
        let img_rect = Rect::from_center_size(img_center, disp);

        // Background.
        let bg_painter = ui.painter_at(canvas_rect);
        bg_painter.rect_filled(canvas_rect, CornerRadius::same(14), CANVAS_BG);
        bg_painter.rect_stroke(
            canvas_rect,
            CornerRadius::same(14),
            Stroke::new(1.0_f32, BORDER_SOFT),
            StrokeKind::Inside,
        );
        // Subtle dot grid.
        let step = 26.0;
        let mut gy = canvas_rect.top() + 13.0;
        while gy < canvas_rect.bottom() - 6.0 {
            let mut gx = canvas_rect.left() + 13.0;
            while gx < canvas_rect.right() - 6.0 {
                bg_painter.circle_filled(
                    pos2(gx, gy),
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 12),
                );
                gx += step;
            }
            gy += step;
        }

        let painter = ui.painter_at(canvas_rect);
        // Soft drop shadow and screenshot.
        painter.rect_filled(
            img_rect.translate(vec2(0.0, 8.0)).expand(2.0),
            CornerRadius::same(6),
            Color32::from_black_alpha(90),
        );
        if let Some(tex) = &texture {
            painter.image(
                tex.id(),
                img_rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        painter.rect_stroke(
            img_rect.expand(1.0),
            CornerRadius::same(2),
            Stroke::new(1.0_f32, Color32::from_white_alpha(28)),
            StrokeKind::Outside,
        );

        // --- Input ---------------------------------------------------------
        let modal_open = self.save_dialog.is_some();
        let (
            pointer,
            primary_pressed,
            primary_down,
            primary_released,
            middle_down,
            scroll_y,
            space_down,
            pointer_delta,
        ) = ui.input(|i| {
            (
                i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.pointer.button_down(PointerButton::Middle),
                i.smooth_scroll_delta.y,
                i.key_down(Key::Space),
                i.pointer.delta(),
            )
        });
        let pointer_over_canvas = pointer.is_some_and(|p| canvas_rect.contains(p));

        // Wheel zoom around the cursor.
        if !modal_open
            && pointer_over_canvas
            && scroll_y.abs() > 0.01
            && let Some(mouse) = pointer
        {
            let old_zoom = self.zoom;
            let new_zoom = (old_zoom * (scroll_y * 0.0018).exp()).clamp(0.04, 8.0);
            if (new_zoom - old_zoom).abs() > 1e-4 {
                let out_pt = (mouse - img_rect.min) / old_zoom;
                let new_disp = vec2(out_w as f32 * new_zoom, out_h as f32 * new_zoom);
                let new_min = mouse - out_pt * new_zoom;
                let new_center = new_min + new_disp * 0.5;
                self.pan = new_center - canvas_rect.center();
                self.zoom = new_zoom;
                self.fit_mode = false;
            }
        }

        // Pan with the middle mouse button or Space + drag.
        let pan_start = !modal_open
            && !self.panning
            && pointer_over_canvas
            && ((middle_down && response.hovered()) || (space_down && primary_pressed));
        if pan_start {
            self.panning = true;
            self.fit_mode = false;
            self.drag_start = None;
            self.drag_current = None;
            self.live_points.clear();
        }
        if self.panning {
            if middle_down || (space_down && primary_down) {
                self.pan += pointer_delta;
            } else {
                self.panning = false;
            }
        }

        if pointer_over_canvas {
            if self.panning {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            } else if space_down {
                ctx.set_cursor_icon(CursorIcon::Grab);
            } else {
                ctx.set_cursor_icon(CursorIcon::Crosshair);
            }
        }

        let screen_to_full = |pos: Pos2| -> (f32, f32) {
            let u = ((pos.x - img_rect.min.x) / zoom).clamp(0.0, out_w as f32);
            let v = ((pos.y - img_rect.min.y) / zoom).clamp(0.0, out_h as f32);
            (u + out_rect.x as f32, v + out_rect.y as f32)
        };
        let full_to_screen = |full: (f32, f32)| -> Pos2 {
            pos2(
                img_rect.min.x + (full.0 - out_rect.x as f32) * zoom,
                img_rect.min.y + (full.1 - out_rect.y as f32) * zoom,
            )
        };
        let pointer_in_image = pointer.is_some_and(|p| img_rect.contains(p) && canvas_rect.contains(p));
        self.cursor_full = if !modal_open && pointer_over_canvas {
            pointer.map(screen_to_full)
        } else {
            None
        };

        // Tool interaction.
        if !modal_open && !self.panning {
            if self.tool == Tool::Text {
                if primary_pressed
                    && pointer_in_image
                    && let Some(p) = pointer
                    && self.text_anchor.is_none()
                {
                    self.text_anchor = Some(screen_to_full(p));
                    self.text_buffer.clear();
                    self.text_focus_requested = true;
                }
            } else if primary_pressed
                && pointer_in_image
                && let Some(p) = pointer
            {
                let full = screen_to_full(p);
                self.drag_start = Some(full);
                self.drag_current = Some(full);
                self.live_points.clear();
                if matches!(self.tool, Tool::Pen | Tool::Highlight) {
                    self.live_points.push(full);
                }
            } else if primary_down
                && self.drag_start.is_some()
                && let Some(p) = pointer
            {
                let full = screen_to_full(p);
                self.drag_current = Some(full);
                if matches!(self.tool, Tool::Pen | Tool::Highlight) {
                    let should_push = self.live_points.last().is_none_or(|(lx, ly)| {
                        let dx = full.0 - lx;
                        let dy = full.1 - ly;
                        dx * dx + dy * dy >= 1.0
                    });
                    if should_push {
                        self.live_points.push(full);
                    }
                }
            }
            if primary_released && self.drag_start.is_some() {
                if let Some(p) = pointer {
                    self.drag_current = Some(screen_to_full(p));
                }
            }
        }
        // Store drag rect before commit so we can draw the preview this frame.
        let drag_rect = match (self.drag_start, self.drag_current) {
            (Some(a), Some(b)) => Some(ScreenRect::from_corners(
                a.0.round() as i32,
                a.1.round() as i32,
                b.0.round() as i32,
                b.1.round() as i32,
            )),
            _ => None,
        };
        if primary_released && self.drag_start.is_some() && !self.panning {
            // The crop draft is set inside commit_drag, so keep the visual rect for this frame.
            let active_crop = if self.tool == Tool::Crop { drag_rect } else { None };
            self.commit_drag(ctx);
            if self.tool == Tool::Crop && self.crop_draft.is_none() {
                self.crop_draft = active_crop.filter(|r| r.width >= 8 && r.height >= 8);
            }
        }

        // --- Live overlays -------------------------------------------------
        let live_color = to_egui_color(self.color);
        let stroke_w = (self.width * zoom).max(1.2);
        if self.tool != Tool::Crop
            && let (Some(start), Some(end)) = (self.drag_start, self.drag_current)
        {
            let a = full_to_screen(start);
            let b = full_to_screen(end);
            match self.tool {
                Tool::Rect => {
                    let r = Rect::from_two_pos(a, b);
                    painter.rect_stroke(
                        r,
                        CornerRadius::same(2),
                        Stroke::new(stroke_w, live_color),
                        StrokeKind::Middle,
                    );
                }
                Tool::Ellipse => {
                    let r = Rect::from_two_pos(a, b);
                    let pts = ellipse_points(r.center(), r.width() * 0.5, r.height() * 0.5, 56);
                    painter.add(Shape::line(pts, Stroke::new(stroke_w, live_color)));
                }
                Tool::Arrow => {
                    let (shaft, wing) = arrow_preview(start, end, self.width);
                    let shaft_pts: Vec<Pos2> = shaft.iter().map(|p| full_to_screen(*p)).collect();
                    painter.add(Shape::line(shaft_pts, Stroke::new(stroke_w, live_color)));
                    let wing_pts: Vec<Pos2> = wing.iter().map(|p| full_to_screen(*p)).collect();
                    painter.add(Shape::line(wing_pts, Stroke::new(stroke_w, live_color)));
                }
                Tool::Pen => {
                    let mut pts: Vec<Pos2> = self.live_points.iter().map(|p| full_to_screen(*p)).collect();
                    if pts.is_empty() {
                        pts.push(a);
                    }
                    pts.push(b);
                    painter.add(Shape::line(pts, Stroke::new(stroke_w, live_color)));
                }
                Tool::Highlight => {
                    let mut pts: Vec<Pos2> = self.live_points.iter().map(|p| full_to_screen(*p)).collect();
                    if pts.is_empty() {
                        pts.push(a);
                    }
                    pts.push(b);
                    let color = translucent(COLOR_HIGHLIGHT);
                    painter.add(Shape::line(
                        pts,
                        Stroke::new((self.width * HIGHLIGHT_WIDTH_FACTOR).max(14.0) * zoom, color),
                    ));
                }
                Tool::Pixelate => {
                    let r = Rect::from_two_pos(a, b);
                    painter.rect_stroke(
                        r,
                        CornerRadius::ZERO,
                        Stroke::new(1.6_f32, ACCENT),
                        StrokeKind::Inside,
                    );
                    let label_pos = pos2(r.left(), (r.top() - 8.0).max(img_rect.top() + 4.0));
                    draw_canvas_badge(
                        &painter,
                        label_pos,
                        Align2::LEFT_BOTTOM,
                        &format!(
                            "Pixelate {}×{}",
                            drag_rect.map(|d| d.width).unwrap_or(0),
                            drag_rect.map(|d| d.height).unwrap_or(0)
                        ),
                    );
                }
                Tool::Text | Tool::Crop => {}
            }
        }

        // Sleeping / draft crop preview.
        if self.tool == Tool::Crop {
            let preview = if self.drag_start.is_some() {
                drag_rect
            } else {
                self.crop_draft
            };
            if let Some(rect) = preview.filter(|r| r.width > 0 && r.height > 0) {
                let r = Rect::from_two_pos(
                    full_to_screen((rect.x as f32, rect.y as f32)),
                    full_to_screen((rect.right() as f32, rect.bottom() as f32)),
                );
                paint_crop_mask(&painter, img_rect, r, zoom);
                draw_canvas_badge(
                    &painter,
                    pos2(r.center().x, r.top() - 8.0),
                    Align2::CENTER_BOTTOM,
                    &format!("{}×{}", rect.width, rect.height),
                );
            }
        }

        // Live text preview on the canvas.
        if self.tool == Tool::Text
            && let Some(anchor) = self.text_anchor
            && !self.text_buffer.trim().is_empty()
        {
            let pos = full_to_screen(anchor);
            let font_px = (self.text_size * zoom).max(7.0);
            let galley = painter.layout_no_wrap(
                self.text_buffer.clone(),
                FontId::proportional(font_px),
                live_color,
            );
            let pad_x = TEXT_PILL_PAD_X * zoom;
            let pad_y = TEXT_PILL_PAD_Y * zoom;
            let pill = Rect::from_min_size(
                pos - vec2(pad_x, pad_y),
                galley.size() + vec2(pad_x * 2.0, pad_y * 2.0),
            );
            let pill_color = translucent(TEXT_PILL_COLOR);
            painter.rect_filled(
                pill,
                CornerRadius::same((TEXT_PILL_RADIUS * zoom).clamp(2.0, 16.0) as u8),
                pill_color,
            );
            painter.galley(pos, galley, live_color);
        }

        // Status bar.
        let status_painter = ui.painter_at(status_rect);
        let hint = self.tool.hint();
        status_painter.text(
            pos2(status_rect.left() + 4.0, status_rect.center().y),
            Align2::LEFT_CENTER,
            hint,
            FontId::proportional(11.5),
            MUTED,
        );
        let cursor_text = self
            .cursor_full
            .map(|(x, y)| {
                format!(
                    "x {}  y {}",
                    (x - out_rect.x as f32).round() as i32,
                    (y - out_rect.y as f32).round() as i32
                )
            })
            .unwrap_or_else(|| "x —  y —".to_string());
        let right_text = format!(
            "{cursor_text}   ·   {:.0}%   ·   output {}×{}   ·   source {}×{}   ·   Ctrl+S saves",
            zoom * 100.0,
            out_w,
            out_h,
            base_size.0,
            base_size.1
        );
        status_painter.text(
            pos2(status_rect.right() - 4.0, status_rect.center().y),
            Align2::RIGHT_CENTER,
            right_text,
            FontId::proportional(11.0),
            FAINT,
        );
    }

    fn show_text_entry(&mut self, ctx: &Context, events: &mut Vec<EditorEvent>) {
        if self.save_dialog.is_some() {
            return;
        }
        let Some(anchor) = self.text_anchor else { return };
        let mut commit = false;
        let mut cancel = false;
        let area = egui::Area::new(Id::new("reelix-editor-text-entry"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -46.0));
        area.show(ctx, |ui| {
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Label").size(12.0).color(MUTED));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.text_buffer)
                                .hint_text("Type text and press Enter")
                                .desired_width(260.0)
                                .font(FontId::proportional(13.5)),
                        );
                        if self.text_focus_requested {
                            self.text_focus_requested = false;
                            resp.request_focus();
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            commit = true;
                        }
                        if widgets::button_small(
                            ui,
                            "Add text",
                            ButtonKind::Primary,
                            Some(Icon::Plus),
                            !self.text_buffer.trim().is_empty(),
                        )
                        .clicked()
                        {
                            commit = true;
                        }
                        if widgets::button_small(ui, "Cancel", ButtonKind::Ghost, None, true).clicked() {
                            cancel = true;
                        }
                    });
                });
        });
        if commit {
            self.commit_text(ctx);
            let _ = anchor;
            let _ = events;
        } else if cancel {
            self.cancel_text();
        }
    }

    fn show_save_dialog(&mut self, ctx: &Context, config: &Config, events: &mut Vec<EditorEvent>) {
        let Some(dialog) = self.save_dialog.as_mut() else {
            return;
        };
        let mut close = false;
        let mut confirm = false;
        let mut set_format: Option<ScreenshotFormat> = None;
        let title = if dialog.save_as {
            "Save screenshot as"
        } else {
            "Save screenshot"
        };
        let modal = Modal::new(Id::new("reelix-editor-save-dialog")).frame(
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(CornerRadius::same(18))
                .inner_margin(egui::Margin::same(22)),
        );
        modal.show(ctx, |ui| {
            ui.set_width(480.0);
            ui.label(egui::RichText::new(title).size(19.0).color(TEXT));
            ui.label(
                egui::RichText::new("Choose where the rendered screenshot is written.")
                    .size(12.5)
                    .color(MUTED),
            );
            ui.add_space(10.0);
            ui.label(egui::RichText::new("FILE PATH").size(10.5).color(FAINT));
            let resp = ui.add(
                egui::TextEdit::singleline(&mut dialog.path)
                    .desired_width(f32::INFINITY)
                    .font(FontId::proportional(13.0))
                    .margin(egui::Margin::symmetric(10, 8)),
            );
            if dialog.focus {
                dialog.focus = false;
                resp.request_focus();
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                confirm = true;
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("FORMAT").size(10.5).color(FAINT));
                ui.add_space(8.0);
                for fmt in ScreenshotFormat::ALL {
                    if widgets::chip(ui, fmt.label(), dialog.format == fmt, true) {
                        set_format = Some(fmt);
                    }
                }
                if dialog.format == ScreenshotFormat::Jpeg {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Quality").size(11.5).color(MUTED));
                    let mut quality = config.jpeg_quality;
                    ui.spacing_mut().slider_width = 90.0;
                    ui.add(egui::Slider::new(&mut quality, 40..=100).show_value(false));
                    ui.label(egui::RichText::new(format!("{quality}")).size(11.5).color(TEXT));
                }
            });
            if let Some(err) = &dialog.error {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(err).size(12.0).color(DANGER));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if widgets::button(ui, "Cancel", ButtonKind::Secondary).clicked() {
                    close = true;
                }
                if widgets::button_icon(ui, "Save screenshot", ButtonKind::Primary, Icon::Save).clicked() {
                    confirm = true;
                }
            });
        });
        if let Some(format) = set_format {
            if let Some(dialog) = self.save_dialog.as_mut() {
                dialog.format = format;
                let mut path = util::expand_tilde(dialog.path.trim());
                path.set_extension(format.extension());
                dialog.path = path.to_string_lossy().into_owned();
                dialog.error = None;
            }
        }
        if close {
            self.save_dialog = None;
            return;
        }
        if confirm {
            let Some(dialog) = self.save_dialog.as_mut() else {
                return;
            };
            let raw = dialog.path.trim().to_string();
            if raw.is_empty() {
                dialog.error = Some("Enter a file path".to_string());
                return;
            }
            let mut path = util::expand_tilde(&raw);
            let format = match path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .as_deref()
            {
                Some("png") => ScreenshotFormat::Png,
                Some("jpg") | Some("jpeg") => ScreenshotFormat::Jpeg,
                Some(other) => {
                    dialog.error = Some(format!(
                        "Unsupported extension .{other} — use .png, .jpg or .jpeg"
                    ));
                    return;
                }
                None => {
                    path.set_extension(dialog.format.extension());
                    dialog.format
                }
            };
            let result = match self.doc.as_mut() {
                Some(doc) => doc.save_to(&path, format, config.jpeg_quality),
                None => Err("Nothing to save".to_string()),
            };
            match result {
                Ok(()) => {
                    self.save_dialog = None;
                    self.ensure_texture(ctx);
                    events.push(EditorEvent::Saved(path.clone()));
                    events.push(EditorEvent::Notice(
                        ToastKind::Success,
                        format!("Saved {}", path.display()),
                    ));
                }
                Err(err) => {
                    if let Some(dialog) = self.save_dialog.as_mut() {
                        dialog.error = Some(err);
                    }
                }
            }
        }
    }
}

/// Premultiplied sRGB color for translucent canvas previews (matches the core
/// rasterizer's straight-alpha blending more closely than linear premultiplication).
fn translucent(rgba: [u8; 4]) -> Color32 {
    if rgba[3] == 255 {
        return Color32::from_rgb(rgba[0], rgba[1], rgba[2]);
    }
    let a = rgba[3] as u16;
    Color32::from_rgba_premultiplied(
        (rgba[0] as u16 * a / 255) as u8,
        (rgba[1] as u16 * a / 255) as u8,
        (rgba[2] as u16 * a / 255) as u8,
        rgba[3],
    )
}

fn tool_button(ui: &mut Ui, tool: Tool, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(60.0, 50.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter();
    let fill = if selected {
        ACCENT_SOFT
    } else if hovered {
        PANEL_HOVER
    } else {
        PANEL_ALT
    };
    painter.rect_filled(rect, CornerRadius::same(10), fill);
    let border = if selected {
        rgb(124, 58, 48)
    } else if hovered {
        rgb(58, 70, 94)
    } else {
        BORDER
    };
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    let fg = if selected {
        ACCENT
    } else if hovered {
        TEXT
    } else {
        MUTED
    };
    let icon = match tool {
        Tool::Rect => Icon::Rect,
        Tool::Ellipse => Icon::Ellipse,
        Tool::Arrow => Icon::Arrow,
        Tool::Pen => Icon::Pen,
        Tool::Highlight => Icon::Highlight,
        Tool::Text => Icon::Text,
        Tool::Pixelate => Icon::Pixelate,
        Tool::Crop => Icon::Crop,
    };
    widgets::draw_icon(
        painter,
        Rect::from_center_size(pos2(rect.center().x, rect.top() + 17.0), Vec2::splat(18.0)),
        icon,
        fg,
    );
    painter.text(
        pos2(rect.center().x, rect.bottom() - 11.0),
        Align2::CENTER_CENTER,
        tool.label(),
        FontId::proportional(10.5),
        fg,
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!(
            "{} ({}) — {}",
            tool.label(),
            tool.shortcut(),
            tool.hint()
        ))
}

fn color_dot(ui: &mut Ui, rgba: [u8; 4], selected: bool, enabled: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(24.0, 26.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let painter = ui.painter();
    let color = Color32::from_rgb(rgba[0], rgba[1], rgba[2]).gamma_multiply(if enabled { 1.0 } else { 0.35 });
    painter.circle_filled(rect.center(), 9.0, color);
    painter.circle_stroke(
        rect.center(),
        9.0,
        Stroke::new(1.0_f32, Color32::from_white_alpha(if enabled { 40 } else { 18 })),
    );
    if selected && enabled {
        painter.circle_stroke(
            rect.center(),
            11.5,
            Stroke::new(1.8_f32, Color32::from_white_alpha(220)),
        );
    } else if enabled && response.hovered() {
        painter.circle_stroke(
            rect.center(),
            11.5,
            Stroke::new(1.0_f32, Color32::from_white_alpha(90)),
        );
    }
    response.on_hover_cursor(if enabled {
        CursorIcon::PointingHand
    } else {
        CursorIcon::Default
    })
}

fn ellipse_points(center: Pos2, rx: f32, ry: f32, segments: usize) -> Vec<Pos2> {
    (0..=segments)
        .map(|i| {
            let t = i as f32 / segments as f32 * std::f32::consts::TAU;
            pos2(center.x + rx * t.cos(), center.y + ry * t.sin())
        })
        .collect()
}

type ArrowPreview = (Vec<(f32, f32)>, Vec<(f32, f32)>);

fn arrow_preview(from: (f32, f32), to: (f32, f32), width: f32) -> ArrowPreview {
    let vx = to.0 - from.0;
    let vy = to.1 - from.1;
    let len = (vx * vx + vy * vy).sqrt();
    if len < 0.5 {
        return (vec![from, to], vec![]);
    }
    let (ux, uy) = (vx / len, vy / len);
    let head_len = (width * 4.8).clamp(16.0, 56.0).min(len * 0.65);
    let base_angle = (-uy).atan2(-ux);
    let angle = 0.52f32;
    let wing1 = (
        to.0 + head_len * (base_angle + angle).cos(),
        to.1 + head_len * (base_angle + angle).sin(),
    );
    let wing2 = (
        to.0 + head_len * (base_angle - angle).cos(),
        to.1 + head_len * (base_angle - angle).sin(),
    );
    let shaft_end = (to.0 - ux * head_len * 0.35, to.1 - uy * head_len * 0.35);
    (vec![from, shaft_end], vec![wing1, to, wing2])
}

fn paint_crop_mask(painter: &egui::Painter, img: Rect, crop: Rect, _zoom: f32) {
    let crop = crop.intersect(img);
    if crop.width() <= 0.0 || crop.height() <= 0.0 {
        return;
    }
    let dim = Color32::from_black_alpha(150);
    // Top, bottom, left, right bands inside the image.
    painter.rect_filled(
        Rect::from_min_max(img.min, pos2(img.right(), crop.top())),
        CornerRadius::ZERO,
        dim,
    );
    painter.rect_filled(
        Rect::from_min_max(pos2(img.left(), crop.bottom()), img.max),
        CornerRadius::ZERO,
        dim,
    );
    painter.rect_filled(
        Rect::from_min_max(pos2(img.left(), crop.top()), pos2(crop.left(), crop.bottom())),
        CornerRadius::ZERO,
        dim,
    );
    painter.rect_filled(
        Rect::from_min_max(pos2(crop.right(), crop.top()), pos2(img.right(), crop.bottom())),
        CornerRadius::ZERO,
        dim,
    );
    // Rule-of-thirds guides.
    let guide = Stroke::new(1.0_f32, Color32::from_white_alpha(70));
    for i in 1..3 {
        let x = crop.left() + crop.width() * i as f32 / 3.0;
        let y = crop.top() + crop.height() * i as f32 / 3.0;
        painter.line_segment([pos2(x, crop.top()), pos2(x, crop.bottom())], guide);
        painter.line_segment([pos2(crop.left(), y), pos2(crop.right(), y)], guide);
    }
    painter.rect_stroke(
        crop,
        CornerRadius::ZERO,
        Stroke::new(2.0_f32, ACCENT),
        StrokeKind::Inside,
    );
    for corner in [
        crop.left_top(),
        crop.right_top(),
        crop.left_bottom(),
        crop.right_bottom(),
    ] {
        painter.rect_filled(
            Rect::from_center_size(corner, vec2(9.0, 9.0)),
            CornerRadius::same(2),
            ACCENT,
        );
    }
}

fn draw_canvas_badge(painter: &egui::Painter, pos: Pos2, align: Align2, text: &str) {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::proportional(12.0), TEXT);
    let size = galley.size() + vec2(18.0, 10.0);
    let rect = align.anchor_size(pos, size);
    painter.rect_filled(
        rect,
        CornerRadius::same(7),
        Color32::from_rgba_unmultiplied(10, 13, 20, 235),
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(7),
        Stroke::new(1.0_f32, ACCENT),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + vec2(9.0, 5.0), galley, TEXT);
}
