//! Capture library: scans output folders, renders thumbnails and provides the
//! Library page plus shared card helpers for Studio's recent captures.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::{
    self, Align, Align2, Color32, Context, CornerRadius, FontId, Id, Layout, Modal, Rect, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};
use image::imageops::FilterType;

use crate::config::Config;
use crate::screenshot;
use crate::util;

use super::theme::*;
use super::widgets::{self, ButtonKind, Icon};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureKind {
    Screenshot,
    Video,
}

impl CaptureKind {
    pub fn label(self) -> &'static str {
        match self {
            CaptureKind::Screenshot => "Screenshot",
            CaptureKind::Video => "Recording",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            CaptureKind::Screenshot => "SHOT",
            CaptureKind::Video => "VIDEO",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            CaptureKind::Screenshot => Icon::Image,
            CaptureKind::Video => Icon::Film,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CaptureItem {
    pub path: PathBuf,
    pub kind: CaptureKind,
    pub size: u64,
    pub modified: SystemTime,
    pub dimensions: Option<(u32, u32)>,
}

impl CaptureItem {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "capture".to_string())
    }

    pub fn extension_label(&self) -> String {
        self.path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_uppercase())
            .unwrap_or_else(|| self.kind.label().to_uppercase())
    }

    pub fn date_label(&self) -> String {
        let secs = self
            .modified
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let t = util::LocalTime::from_unix(secs);
        format!("{} {}", t.date(), &t.clock()[..5])
    }

    pub fn meta_line(&self) -> String {
        let mut parts = vec![self.extension_label()];
        if let Some((w, h)) = self.dimensions {
            parts.push(format!("{w}×{h}"));
        }
        parts.push(util::human_bytes(self.size));
        parts.push(self.date_label());
        parts.join(" · ")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryFilter {
    All,
    Screenshots,
    Recordings,
}

/// Scan the configured recording and screenshot folders, newest first.
pub fn scan_captures(config: &Config) -> Vec<CaptureItem> {
    let mut dirs = vec![
        Config::resolved_dir(&config.output_dir),
        Config::resolved_dir(&config.screenshot_dir),
    ];
    dirs.dedup();
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for dir in dirs {
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let Some(ext) = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
            else {
                continue;
            };
            let kind = match ext.as_str() {
                "png" | "jpg" | "jpeg" => CaptureKind::Screenshot,
                "mp4" | "mkv" | "webm" => CaptureKind::Video,
                _ => continue,
            };
            if !seen.insert(path.clone()) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let dimensions = if kind == CaptureKind::Screenshot {
                image::image_dimensions(&path).ok()
            } else {
                None
            };
            items.push(CaptureItem {
                path,
                kind,
                size: meta.len(),
                modified: meta.modified().unwrap_or(UNIX_EPOCH),
                dimensions,
            });
        }
    }
    items.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.path.cmp(&b.path)));
    items
}

pub enum LibraryEvent {
    OpenScreenshot(PathBuf),
    OpenVideo(PathBuf),
    OpenStudio,
    Notice(ToastKind, String),
}

pub struct LibraryState {
    pub items: Vec<CaptureItem>,
    pub filter: LibraryFilter,
    thumbnails: HashMap<PathBuf, TextureHandle>,
    failed: HashSet<PathBuf>,
    pending_delete: Option<PathBuf>,
    loaded: bool,
}

impl Default for LibraryState {
    fn default() -> Self {
        Self::new()
    }
}

impl LibraryState {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            filter: LibraryFilter::All,
            thumbnails: HashMap::new(),
            failed: HashSet::new(),
            pending_delete: None,
            loaded: false,
        }
    }

    /// Rescan both capture folders. Thumbnails for removed files are dropped.
    pub fn refresh(&mut self, config: &Config) {
        self.items = scan_captures(config);
        self.loaded = true;
        let present: HashSet<PathBuf> = self.items.iter().map(|i| i.path.clone()).collect();
        self.thumbnails.retain(|path, _| present.contains(path));
        self.failed.retain(|path| present.contains(path));
        if let Some(path) = &self.pending_delete
            && !present.contains(path)
        {
            self.pending_delete = None;
        }
    }

    /// Drop cached thumbnails for a modified/new file and rescan the folders.
    pub fn invalidate(&mut self, path: &Path, config: &Config) {
        self.thumbnails.remove(path);
        self.failed.remove(path);
        self.refresh(config);
    }

    pub fn mark_stale(&mut self) {
        self.loaded = false;
    }

    pub fn screenshots_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.kind == CaptureKind::Screenshot)
            .count()
    }

    pub fn videos_count(&self) -> usize {
        self.items.iter().filter(|i| i.kind == CaptureKind::Video).count()
    }

    pub fn recent(&self, n: usize) -> &[CaptureItem] {
        &self.items[..self.items.len().min(n)]
    }

    /// Lazily build and cache a thumbnail texture. Returns `None` if the file
    /// cannot be decoded or no video frame could be extracted.
    pub fn thumbnail_for(&mut self, ctx: &Context, item: &CaptureItem) -> Option<TextureHandle> {
        if let Some(handle) = self.thumbnails.get(&item.path) {
            return Some(handle.clone());
        }
        if self.failed.contains(&item.path) {
            return None;
        }
        match build_thumbnail(&item.path, item.kind) {
            Some(image) => {
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [image.width() as usize, image.height() as usize],
                    image.as_raw(),
                );
                let handle = ctx.load_texture(
                    format!("thumb-{}", item.path.to_string_lossy()),
                    color,
                    TextureOptions::LINEAR,
                );
                self.thumbnails.insert(item.path.clone(), handle.clone());
                Some(handle)
            }
            None => {
                self.failed.insert(item.path.clone());
                None
            }
        }
    }
}

const THUMB_W: u32 = 480;
const THUMB_H: u32 = 270;

fn build_thumbnail(path: &Path, kind: CaptureKind) -> Option<image::RgbaImage> {
    let source = match kind {
        CaptureKind::Screenshot => image::open(path).ok()?.to_rgba8(),
        CaptureKind::Video => extract_video_frame(path)?,
    };
    let (w, h) = source.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let scale = (THUMB_W as f32 / w as f32).min(THUMB_H as f32 / h as f32);
    let tw = ((w as f32 * scale).round() as u32).clamp(1, THUMB_W);
    let th = ((h as f32 * scale).round() as u32).clamp(1, THUMB_H);
    Some(image::imageops::resize(&source, tw, th, FilterType::Triangle))
}

fn extract_video_frame(path: &Path) -> Option<image::RgbaImage> {
    let ffmpeg = util::find_in_path("ffmpeg")?;
    let tmp = util::temp_path("vthumb", "png");
    let status = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-ss", "0", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &format!("scale={THUMB_W}:{THUMB_H}:force_original_aspect_ratio=decrease"),
            "-y",
        ])
        .arg(&tmp)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    let image = if status.success() {
        screenshot::load_image(&tmp).ok()
    } else {
        None
    };
    let _ = fs::remove_file(&tmp);
    image
}

/// Render the Library page.
pub fn show_library(
    ui: &mut Ui,
    ctx: &Context,
    state: &mut LibraryState,
    config: &Config,
) -> Vec<LibraryEvent> {
    let mut events = Vec::new();
    if !state.loaded {
        state.refresh(config);
    }

    // Header controls: filter chips + folder shortcuts.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let filters = [
            (
                LibraryFilter::All,
                format!("All captures · {}", state.items.len()),
            ),
            (
                LibraryFilter::Screenshots,
                format!("Screenshots · {}", state.screenshots_count()),
            ),
            (
                LibraryFilter::Recordings,
                format!("Recordings · {}", state.videos_count()),
            ),
        ];
        for (filter, label) in filters {
            if widgets::chip(ui, &label, state.filter == filter, true) {
                state.filter = filter;
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::button_small(ui, "Videos folder", ButtonKind::Ghost, Some(Icon::Folder), true)
                .clicked()
            {
                let dir = Config::resolved_dir(&config.output_dir);
                if let Err(err) = util::ensure_writable_dir(&dir).and_then(|_| util::open_with_desktop(&dir))
                {
                    events.push(LibraryEvent::Notice(ToastKind::Error, err));
                }
            }
            if widgets::button_small(
                ui,
                "Screenshots folder",
                ButtonKind::Ghost,
                Some(Icon::Folder),
                true,
            )
            .clicked()
            {
                let dir = Config::resolved_dir(&config.screenshot_dir);
                if let Err(err) = util::ensure_writable_dir(&dir).and_then(|_| util::open_with_desktop(&dir))
                {
                    events.push(LibraryEvent::Notice(ToastKind::Error, err));
                }
            }
            ui.add_space(2.0);
            if widgets::button_small(ui, "Refresh", ButtonKind::Secondary, Some(Icon::Refresh), true)
                .clicked()
            {
                state.refresh(config);
            }
        });
    });
    ui.add_space(12.0);

    let filtered: Vec<CaptureItem> = state
        .items
        .iter()
        .filter(|item| match state.filter {
            LibraryFilter::All => true,
            LibraryFilter::Screenshots => item.kind == CaptureKind::Screenshot,
            LibraryFilter::Recordings => item.kind == CaptureKind::Video,
        })
        .cloned()
        .collect();

    if filtered.is_empty() {
        let (title, subtitle, icon) = if state.items.is_empty() {
            (
                "No captures yet",
                "Recordings land in your Videos/Reelix folder and screenshots in Pictures/Reelix. Head to Studio to make your first capture.",
                Icon::Sparkle,
            )
        } else {
            (
                "Nothing in this filter",
                match state.filter {
                    LibraryFilter::Screenshots => "You have not taken any screenshots yet.",
                    LibraryFilter::Recordings => "You have not recorded any videos yet.",
                    LibraryFilter::All => "No captures found.",
                },
                Icon::Library,
            )
        };
        egui::Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
            .corner_radius(CornerRadius::same(18))
            .inner_margin(egui::Margin::same(28))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(18.0);
                    let (rect, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(20), ACCENT_SOFT);
                    widgets::draw_icon(
                        ui.painter(),
                        Rect::from_center_size(rect.center(), Vec2::splat(30.0)),
                        icon,
                        ACCENT,
                    );
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(title).size(20.0).color(TEXT));
                    ui.label(egui::RichText::new(subtitle).size(13.5).color(MUTED));
                    ui.add_space(12.0);
                    if widgets::button_icon(ui, "Open Studio", ButtonKind::Primary, Icon::Studio).clicked() {
                        events.push(LibraryEvent::OpenStudio);
                    }
                    ui.add_space(18.0);
                });
            });
        return events;
    }

    let gap = 14.0;
    let avail = ui.available_width();
    let columns = if avail > 980.0 { 3 } else { 2 };
    let card_w = ((avail - gap * (columns as f32 - 1.0)) / columns as f32).floor();
    let card_h = (card_w * 0.48).round() + 118.0;

    egui::ScrollArea::vertical()
        .id_salt("reelix-library-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for row in filtered.chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for item in row {
                        ui.allocate_ui_with_layout(
                            vec2(card_w, card_h),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(card_w);
                                draw_capture_card(ui, ctx, state, item, card_w, &mut events);
                            },
                        );
                    }
                });
                ui.add_space(gap);
            }
            ui.add_space(8.0);
        });

    // Delete confirmation modal.
    if let Some(path) = state.pending_delete.clone() {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut close = false;
        let mut confirm = false;
        let modal = Modal::new(Id::new("reelix-library-delete")).frame(
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(egui::Margin::same(22)),
        );
        modal.show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(egui::RichText::new("Delete this capture?").size(18.0).color(TEXT));
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!(
                    "{name} will be removed from disk. This cannot be undone."
                ))
                .size(13.0)
                .color(MUTED),
            );
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if widgets::button(ui, "Cancel", ButtonKind::Secondary).clicked() {
                    close = true;
                }
                if widgets::button_icon(ui, "Delete", ButtonKind::Danger, Icon::Trash).clicked() {
                    confirm = true;
                }
            });
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if confirm {
            match fs::remove_file(&path) {
                Ok(()) => {
                    events.push(LibraryEvent::Notice(
                        ToastKind::Success,
                        format!("Deleted {name}"),
                    ));
                    state.thumbnails.remove(&path);
                    state.failed.remove(&path);
                    state.pending_delete = None;
                    state.refresh(config);
                }
                Err(err) => {
                    state.pending_delete = None;
                    events.push(LibraryEvent::Notice(
                        ToastKind::Error,
                        format!("Could not delete {name}: {err}"),
                    ));
                }
            }
        } else if close {
            state.pending_delete = None;
        }
    }

    events
}

fn draw_capture_card(
    ui: &mut Ui,
    ctx: &Context,
    state: &mut LibraryState,
    item: &CaptureItem,
    card_w: f32,
    events: &mut Vec<LibraryEvent>,
) {
    let thumb_h = (card_w * 0.48).round();
    let frame = egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::same(10));
    frame.show(ui, |ui| {
        ui.set_width(card_w - 20.0);
        ui.spacing_mut().item_spacing = vec2(6.0, 5.0);

        let texture = state.thumbnail_for(ctx, item);
        let (thumb_rect, response) = ui.allocate_exact_size(vec2(card_w - 20.0, thumb_h), Sense::click());
        let painter = ui.painter();
        painter.rect_filled(thumb_rect, CornerRadius::same(11), CANVAS_BG);
        if let Some(tex) = &texture {
            let size = tex.size_vec2();
            let scale = (thumb_rect.width() / size.x).min(thumb_rect.height() / size.y);
            let draw_size = size * scale;
            let draw_rect = Rect::from_center_size(thumb_rect.center(), draw_size);
            painter.image(
                tex.id(),
                draw_rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            // Placeholder art while a thumbnail is unavailable.
            let center = thumb_rect.center();
            for (radius, alpha) in [(thumb_h * 0.5, 14u8), (thumb_h * 0.35, 16), (thumb_h * 0.2, 18)] {
                painter.circle_filled(
                    center,
                    radius,
                    Color32::from_rgba_unmultiplied(255, 107, 87, alpha),
                );
            }
            widgets::draw_icon(
                painter,
                Rect::from_center_size(center, Vec2::splat(34.0)),
                item.kind.icon(),
                Color32::from_white_alpha(160),
            );
        }
        if response.hovered() {
            painter.rect_stroke(
                thumb_rect,
                CornerRadius::same(11),
                Stroke::new(1.5_f32, ACCENT),
                StrokeKind::Inside,
            );
        }
        // Kind badge and dimensions/size badge overlay.
        let badge = Rect::from_min_size(thumb_rect.min + vec2(8.0, 8.0), vec2(62.0, 22.0));
        painter.rect_filled(
            badge,
            CornerRadius::same(7),
            Color32::from_rgba_unmultiplied(8, 10, 15, 210),
        );
        let icon_rect =
            Rect::from_center_size(pos2(badge.left() + 14.0, badge.center().y), Vec2::splat(12.0));
        widgets::draw_icon(
            painter,
            icon_rect,
            item.kind.icon(),
            if item.kind == CaptureKind::Video {
                RECORD
            } else {
                TEAL
            },
        );
        painter.text(
            pos2(badge.left() + 24.0, badge.center().y),
            Align2::LEFT_CENTER,
            item.kind.badge(),
            FontId::proportional(10.0),
            TEXT,
        );
        if let Some((w, h)) = item.dimensions {
            let label = format!("{w}×{h}");
            let galley = painter.layout_no_wrap(label, FontId::proportional(11.0), TEXT);
            let pill_rect = Rect::from_min_size(
                pos2(
                    thumb_rect.right() - galley.size().x - 22.0,
                    thumb_rect.top() + 8.0,
                ),
                vec2(galley.size().x + 14.0, 22.0),
            );
            painter.rect_filled(
                pill_rect,
                CornerRadius::same(7),
                Color32::from_rgba_unmultiplied(8, 10, 15, 200),
            );
            painter.galley(
                pos2(
                    pill_rect.left() + 7.0,
                    pill_rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                TEXT,
            );
        }
        let open_on_click = response.clicked() || response.double_clicked();
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(util::truncate_chars(&item.name(), 36))
                .size(13.5)
                .color(TEXT),
        );
        ui.label(
            egui::RichText::new(util::truncate_chars(&item.meta_line(), 46))
                .size(11.5)
                .color(MUTED),
        );
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let primary_label = if item.kind == CaptureKind::Screenshot {
                "Annotate"
            } else {
                "Play"
            };
            let primary_icon = if item.kind == CaptureKind::Screenshot {
                Icon::Editor
            } else {
                Icon::Play
            };
            if widgets::button_small(ui, primary_label, ButtonKind::Secondary, Some(primary_icon), true)
                .clicked()
                || open_on_click
            {
                if item.kind == CaptureKind::Screenshot {
                    events.push(LibraryEvent::OpenScreenshot(item.path.clone()));
                } else {
                    events.push(LibraryEvent::OpenVideo(item.path.clone()));
                }
            }
            if widgets::button_small(ui, "Folder", ButtonKind::Ghost, Some(Icon::Folder), true).clicked() {
                if let Err(err) = util::reveal_in_file_manager(&item.path) {
                    events.push(LibraryEvent::Notice(ToastKind::Error, err));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::icon_button(ui, Icon::Trash, "Delete capture", false, true).clicked() {
                    state.pending_delete = Some(item.path.clone());
                }
            });
        });
    });
}

/// Compact card for Studio's "Recent captures" strip. Returns a click event path.
pub fn recent_card(
    ui: &mut Ui,
    ctx: &Context,
    state: &mut LibraryState,
    item: &CaptureItem,
    width: f32,
) -> bool {
    let mut clicked = false;
    egui::Frame::new()
        .fill(PANEL_DEEP)
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(width - 20.0);
            let thumb_h = 100.0;
            let (thumb_rect, response) = ui.allocate_exact_size(vec2(width - 20.0, thumb_h), Sense::click());
            let painter = ui.painter();
            painter.rect_filled(thumb_rect, CornerRadius::same(9), CANVAS_BG);
            if let Some(tex) = state.thumbnail_for(ctx, item) {
                let size = tex.size_vec2();
                let scale = (thumb_rect.width() / size.x).min(thumb_rect.height() / size.y);
                let draw_rect = Rect::from_center_size(thumb_rect.center(), size * scale);
                painter.image(
                    tex.id(),
                    draw_rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                widgets::draw_icon(
                    painter,
                    Rect::from_center_size(thumb_rect.center(), Vec2::splat(28.0)),
                    item.kind.icon(),
                    Color32::from_white_alpha(140),
                );
            }
            if response.hovered() {
                painter.rect_stroke(
                    thumb_rect,
                    CornerRadius::same(9),
                    Stroke::new(1.5_f32, ACCENT),
                    StrokeKind::Inside,
                );
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                widgets::draw_icon(
                    ui.painter(),
                    Rect::from_center_size(ui.cursor().min + vec2(7.0, 9.0), Vec2::splat(13.0)),
                    item.kind.icon(),
                    MUTED,
                );
                ui.add_space(17.0);
                ui.label(
                    egui::RichText::new(util::truncate_chars(&item.name(), (width / 8.5) as usize))
                        .size(12.0)
                        .color(TEXT),
                );
            });
            ui.label(egui::RichText::new(item.meta_line()).size(10.5).color(FAINT));
            if response.clicked() || response.double_clicked() {
                clicked = true;
            }
        });
    clicked
}
