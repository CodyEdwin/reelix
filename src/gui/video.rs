//! Video Studio: embedded player, non-destructive timeline editor and exporter.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, Context, CornerRadius, CursorIcon, FontId, Layout, Pos2, Rect, Sense,
    Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};

use crate::config::{Config, Quality};
use crate::environment::Environment;
use crate::util;
use crate::video::{
    self, AspectPreset, Clip, ExportSession, NormalizedRect, TitlePosition, VideoInfo, VideoProject,
};

use super::library::{CaptureItem, CaptureKind, LibraryState};
use super::theme::{self, *};
use super::widgets::{self, ButtonKind, Icon};

const CLIP_COLORS: [Color32; 5] = [
    Color32::from_rgb(255, 107, 87),
    Color32::from_rgb(62, 214, 197),
    Color32::from_rgb(255, 180, 84),
    Color32::from_rgb(110, 178, 255),
    Color32::from_rgb(255, 122, 196),
];

pub enum VideoEvent {
    Notice(ToastKind, String),
    Exported(PathBuf),
    OpenStudio,
    OpenLibrary,
    OpenVideo(PathBuf),
}

#[derive(Default)]
struct FrameSlot {
    seq: u64,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[allow(clippy::too_many_arguments)]
fn spawn_frame_stream(
    ffmpeg: String,
    source: PathBuf,
    start: f64,
    duration: f64,
    fps: u32,
    width: u32,
    height: u32,
    generation: Arc<AtomicU64>,
    slot: Arc<Mutex<FrameSlot>>,
) -> JoinHandle<()> {
    let my_gen = generation.fetch_add(1, Ordering::SeqCst) + 1;
    thread::spawn(move || {
        let args = video::stream_decode_args(&source, start, duration, fps, width, height);
        let Ok(mut child) = Command::new(&ffmpeg)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let frame_size = width as usize * height as usize * 4;
        if let Some(mut stdout) = child.stdout.take() {
            loop {
                if generation.load(Ordering::SeqCst) != my_gen {
                    break;
                }
                match video::read_raw_frame(&mut stdout, frame_size) {
                    Ok(Some(frame)) => {
                        if generation.load(Ordering::SeqCst) != my_gen {
                            break;
                        }
                        let mut shared = lock(&slot);
                        shared.seq = shared.seq.wrapping_add(1);
                        shared.width = width;
                        shared.height = height;
                        shared.bytes = frame;
                    }
                    _ => break,
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    })
}

fn spawn_frame_seek(
    ffmpeg: String,
    source: PathBuf,
    time: f64,
    width: u32,
    height: u32,
    generation: Arc<AtomicU64>,
    slot: Arc<Mutex<FrameSlot>>,
) -> JoinHandle<()> {
    let my_gen = generation.fetch_add(1, Ordering::SeqCst) + 1;
    thread::spawn(move || {
        let args = video::frame_extract_args(&source, time, width, height);
        let Ok(output) = Command::new(&ffmpeg)
            .args(&args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            return;
        };
        let frame_size = width as usize * height as usize * 4;
        if output.status.success()
            && output.stdout.len() == frame_size
            && generation.load(Ordering::SeqCst) == my_gen
        {
            let mut shared = lock(&slot);
            if generation.load(Ordering::SeqCst) == my_gen {
                shared.seq = shared.seq.wrapping_add(1);
                shared.width = width;
                shared.height = height;
                shared.bytes = output.stdout;
            }
        }
    })
}

struct PlayerState {
    ffmpeg: String,
    slot: Arc<Mutex<FrameSlot>>,
    generation: Arc<AtomicU64>,
    threads: Vec<JoinHandle<()>>,
    texture: Option<TextureHandle>,
    last_seq: u64,
    preview_size: (u32, u32),
    playing: bool,
    play_wall_start: Instant,
    play_from: f64,
    play_clip: usize,
    last_seek_at: Instant,
    pending_seek: Option<f64>,
}

impl PlayerState {
    fn new(ffmpeg: String) -> Self {
        Self {
            ffmpeg,
            slot: Arc::new(Mutex::new(FrameSlot::default())),
            generation: Arc::new(AtomicU64::new(0)),
            threads: Vec::new(),
            texture: None,
            last_seq: 0,
            preview_size: (16, 9),
            playing: false,
            play_wall_start: Instant::now(),
            play_from: 0.0,
            play_clip: 0,
            last_seek_at: Instant::now() - Duration::from_secs(2),
            pending_seek: None,
        }
    }

    fn set_ffmpeg(&mut self, ffmpeg: &str) {
        self.ffmpeg = ffmpeg.to_string();
    }

    fn prune(&mut self) {
        self.threads.retain(|handle| !handle.is_finished());
    }

    fn load(&mut self, info: &VideoInfo) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.playing = false;
        self.pending_seek = None;
        self.preview_size = video::preview_dimensions(info.width, info.height);
        self.texture = None;
        self.last_seq = 0;
        self.play_from = 0.0;
        self.play_clip = 0;
        self.last_seek_at = Instant::now() - Duration::from_secs(2);
        {
            let mut shared = lock(&self.slot);
            shared.seq = 0;
            shared.width = 0;
            shared.height = 0;
            shared.bytes.clear();
        }
        self.prune();
    }

    /// Pause playback and invalidate any queued decode work.
    fn pause(&mut self) {
        if self.playing || self.pending_seek.is_some() {
            self.playing = false;
            self.pending_seek = None;
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Request a preview frame at `timeline_time` (pauses playback).
    fn seek(&mut self, project: &VideoProject, timeline_time: f64) -> bool {
        self.playing = false;
        self.pending_seek = None;
        let Some((index, source_time, _)) = project.source_time_at(timeline_time) else {
            return false;
        };
        self.play_clip = index;
        self.last_seek_at = Instant::now();
        let (width, height) = self.preview_size;
        let source = project.clips[index].info.path.clone();
        self.prune();
        self.threads.push(spawn_frame_seek(
            self.ffmpeg.clone(),
            source,
            source_time,
            width,
            height,
            Arc::clone(&self.generation),
            Arc::clone(&self.slot),
        ));
        true
    }

    /// Throttled scrubbing: seek immediately when forced or when the last seek
    /// is old enough, otherwise remember the latest target for the next update.
    fn scrub_to(&mut self, project: &VideoProject, timeline_time: f64, force: bool) {
        if force || self.last_seek_at.elapsed() >= Duration::from_millis(130) {
            self.seek(project, timeline_time);
        } else {
            self.pending_seek = Some(timeline_time);
        }
    }

    fn spawn_stream_at(&mut self, project: &VideoProject, timeline_time: f64) {
        let Some((index, source_time, remaining)) = project.source_time_at(timeline_time) else {
            return;
        };
        self.play_clip = index;
        self.play_from = timeline_time;
        self.play_wall_start = Instant::now();
        let (width, height) = self.preview_size;
        let source = project.clips[index].info.path.clone();
        self.prune();
        self.threads.push(spawn_frame_stream(
            self.ffmpeg.clone(),
            source,
            source_time,
            remaining.max(0.03),
            30,
            width,
            height,
            Arc::clone(&self.generation),
            Arc::clone(&self.slot),
        ));
    }

    /// Start real-time playback from the playhead (restarting at 0 from the end).
    fn play(&mut self, project: &VideoProject, playhead: &mut f64) {
        if project.clips.is_empty() {
            return;
        }
        let total = project.total_duration();
        let from = if *playhead >= total - 0.03 {
            0.0
        } else {
            playhead.max(0.0)
        };
        *playhead = from;
        self.playing = true;
        self.pending_seek = None;
        self.spawn_stream_at(project, from);
    }

    /// Advance the playback clock, switch clips, and upload new frames.
    fn update(&mut self, ctx: &Context, project: &VideoProject, playhead: &mut f64) -> bool {
        if self.playing {
            let elapsed = self.play_wall_start.elapsed().as_secs_f64();
            let timeline = self.play_from + elapsed;
            let total = project.total_duration();
            if timeline >= total {
                *playhead = total;
                self.playing = false;
                self.generation.fetch_add(1, Ordering::SeqCst);
            } else {
                *playhead = timeline;
                let (index, _) = project.locate(timeline);
                if index != self.play_clip {
                    // Crossed into the next trimmed clip: restart the decoder exactly there.
                    self.spawn_stream_at(project, timeline);
                }
            }
        } else if let Some(target) = self.pending_seek
            && self.last_seek_at.elapsed() >= Duration::from_millis(110)
        {
            self.pending_seek = None;
            self.seek(project, target);
        }
        self.prune();

        let frame = {
            let shared = lock(&self.slot);
            if shared.seq != self.last_seq
                && !shared.bytes.is_empty()
                && shared.width > 0
                && shared.height > 0
            {
                Some((shared.seq, shared.width, shared.height, shared.bytes.clone()))
            } else {
                None
            }
        };
        if let Some((seq, width, height, bytes)) = frame {
            let image = egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &bytes);
            if let Some(texture) = &mut self.texture {
                texture.set(image, TextureOptions::LINEAR);
            } else {
                self.texture = Some(ctx.load_texture("reelix-video-preview", image, TextureOptions::LINEAR));
            }
            self.last_seq = seq;
            return true;
        }
        false
    }
}

pub struct VideoState {
    project: Option<VideoProject>,
    source_path: Option<PathBuf>,
    selected_clip: usize,
    playhead: f64,
    player: PlayerState,
    crop_tool: bool,
    crop_drag_start: Option<Pos2>,
    crop_drag_current: Option<Pos2>,
    export: Option<ExportSession>,
    export_progress: f32,
    export_cancel_requested: bool,
    export_error: Option<String>,
    last_export: Option<PathBuf>,
}

impl Default for VideoState {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoState {
    pub fn new() -> Self {
        Self {
            project: None,
            source_path: None,
            selected_clip: 0,
            playhead: 0.0,
            player: PlayerState::new("ffmpeg".to_string()),
            crop_tool: false,
            crop_drag_start: None,
            crop_drag_current: None,
            export: None,
            export_progress: 0.0,
            export_cancel_requested: false,
            export_error: None,
            last_export: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.player.playing || self.export.is_some()
    }

    /// Progress (0..1) while an export is running.
    pub fn export_progress(&self) -> Option<f32> {
        self.export.as_ref().map(|_| self.export_progress.clamp(0.0, 1.0))
    }

    pub fn pause(&mut self) {
        self.player.pause();
    }

    /// Load a recording into the Video Studio. Blocks the export slot until any
    /// running export is cancelled or finished.
    pub fn open_path(&mut self, path: &Path, ffmpeg_program: &str, config: &Config) -> Result<(), String> {
        if self.export.is_some() {
            return Err("An export is still running — cancel it or wait for it to finish first".to_string());
        }
        let info = video::probe_video(path)?;
        let mut project = VideoProject::new(info);
        project.quality = match config.quality {
            Quality::Lossless => Quality::Studio,
            other => other,
        };
        project.fps = 30;
        self.player.set_ffmpeg(ffmpeg_program);
        self.player.load(&project.clips[0].info);
        self.player.seek(&project, 0.0);
        self.project = Some(project);
        self.source_path = Some(path.to_path_buf());
        self.selected_clip = 0;
        self.playhead = 0.0;
        self.crop_tool = false;
        self.crop_drag_start = None;
        self.crop_drag_current = None;
        self.export_progress = 0.0;
        self.export_cancel_requested = false;
        self.export_error = None;
        self.last_export = None;
        Ok(())
    }

    /// Poll a background export for progress/completion. Safe to call every frame.
    pub fn poll_export(&mut self) -> Vec<VideoEvent> {
        let mut events = Vec::new();
        let polled = self.export.as_mut().map(|session| {
            self.export_progress = session.progress();
            session.poll()
        });
        if let Some(Some(result)) = polled {
            self.export = None;
            self.export_cancel_requested = false;
            match result {
                Ok(res) => {
                    self.last_export = Some(res.output.clone());
                    self.export_error = None;
                    events.push(VideoEvent::Exported(res.output.clone()));
                    events.push(VideoEvent::Notice(
                        ToastKind::Success,
                        format!(
                            "Video exported · {} · {} → {}",
                            util::human_clock(res.duration),
                            util::human_bytes(res.size),
                            res.output.display()
                        ),
                    ));
                }
                Err(err) if err.contains("cancelled") => {
                    self.export_progress = 0.0;
                    events.push(VideoEvent::Notice(
                        ToastKind::Info,
                        "Export cancelled".to_string(),
                    ));
                }
                Err(err) => {
                    self.export_progress = 0.0;
                    self.export_error = Some(err.clone());
                    events.push(VideoEvent::Notice(
                        ToastKind::Error,
                        format!("Export failed: {err}"),
                    ));
                }
            }
        }
        events
    }

    fn toggle_play(&mut self) {
        let Some(project) = self.project.as_ref() else {
            return;
        };
        if self.player.playing {
            self.player.pause();
        } else {
            let mut playhead = self.playhead;
            self.player.play(project, &mut playhead);
            self.playhead = playhead;
        }
    }

    fn pause_and_seek(&mut self) {
        self.crop_tool = false;
        self.crop_drag_start = None;
        self.crop_drag_current = None;
        let Some(project) = self.project.as_ref() else {
            return;
        };
        let total = project.total_duration();
        self.playhead = self.playhead.clamp(0.0, total);
        if self.selected_clip >= project.clips.len() {
            self.selected_clip = project.clips.len().saturating_sub(1);
        }
        self.player.pause();
        self.player.seek(project, self.playhead);
    }

    fn start_export(&mut self, config: &Config, ffmpeg_program: &str, events: &mut Vec<VideoEvent>) {
        let Some(project) = self.project.as_ref() else {
            return;
        };
        if let Err(err) = project.validate() {
            events.push(VideoEvent::Notice(ToastKind::Error, err));
            return;
        }
        let dir = Config::resolved_dir(&config.output_dir);
        if let Err(err) = std::fs::create_dir_all(&dir) {
            events.push(VideoEvent::Notice(
                ToastKind::Error,
                format!("Cannot create {}: {err}", dir.display()),
            ));
            return;
        }
        let output = util::unique_path(&dir, &format!("reelix-{}-edit", util::file_stamp()), "mp4");
        self.player.pause();
        match ExportSession::start(project, &output, ffmpeg_program) {
            Ok(session) => {
                self.export = Some(session);
                self.export_progress = 0.0;
                self.export_cancel_requested = false;
                self.export_error = None;
            }
            Err(err) => events.push(VideoEvent::Notice(
                ToastKind::Error,
                format!("Could not start export: {err}"),
            )),
        }
    }

    /// Render the complete Video Studio page.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        env: &Environment,
        config: &Config,
        library: &mut LibraryState,
    ) -> Vec<VideoEvent> {
        let mut events = self.poll_export();
        if self.project.is_none() {
            self.show_empty(ui, ctx, library, &mut events);
            return events;
        }

        // Advance playback / texture before drawing.
        let mut playhead = self.playhead;
        let mut playing_changed = false;
        if let Some(project) = self.project.as_ref() {
            let mut ph = playhead;
            playing_changed = self.player.update(ctx, project, &mut ph);
            playhead = ph.clamp(0.0, project.total_duration());
        }
        self.playhead = playhead;
        let _ = playing_changed;

        if !ctx.wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
                self.toggle_play();
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.crop_tool = false;
                self.crop_drag_start = None;
                self.crop_drag_current = None;
            }
        }

        let gap = 14.0;
        let avail_w = ui.available_width();
        let avail_h = ui.available_height().max(540.0);
        let left_w = ((avail_w - gap) * 0.64).floor().max(560.0);
        let right_w = (avail_w - gap - left_w).max(300.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(vec2(left_w, avail_h), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(left_w);
                self.show_player(ui, ctx);
                ui.add_space(6.0);
                self.show_transport(ui, ctx);
                ui.add_space(6.0);
                self.show_timeline(ui, ctx);
                ui.add_space(6.0);
                self.show_clip_toolbar(ui, ctx, &mut events);
                ui.add_space(2.0);
                self.show_add_clip_row(ui, ctx, library, &mut events);
            });
            ui.allocate_ui_with_layout(vec2(right_w, avail_h), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(right_w);
                egui::ScrollArea::vertical()
                    .id_salt("reelix-video-inspector")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.show_inspector(ui, ctx, env, config, &mut events);
                        ui.add_space(8.0);
                    });
            });
        });

        // Keep the clock and decoder frames flowing while playing/exporting.
        if self.player.playing || self.export.is_some() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        events
    }

    // ------------------------------------------------------------- empty page

    fn show_empty(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        library: &mut LibraryState,
        events: &mut Vec<VideoEvent>,
    ) {
        let videos: Vec<CaptureItem> = library
            .items
            .iter()
            .filter(|item| item.kind == CaptureKind::Video)
            .take(6)
            .cloned()
            .collect();
        egui::Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
            .corner_radius(CornerRadius::same(20))
            .inner_margin(egui::Margin::same(24))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;
                    theme::radial_glow(ui.painter(), ui.cursor().min + vec2(38.0, 40.0), 60.0, PANEL, ACCENT, 0.22);
                    let (rect, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
                    ui.painter().rect_filled(rect, CornerRadius::same(20), ACCENT_SOFT);
                    widgets::draw_icon(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(30.0)), Icon::Film, ACCENT);
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new("VIDEO STUDIO").size(11.0).color(ACCENT));
                        ui.label(egui::RichText::new("Make videos without leaving Reelix").size(26.0).color(TEXT));
                        ui.label(
                            egui::RichText::new("Play a recording, trim the best moments, join clips, crop for Shorts or square posts, add a title and export an MP4.")
                                .size(13.5)
                                .color(MUTED),
                        );
                    });
                });
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new("Embedded player · Trim & split · Multi-clip timeline · Crop presets · Title overlay · Audio & volume · H.264/AAC MP4 export")
                        .size(12.0)
                        .color(FAINT),
                );
            });
        ui.add_space(14.0);
        if videos.is_empty() {
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(egui::Margin::same(22))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        ui.add_space(8.0);
                        widgets::draw_icon(ui.painter(), Rect::from_center_size(ui.cursor().min + vec2(ui.available_width() / 2.0, 10.0), Vec2::splat(24.0)), Icon::Film, MUTED);
                        ui.add_space(28.0);
                        ui.label(egui::RichText::new("No recordings yet").size(17.0).color(TEXT));
                        ui.label(egui::RichText::new("Record your screen in Studio, then come back here to turn it into a polished video.").size(12.5).color(MUTED));
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.add_space(((ui.available_width() - 330.0) / 2.0).max(0.0));
                            if widgets::button_icon(ui, "Open Studio", ButtonKind::Primary, Icon::Studio).clicked() {
                                events.push(VideoEvent::OpenStudio);
                            }
                            if widgets::button_icon(ui, "Open Library", ButtonKind::Secondary, Icon::Library).clicked() {
                                events.push(VideoEvent::OpenLibrary);
                            }
                        });
                        ui.add_space(8.0);
                    });
                });
            return;
        }
        egui::Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Pick a recording to edit")
                            .size(15.0)
                            .color(TEXT),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button_small(
                            ui,
                            "Open Library",
                            ButtonKind::Ghost,
                            Some(Icon::Library),
                            true,
                        )
                        .clicked()
                        {
                            events.push(VideoEvent::OpenLibrary);
                        }
                    });
                });
                ui.add_space(6.0);
                for item in &videos {
                    let mut open = false;
                    egui::Frame::new()
                        .fill(PANEL_DEEP)
                        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::symmetric(12, 9))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (thumb, _) = ui.allocate_exact_size(vec2(104.0, 58.0), Sense::hover());
                                ui.painter().rect_filled(thumb, CornerRadius::same(8), CANVAS_BG);
                                if let Some(texture) = library.thumbnail_for(ctx, item) {
                                    let size = texture.size_vec2();
                                    let scale = (thumb.width() / size.x).min(thumb.height() / size.y);
                                    let rect = Rect::from_center_size(thumb.center(), size * scale);
                                    ui.painter().image(
                                        texture.id(),
                                        rect,
                                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                }
                                ui.add_space(4.0);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(
                                        egui::RichText::new(util::truncate_chars(&item.name(), 46))
                                            .size(13.5)
                                            .color(TEXT),
                                    );
                                    ui.label(egui::RichText::new(item.meta_line()).size(11.5).color(MUTED));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if widgets::button_small(
                                        ui,
                                        "Open editor",
                                        ButtonKind::Primary,
                                        Some(Icon::Editor),
                                        true,
                                    )
                                    .clicked()
                                    {
                                        open = true;
                                    }
                                });
                            });
                        });
                    if open {
                        events.push(VideoEvent::OpenVideo(item.path.clone()));
                    }
                    ui.add_space(6.0);
                }
            });
    }

    // ---------------------------------------------------------------- player

    fn show_player(&mut self, ui: &mut Ui, ctx: &Context) {
        let width = ui.available_width();
        let height = (width * 0.5).clamp(260.0, 360.0);
        let (canvas, response) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
        let painter = ui.painter_at(canvas);
        painter.rect_filled(canvas, CornerRadius::same(16), CANVAS_BG);
        painter.rect_stroke(
            canvas,
            CornerRadius::same(16),
            Stroke::new(1.0_f32, BORDER_SOFT),
            StrokeKind::Inside,
        );

        let mut toggle_click = false;
        let mut finalize_crop: Option<NormalizedRect> = None;
        let mut cancel_crop_tool = false;

        {
            let Some(project) = self.project.as_ref() else {
                return;
            };
            let (out_w, out_h) = project.output_dimensions().unwrap_or((16, 9));
            let src_aspect = project
                .first_info()
                .map(|info| info.width as f32 / info.height.max(1) as f32)
                .unwrap_or(16.0 / 9.0);
            let crop = project.crop;
            let crop_aspect = (out_w as f32 / out_h.max(1) as f32).max(0.05);
            let title_active = project.title.active();
            let title_text = project.title.text.clone();
            let title_pos = project.title.position;

            if self.crop_tool {
                // Full-frame crop editor.
                let full_rect = fit_rect(canvas, src_aspect, 20.0);
                if let Some(texture) = &self.player.texture {
                    painter.image(
                        texture.id(),
                        full_rect,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    draw_loading(&painter, full_rect);
                }
                let (pointer, pressed, down, released) = ui.input(|i| {
                    (
                        i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()),
                        i.pointer.primary_pressed(),
                        i.pointer.primary_down(),
                        i.pointer.primary_released(),
                    )
                });
                if let Some(p) = pointer
                    && canvas.contains(p)
                {
                    ctx.set_cursor_icon(CursorIcon::Crosshair);
                }
                let to_norm = |p: Pos2| -> Pos2 {
                    let x = ((p.x - full_rect.left()) / full_rect.width()).clamp(0.0, 1.0);
                    let y = ((p.y - full_rect.top()) / full_rect.height()).clamp(0.0, 1.0);
                    pos2(x, y)
                };
                if pressed
                    && let Some(p) = pointer
                    && full_rect.contains(p)
                {
                    let n = to_norm(p);
                    self.crop_drag_start = Some(n);
                    self.crop_drag_current = Some(n);
                } else if down
                    && self.crop_drag_start.is_some()
                    && let Some(p) = pointer
                {
                    self.crop_drag_current = Some(to_norm(p));
                }
                let active_preview = match (self.crop_drag_start, self.crop_drag_current) {
                    (Some(a), Some(b)) if (a.x - b.x).abs() > 0.001 || (a.y - b.y).abs() > 0.001 => {
                        Some(NormalizedRect::from_corners(a.x, a.y, b.x, b.y))
                    }
                    _ => None,
                };
                if released
                    && let (Some(a), Some(b)) = (self.crop_drag_start.take(), self.crop_drag_current.take())
                    && (a.x - b.x).abs() >= 0.03
                    && (a.y - b.y).abs() >= 0.03
                {
                    finalize_crop = Some(NormalizedRect::from_corners(a.x, a.y, b.x, b.y));
                }
                let display_crop = active_preview.unwrap_or(crop);
                let crop_rect = Rect::from_min_max(
                    pos2(
                        full_rect.left() + display_crop.x * full_rect.width(),
                        full_rect.top() + display_crop.y * full_rect.height(),
                    ),
                    pos2(
                        full_rect.left() + (display_crop.x + display_crop.width) * full_rect.width(),
                        full_rect.top() + (display_crop.y + display_crop.height) * full_rect.height(),
                    ),
                );
                paint_crop_mask_video(&painter, full_rect, crop_rect);
                painter.rect_stroke(
                    crop_rect,
                    CornerRadius::ZERO,
                    Stroke::new(2.0_f32, ACCENT),
                    StrokeKind::Inside,
                );
                for corner in [
                    crop_rect.left_top(),
                    crop_rect.right_top(),
                    crop_rect.left_bottom(),
                    crop_rect.right_bottom(),
                ] {
                    painter.rect_filled(
                        Rect::from_center_size(corner, vec2(9.0, 9.0)),
                        CornerRadius::same(2),
                        ACCENT,
                    );
                }
                let label = format!(
                    "{}×{} output  ·  drag to reframe, Esc to leave crop mode",
                    (project.first_info().map(|i| i.width).unwrap_or(16) as f32 * display_crop.width).round()
                        as u32
                        / 2
                        * 2,
                    (project.first_info().map(|i| i.height).unwrap_or(9) as f32 * display_crop.height).round()
                        as u32
                        / 2
                        * 2
                );
                draw_badge(
                    &painter,
                    pos2(canvas.center().x, canvas.top() + 12.0),
                    Align2::CENTER_TOP,
                    &label,
                    ACCENT,
                );
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel_crop_tool = true;
                }
            } else {
                // Normal cropped preview.
                let display = fit_rect(canvas, crop_aspect, 18.0);
                painter.rect_filled(
                    display.expand(2.0),
                    CornerRadius::same(4),
                    Color32::from_black_alpha(90),
                );
                if let Some(texture) = &self.player.texture {
                    let uv = Rect::from_min_max(
                        pos2(crop.x.clamp(0.0, 1.0), crop.y.clamp(0.0, 1.0)),
                        pos2(
                            (crop.x + crop.width).clamp(0.0, 1.0),
                            (crop.y + crop.height).clamp(0.0, 1.0),
                        ),
                    );
                    painter.image(texture.id(), display, uv, Color32::WHITE);
                } else {
                    draw_loading(&painter, display);
                }
                if title_active {
                    draw_title_preview(&painter, display, &title_text, title_pos, out_w, out_h);
                }
                // Status badge and format.
                let (status_text, status_color) = if self.player.playing {
                    ("● PLAYING", ACCENT)
                } else {
                    ("PAUSED", MUTED)
                };
                draw_badge(
                    &painter,
                    pos2(canvas.left() + 12.0, canvas.top() + 12.0),
                    Align2::LEFT_TOP,
                    status_text,
                    status_color,
                );
                let info = format!("{out_w}×{out_h} · {}", project.aspect.label());
                draw_badge(
                    &painter,
                    pos2(canvas.right() - 12.0, canvas.top() + 12.0),
                    Align2::RIGHT_TOP,
                    &info,
                    MUTED,
                );
                if response.clicked() {
                    toggle_click = true;
                }
                if response.hovered() && !self.crop_tool {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
            }
        }

        if cancel_crop_tool {
            self.crop_tool = false;
            self.crop_drag_start = None;
            self.crop_drag_current = None;
        }
        if let Some(rect) = finalize_crop {
            if let Some(project) = self.project.as_mut() {
                project.set_custom_crop(rect);
            }
            self.crop_tool = false;
            self.crop_drag_start = None;
            self.crop_drag_current = None;
        }
        if toggle_click {
            self.toggle_play();
        }
    }

    fn show_transport(&mut self, ui: &mut Ui, ctx: &Context) {
        let _ = ctx;
        let Some(project) = self.project.as_ref() else {
            return;
        };
        let total = project.total_duration();
        let (mut jump_start, mut play_pause, mut jump_end) = (false, false, false);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if widgets::icon_button(ui, Icon::SkipBack, "Jump to start", false, true).clicked() {
                jump_start = true;
            }
            let (label, icon, kind) = if self.player.playing {
                ("Pause", Icon::Pause, ButtonKind::Secondary)
            } else {
                ("Play", Icon::Play, ButtonKind::Primary)
            };
            if widgets::button_large(ui, label, kind, Some(icon), true, 108.0).clicked() {
                play_pause = true;
            }
            if widgets::icon_button(ui, Icon::SkipForward, "Jump to end", false, total > 0.1).clicked() {
                jump_end = true;
            }
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(format!(
                    "{} / {}",
                    video::format_timecode(self.playhead),
                    video::format_timecode(total)
                ))
                .font(FontId::monospace(14.0))
                .color(TEXT),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let clips = project.clips.len();
                let audio = if project.any_audio() { "AAC audio" } else { "muted" };
                let meta = format!(
                    "{clips} clip{} · {audio} · export {} fps · Space toggles playback",
                    if clips == 1 { "" } else { "s" },
                    project.fps
                );
                ui.label(egui::RichText::new(meta).size(11.0).color(FAINT));
            });
        });
        if jump_start {
            self.player.pause();
            self.playhead = 0.0;
            self.selected_clip = 0;
            if let Some(project) = self.project.as_ref() {
                self.player.seek(project, 0.0);
            }
        }
        if play_pause {
            self.toggle_play();
        }
        if jump_end {
            self.player.pause();
            self.playhead = (total - 0.04).max(0.0);
            if let Some(project) = self.project.as_ref() {
                self.selected_clip = project.clips.len().saturating_sub(1);
                self.player.seek(project, self.playhead);
            }
        }
    }

    fn show_timeline(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(project) = self.project.as_ref() else {
            return;
        };
        let total = project.total_duration().max(0.01);
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(vec2(width, 98.0), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(14), PANEL);
        painter.rect_stroke(
            rect,
            CornerRadius::same(14),
            Stroke::new(1.0_f32, BORDER_SOFT),
            StrokeKind::Inside,
        );

        let track = Rect::from_min_max(
            pos2(rect.left() + 14.0, rect.top() + 32.0),
            pos2(rect.right() - 14.0, rect.bottom() - 14.0),
        );
        let x_for = |t: f64| track.left() + track.width() * (t / total).clamp(0.0, 1.0) as f32;

        // Ruler ticks.
        let step = nice_time_step(total / 5.0);
        let mut tick = 0.0f64;
        while tick <= total + 1e-6 {
            let x = x_for(tick);
            painter.line_segment(
                [pos2(x, track.top() - 5.0), pos2(x, track.top())],
                Stroke::new(1.0_f32, BORDER),
            );
            painter.text(
                pos2(x + 3.0, rect.top() + 8.0),
                Align2::LEFT_TOP,
                video::format_timecode(tick),
                FontId::proportional(10.0),
                FAINT,
            );
            tick += step;
        }
        // Track base.
        painter.rect_filled(track, CornerRadius::same(8), PANEL_DEEP);
        // Clips.
        let mut x_cursor = track.left();
        for (index, clip) in project.clips.iter().enumerate() {
            let clip_w = (track.width() * (clip.duration() / total) as f32).max(8.0);
            let clip_rect = Rect::from_min_max(
                pos2(x_cursor, track.top()),
                pos2((x_cursor + clip_w).min(track.right()), track.bottom()),
            );
            let color = CLIP_COLORS[index % CLIP_COLORS.len()];
            let selected = index == self.selected_clip;
            let fill = theme::mix(PANEL_DEEP, color, if selected { 0.34 } else { 0.20 });
            painter.rect_filled(clip_rect.shrink2(vec2(1.0, 1.0)), CornerRadius::same(7), fill);
            let border = if selected {
                color
            } else {
                theme::mix(PANEL_DEEP, color, 0.55)
            };
            painter.rect_stroke(
                clip_rect.shrink2(vec2(1.0, 1.0)),
                CornerRadius::same(7),
                Stroke::new(if selected { 1.8_f32 } else { 1.0_f32 }, border),
                StrokeKind::Inside,
            );
            let strip =
                Rect::from_min_size(clip_rect.min + vec2(4.0, 3.0), vec2((clip_w - 8.0).max(0.0), 3.0));
            painter.rect_filled(strip, CornerRadius::same(2), color);
            if clip_w > 54.0 {
                let label = format!("{}  {}", index + 1, video::format_timecode(clip.duration()));
                painter.text(
                    clip_rect.min + vec2(8.0, 13.0),
                    Align2::LEFT_TOP,
                    util::truncate_chars(&label, (clip_w / 7.0) as usize),
                    FontId::proportional(11.0),
                    TEXT,
                );
            }
            if clip_w > 120.0 {
                painter.text(
                    clip_rect.min + vec2(8.0, 30.0),
                    Align2::LEFT_TOP,
                    util::truncate_chars(&clip.name(), (clip_w / 6.5) as usize),
                    FontId::proportional(10.0),
                    theme::mix(PANEL_DEEP, color, 0.85),
                );
            }
            x_cursor += clip_w;
        }
        // Playhead.
        let px = x_for(self.playhead);
        painter.line_segment(
            [pos2(px, track.top() - 6.0), pos2(px, track.bottom() + 4.0)],
            Stroke::new(2.0_f32, Color32::WHITE),
        );
        painter.circle_filled(pos2(px, track.top() - 6.0), 6.0, ACCENT);
        painter.circle_filled(pos2(px, track.top() - 6.0), 2.7, Color32::WHITE);

        // Scrubbing / clip selection.
        let mut scrub: Option<(f64, bool)> = None;
        if response.hovered() || response.dragged() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let (pressed, down, pointer) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()),
            )
        });
        if (pressed || down)
            && let Some(p) = pointer
            && rect.contains(p)
        {
            let t = ((p.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64 * total;
            scrub = Some((t, pressed));
        }
        // End of borrow of self.project: compute selected clip after.
        let locate_project = scrub.map(|(t, _)| (t, project.locate(t).0));
        if let Some((t, clip_index)) = locate_project {
            let force = scrub.is_some_and(|(_, pressed)| pressed);
            self.playhead = t.clamp(0.0, total);
            self.selected_clip = clip_index;
            self.crop_tool = false;
            self.player.pause();
            if let Some(project) = self.project.as_ref() {
                self.player.scrub_to(project, self.playhead, force);
            }
        }
    }

    fn show_clip_toolbar(&mut self, ui: &mut Ui, ctx: &Context, events: &mut Vec<VideoEvent>) {
        let _ = ctx;
        let mut action: Option<&'static str> = None;
        let clip_count = self.project.as_ref().map(|p| p.clips.len()).unwrap_or(0);
        let can_delete = clip_count > 1;
        let sel = self.selected_clip.min(clip_count.saturating_sub(1));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            if widgets::button_small(ui, "Set in", ButtonKind::Secondary, Some(Icon::Play), true).clicked() {
                action = Some("in");
            }
            if widgets::button_small(ui, "Set out", ButtonKind::Secondary, Some(Icon::Stop), true).clicked() {
                action = Some("out");
            }
            if widgets::button_small(ui, "Split", ButtonKind::Secondary, Some(Icon::Crop), true).clicked() {
                action = Some("split");
            }
            if widgets::button_small(ui, "Delete", ButtonKind::Danger, Some(Icon::Trash), can_delete)
                .clicked()
            {
                action = Some("delete");
            }
            if widgets::button_small(ui, "Move left", ButtonKind::Ghost, None, sel > 0).clicked() {
                action = Some("left");
            }
            if widgets::button_small(ui, "Move right", ButtonKind::Ghost, None, sel + 1 < clip_count)
                .clicked()
            {
                action = Some("right");
            }
        });
        if let Some(action) = action {
            self.handle_clip_action(action, events);
        }
    }

    fn handle_clip_action(&mut self, action: &str, events: &mut Vec<VideoEvent>) {
        let mut notice: Option<(ToastKind, String)> = None;
        let mut changed = false;
        if let Some(project) = self.project.as_mut() {
            if project.clips.is_empty() {
                return;
            }
            let sel = self.selected_clip.min(project.clips.len() - 1);
            self.selected_clip = sel;
            match action {
                "in" => {
                    let clip_start_t = project.clip_timeline_start(sel);
                    let clip = &project.clips[sel];
                    let local = (self.playhead - clip_start_t).max(0.0);
                    let new_start = clip.start + local;
                    let end = clip.end;
                    if new_start > end - 0.1 {
                        notice = Some((
                            ToastKind::Info,
                            "Move the playhead earlier inside the clip to set the in point".to_string(),
                        ));
                    } else if let Err(err) = project.trim_clip(sel, new_start, end) {
                        notice = Some((ToastKind::Error, err));
                    } else {
                        self.playhead = project.clip_timeline_start(sel);
                        changed = true;
                        notice = Some((
                            ToastKind::Info,
                            format!(
                                "Trimmed start to {} of clip {}",
                                video::format_timecode(new_start),
                                sel + 1
                            ),
                        ));
                    }
                }
                "out" => {
                    let clip_start_t = project.clip_timeline_start(sel);
                    let clip = &project.clips[sel];
                    let local = (self.playhead - clip_start_t).clamp(0.0, clip.duration());
                    let start = clip.start;
                    let new_end = clip.start + local;
                    if new_end < start + 0.1 {
                        notice = Some((
                            ToastKind::Info,
                            "Move the playhead later inside the clip to set the out point".to_string(),
                        ));
                    } else if let Err(err) = project.trim_clip(sel, start, new_end.min(clip.end)) {
                        notice = Some((ToastKind::Error, err));
                    } else {
                        changed = true;
                        notice = Some((
                            ToastKind::Info,
                            format!(
                                "Trimmed end to {} of clip {}",
                                video::format_timecode(new_end),
                                sel + 1
                            ),
                        ));
                    }
                }
                "split" => match project.split_at(self.playhead) {
                    Ok(new_index) => {
                        self.selected_clip = new_index;
                        changed = true;
                        notice = Some((
                            ToastKind::Info,
                            format!(
                                "Split at {} — now {} clips",
                                video::format_timecode(self.playhead),
                                project.clips.len()
                            ),
                        ));
                    }
                    Err(err) => notice = Some((ToastKind::Info, err)),
                },
                "delete" => match project.remove_clip(sel) {
                    Ok(()) => {
                        self.selected_clip = sel.min(project.clips.len() - 1);
                        changed = true;
                        notice = Some((ToastKind::Info, "Clip removed from the timeline".to_string()));
                    }
                    Err(err) => notice = Some((ToastKind::Info, err)),
                },
                "left" if sel > 0 => {
                    if let Err(err) = project.move_clip(sel, sel - 1) {
                        notice = Some((ToastKind::Error, err));
                    } else {
                        self.selected_clip = sel - 1;
                        self.playhead = project.clip_timeline_start(sel - 1);
                        changed = true;
                    }
                }
                "right" if sel + 1 < project.clips.len() => {
                    if let Err(err) = project.move_clip(sel, sel + 1) {
                        notice = Some((ToastKind::Error, err));
                    } else {
                        self.selected_clip = sel + 1;
                        self.playhead = project.clip_timeline_start(sel + 1);
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        if changed {
            self.pause_and_seek();
        }
        if let Some((kind, message)) = notice {
            events.push(VideoEvent::Notice(kind, message));
        }
    }

    fn show_add_clip_row(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        library: &mut LibraryState,
        events: &mut Vec<VideoEvent>,
    ) {
        let videos: Vec<CaptureItem> = library
            .items
            .iter()
            .filter(|item| item.kind == CaptureKind::Video)
            .take(6)
            .cloned()
            .collect();
        let mut chosen: Option<PathBuf> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
            ui.label(egui::RichText::new("Add clip:").size(11.5).color(FAINT));
            if videos.is_empty() {
                ui.label(
                    egui::RichText::new("no recordings in the Library yet")
                        .size(11.5)
                        .color(FAINT),
                );
            }
            for item in &videos {
                let label = util::truncate_chars(&item.name(), 20);
                if widgets::chip(ui, &label, false, self.export.is_none()) {
                    chosen = Some(item.path.clone());
                }
            }
            let _ = ctx;
        });
        if let Some(path) = chosen {
            match video::probe_video(&path) {
                Ok(info) => {
                    if let Some(project) = self.project.as_mut() {
                        project.add_clip(Clip::full(info));
                        self.selected_clip = project.clips.len() - 1;
                        self.playhead = project.clip_timeline_start(self.selected_clip);
                    }
                    self.pause_and_seek();
                    events.push(VideoEvent::Notice(
                        ToastKind::Info,
                        format!(
                            "Added {} to the timeline",
                            util::truncate_chars(
                                &util::os_to_string(path.file_name().unwrap_or_default()),
                                40
                            )
                        ),
                    ));
                }
                Err(err) => events.push(VideoEvent::Notice(ToastKind::Error, err)),
            }
        }
    }

    // -------------------------------------------------------------- inspector

    fn show_inspector(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        env: &Environment,
        config: &Config,
        events: &mut Vec<VideoEvent>,
    ) {
        let _ = ctx;
        if self.export.is_some() {
            // Keep progress fresh between polls.
            if let Some(session) = &self.export {
                self.export_progress = session.progress();
            }
        }
        self.inspector_clip_card(ui);
        ui.add_space(10.0);
        self.inspector_frame_card(ui);
        ui.add_space(10.0);
        self.inspector_title_card(ui);
        ui.add_space(10.0);
        self.inspector_audio_card(ui);
        ui.add_space(10.0);
        self.inspector_export_card(ui, env, config, events);
    }

    fn inspector_clip_card(&mut self, ui: &mut Ui) {
        let Some(project) = self.project.as_ref() else {
            return;
        };
        if project.clips.is_empty() {
            return;
        }
        let sel = self.selected_clip.min(project.clips.len() - 1);
        let clip = project.clips[sel].clone();
        let mut start = clip.start;
        let mut end = clip.end;
        let mut changed = false;
        section(
            ui,
            "Selected clip",
            &format!("#{} · {}", sel + 1, util::truncate_chars(&clip.name(), 28)),
            |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Source {} · {}×{} · {} audio · full length {}",
                        video::format_timecode(clip.info.duration),
                        clip.info.width,
                        clip.info.height,
                        clip.info.audio_label(),
                        video::format_timecode(clip.info.duration)
                    ))
                    .size(11.0)
                    .color(FAINT),
                );
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("In").size(12.0).color(MUTED));
                    ui.spacing_mut().slider_width = 190.0;
                    let resp = ui.add(
                        egui::Slider::new(&mut start, 0.0..=(clip.end - 0.05).max(0.0))
                            .step_by(0.05)
                            .fixed_decimals(2)
                            .suffix(" s"),
                    );
                    if resp.changed() {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Out").size(12.0).color(MUTED));
                    ui.spacing_mut().slider_width = 180.0;
                    let resp = ui.add(
                        egui::Slider::new(
                            &mut end,
                            (start + 0.05).min(clip.info.duration)..=clip.info.duration,
                        )
                        .step_by(0.05)
                        .fixed_decimals(2)
                        .suffix(" s"),
                    );
                    if resp.changed() {
                        changed = true;
                    }
                });
                ui.label(
                egui::RichText::new(format!(
                    "Clip length {} · drag the timeline playhead and use Set in / Set out for quick trims.",
                    video::format_timecode(end - start)
                ))
                .size(11.0)
                .color(FAINT),
            );
            },
        );
        if changed {
            if let Some(project) = self.project.as_mut() {
                let _ = project.trim_clip(sel, start, end);
            }
            self.pause_and_seek();
        }
    }

    fn inspector_frame_card(&mut self, ui: &mut Ui) {
        let Some(project) = self.project.as_ref() else {
            return;
        };
        let (out_w, out_h) = project.output_dimensions().unwrap_or((0, 0));
        let selected_preset = project.aspect;
        let crop_tool = self.crop_tool;
        let mut chosen: Option<AspectPreset> = None;
        let mut toggle_crop_tool = false;
        section(
            ui,
            "Frame & canvas",
            &format!("Output {out_w}×{out_h} · {}", project.aspect.label()),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                    for preset in AspectPreset::ALL {
                        if widgets::chip(ui, preset.label(), selected_preset == preset, true) {
                            chosen = Some(preset);
                        }
                    }
                });
                ui.add_space(2.0);
                let label = if crop_tool {
                    "Drag on the preview to crop…"
                } else {
                    "Custom crop on preview"
                };
                if widgets::button_small(
                    ui,
                    label,
                    if crop_tool {
                        ButtonKind::Primary
                    } else {
                        ButtonKind::Secondary
                    },
                    Some(Icon::Crop),
                    true,
                )
                .clicked()
                {
                    toggle_crop_tool = true;
                }
                ui.label(
                egui::RichText::new("Other clips are scaled and letterboxed into the same canvas. Odd crop sizes are rounded to even.")
                    .size(11.0)
                    .color(FAINT),
            );
            },
        );
        if let Some(preset) = chosen {
            if let Some(project) = self.project.as_mut() {
                let _ = project.set_aspect(preset);
            }
            self.crop_tool = false;
            self.crop_drag_start = None;
            self.crop_drag_current = None;
        }
        if toggle_crop_tool {
            self.crop_tool = !self.crop_tool;
            if self.crop_tool {
                self.player.pause();
            }
            self.crop_drag_start = None;
            self.crop_drag_current = None;
        }
    }

    fn inspector_title_card(&mut self, ui: &mut Ui) {
        let Some(project) = self.project.as_ref() else {
            return;
        };
        let mut title = project.title.clone();
        let mut changed = false;
        section(
            ui,
            "Title overlay",
            "A centered caption pill, baked into the MP4 with the embedded font.",
            |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Show title").size(13.0).color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::toggle(ui, &mut title.enabled).changed() {
                            changed = true;
                        }
                    });
                });
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut title.text)
                        .hint_text("e.g. Weekend trip — Day 2")
                        .desired_width(f32::INFINITY)
                        .font(FontId::proportional(13.0))
                        .margin(egui::Margin::symmetric(10, 8)),
                );
                if resp.changed() {
                    changed = true;
                }
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Position").size(11.5).color(MUTED));
                    ui.add_space(4.0);
                    for position in TitlePosition::ALL {
                        if widgets::chip(ui, position.label(), title.position == position, true) {
                            title.position = position;
                            changed = true;
                        }
                    }
                });
                if title.enabled && title.text.trim().is_empty() {
                    ui.label(
                        egui::RichText::new("Type some text to show the title.")
                            .size(11.0)
                            .color(WARNING),
                    );
                }
            },
        );
        if changed {
            if let Some(project) = self.project.as_mut() {
                project.title = title;
            }
        }
    }

    fn inspector_audio_card(&mut self, ui: &mut Ui) {
        let Some(project) = self.project.as_ref() else {
            return;
        };
        let mut keep_audio = !project.mute;
        let mut volume = project.volume;
        let mut changed = false;
        let audio_clips = project.clips.iter().filter(|c| c.info.has_audio).count();
        let total_clips = project.clips.len();
        section(
            ui,
            "Audio",
            &format!("{audio_clips} of {total_clips} clips carry audio · AAC 192 kbps on export"),
            |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Keep source audio").size(13.0).color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::toggle(ui, &mut keep_audio).changed() {
                            changed = true;
                        }
                    });
                });
                ui.add_enabled_ui(keep_audio, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Volume").size(12.0).color(MUTED));
                        ui.spacing_mut().slider_width = 150.0;
                        if ui
                            .add(egui::Slider::new(&mut volume, 0.0..=2.0).fixed_decimals(2))
                            .changed()
                        {
                            changed = true;
                        }
                        ui.label(
                            egui::RichText::new(format!("{:.0}%", volume * 100.0))
                                .size(11.5)
                                .color(TEXT),
                        );
                    });
                });
                ui.label(
                    egui::RichText::new(
                        "Silent clips are padded with silence so the soundtrack stays in sync.",
                    )
                    .size(11.0)
                    .color(FAINT),
                );
            },
        );
        if changed {
            if let Some(project) = self.project.as_mut() {
                project.mute = !keep_audio;
                project.volume = volume.clamp(0.0, 2.0);
            }
        }
    }

    fn inspector_export_card(
        &mut self,
        ui: &mut Ui,
        env: &Environment,
        config: &Config,
        events: &mut Vec<VideoEvent>,
    ) {
        let Some(project) = self.project.as_ref() else {
            return;
        };
        let mut quality = project.quality;
        let mut fps = project.fps;
        let (out_w, out_h) = project.output_dimensions().unwrap_or((0, 0));
        let total = project.total_duration();
        let exporting = self.export.is_some();
        let progress = self.export_progress.clamp(0.0, 1.0);
        let cancel_requested = self.export_cancel_requested;
        let last_export = self.last_export.clone();
        let export_error = self.export_error.clone();
        let out_dir = Config::resolved_dir(&config.output_dir);
        let mut export_clicked = false;
        let mut cancel_clicked = false;
        let mut folder_clicked = false;
        section(
            ui,
            "Export video",
            "H.264 + AAC in an MP4 container, saved to your recordings folder.",
            |ui| {
                ui.label(egui::RichText::new("QUALITY").size(10.5).color(FAINT));
                let q_opts: Vec<(Quality, &str)> = Quality::ALL.iter().map(|q| (*q, q.label())).collect();
                if let Some(q) = widgets::chips(ui, &q_opts, quality) {
                    quality = q;
                }
                ui.label(egui::RichText::new("FRAME RATE").size(10.5).color(FAINT));
                let fps_options = [(24u32, "24 fps"), (30, "30 fps"), (60, "60 fps")];
                let mut ff: Vec<(u32, &str)> = fps_options.to_vec();
                if !ff.iter().any(|(v, _)| *v == fps) {
                    ff.push((fps, "current"));
                }
                if let Some(f) = widgets::chips(ui, &ff, fps) {
                    fps = f;
                }
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new(format!(
                        "{}×{} · {} · {} · {}",
                        out_w,
                        out_h,
                        video::format_timecode(total),
                        if project.any_audio() {
                            "AAC audio"
                        } else {
                            "no audio"
                        },
                        project.aspect.label()
                    ))
                    .size(12.0)
                    .color(TEXT),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "Folder: {}",
                        util::truncate_chars(&out_dir.to_string_lossy(), 38)
                    ))
                    .size(11.0)
                    .color(FAINT),
                );
                ui.add_space(4.0);
                if exporting {
                    widgets::progress_bar(ui, progress, ACCENT, 8.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("Exporting… {:.0}%", progress * 100.0))
                                .size(12.5)
                                .color(TEXT),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::button_small(
                                ui,
                                if cancel_requested {
                                    "Cancelling…"
                                } else {
                                    "Cancel export"
                                },
                                ButtonKind::Danger,
                                Some(Icon::Close),
                                !cancel_requested,
                            )
                            .clicked()
                            {
                                cancel_clicked = true;
                            }
                        });
                    });
                } else {
                    if widgets::button_icon(ui, "Export MP4", ButtonKind::Primary, Icon::Film).clicked() {
                        export_clicked = true;
                    }
                }
                if let Some(error) = &export_error {
                    ui.label(
                        egui::RichText::new(util::truncate_chars(error, 220))
                            .size(11.5)
                            .color(DANGER),
                    );
                }
                if let Some(path) = &last_export {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "Last export: {}",
                            util::truncate_chars(
                                &util::os_to_string(path.file_name().unwrap_or_default()),
                                40
                            )
                        ))
                        .size(11.5)
                        .color(SUCCESS),
                    );
                    if widgets::button_small(
                        ui,
                        "Show in folder",
                        ButtonKind::Secondary,
                        Some(Icon::Folder),
                        true,
                    )
                    .clicked()
                    {
                        folder_clicked = true;
                    }
                }
            },
        );
        if let Some(project) = self.project.as_mut() {
            if !exporting {
                project.quality = quality;
                project.fps = fps;
            }
        }
        if export_clicked {
            self.start_export(config, &env.ffmpeg.program(), events);
        }
        if cancel_clicked {
            if let Some(session) = &self.export {
                session.cancel();
                self.export_cancel_requested = true;
            }
        }
        if folder_clicked && let Some(path) = self.last_export.clone() {
            if let Err(err) = util::reveal_in_file_manager(&path) {
                events.push(VideoEvent::Notice(ToastKind::Error, err));
            }
        }
    }
}

// ------------------------------------------------------------------ helpers

fn fit_rect(container: Rect, aspect: f32, margin: f32) -> Rect {
    let avail_w = (container.width() - margin * 2.0).max(16.0);
    let avail_h = (container.height() - margin * 2.0).max(16.0);
    let aspect = aspect.max(0.05);
    let (w, h) = if avail_w / avail_h > aspect {
        (avail_h * aspect, avail_h)
    } else {
        (avail_w, avail_w / aspect)
    };
    Rect::from_center_size(container.center(), vec2(w, h))
}

fn draw_loading(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::same(4), PANEL_DEEP);
    let center = rect.center();
    for (radius, step) in [(120.0f32, 0.35f32), (86.0, 0.25), (52.0, 0.2)] {
        let r = radius.min(rect.width() * 0.4).min(rect.height() * 0.5);
        painter.circle_filled(center, r, theme::mix(PANEL_DEEP, ACCENT, step * 0.35));
    }
    widgets::draw_icon(
        painter,
        Rect::from_center_size(center, Vec2::splat(34.0)),
        Icon::Play,
        Color32::from_white_alpha(180),
    );
    painter.text(
        pos2(center.x, center.y + 40.0),
        Align2::CENTER_TOP,
        "Loading preview…",
        FontId::proportional(12.0),
        MUTED,
    );
}

fn draw_badge(painter: &egui::Painter, anchor: Pos2, align: Align2, text: &str, color: Color32) {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::proportional(11.0), color);
    let size = galley.size() + vec2(18.0, 10.0);
    let rect = align.anchor_size(anchor, size);
    painter.rect_filled(
        rect,
        CornerRadius::same(8),
        Color32::from_rgba_premultiplied(12, 15, 22, 235),
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, theme::mix(PANEL, color, 0.45)),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + vec2(9.0, 5.0), galley, color);
}

fn draw_title_preview(
    painter: &egui::Painter,
    display: Rect,
    text: &str,
    position: TitlePosition,
    out_w: u32,
    out_h: u32,
) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let scale_y = display.height() / out_h.max(1) as f32;
    let scale_x = display.width() / out_w.max(1) as f32;
    let font_px = (video::title_font_size(out_h) * scale_y).clamp(8.0, 96.0);
    let max_w = display.width() * 0.84;
    let lines = video::wrap_title_lines(text, font_px, max_w);
    let line_h = crate::editor::measure_text("Ag", font_px).1;
    let galleys: Vec<_> = lines
        .iter()
        .map(|line| painter.layout_no_wrap(line.clone(), FontId::proportional(font_px), Color32::WHITE))
        .collect();
    let max_line_w = galleys.iter().map(|g| g.size().x).fold(0.0f32, f32::max);
    let pad_x = font_px * 0.55;
    let pad_y = font_px * 0.34;
    let pill_w = (max_line_w + pad_x * 2.0).min(display.width() * 0.96);
    let pill_h = line_h * lines.len() as f32 + pad_y * 2.0;
    let margin_y = video::TITLE_MARGIN as f32 * scale_y;
    let pill_x = display.center().x - pill_w / 2.0;
    let pill_y = match position {
        TitlePosition::Top => display.top() + margin_y,
        TitlePosition::Center => display.center().y - pill_h / 2.0,
        TitlePosition::Bottom => display.bottom() - margin_y - pill_h,
    };
    let pill = Rect::from_min_size(pos2(pill_x, pill_y), vec2(pill_w, pill_h));
    painter.rect_filled(
        pill,
        CornerRadius::same((font_px * 0.42).clamp(4.0, 26.0) as u8),
        Color32::from_rgba_premultiplied(6, 7, 11, 186),
    );
    let _ = scale_x;
    for (i, galley) in galleys.into_iter().enumerate() {
        let gx = display.center().x - galley.size().x / 2.0;
        let gy = pill_y + pad_y + i as f32 * line_h;
        painter.galley(pos2(gx, gy), galley, Color32::WHITE);
    }
}

fn paint_crop_mask_video(painter: &egui::Painter, full: Rect, crop: Rect) {
    let crop = crop.intersect(full);
    if crop.width() <= 0.0 || crop.height() <= 0.0 {
        return;
    }
    let dim = Color32::from_black_alpha(155);
    painter.rect_filled(
        Rect::from_min_max(full.min, pos2(full.right(), crop.top())),
        CornerRadius::ZERO,
        dim,
    );
    painter.rect_filled(
        Rect::from_min_max(pos2(full.left(), crop.bottom()), full.max),
        CornerRadius::ZERO,
        dim,
    );
    painter.rect_filled(
        Rect::from_min_max(pos2(full.left(), crop.top()), pos2(crop.left(), crop.bottom())),
        CornerRadius::ZERO,
        dim,
    );
    painter.rect_filled(
        Rect::from_min_max(pos2(crop.right(), crop.top()), pos2(full.right(), crop.bottom())),
        CornerRadius::ZERO,
        dim,
    );
    let guide = Stroke::new(1.0_f32, Color32::from_white_alpha(75));
    for i in 1..3 {
        let x = crop.left() + crop.width() * i as f32 / 3.0;
        let y = crop.top() + crop.height() * i as f32 / 3.0;
        painter.line_segment([pos2(x, crop.top()), pos2(x, crop.bottom())], guide);
        painter.line_segment([pos2(crop.left(), y), pos2(crop.right(), y)], guide);
    }
}

fn nice_time_step(target: f64) -> f64 {
    let steps = [
        0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0,
    ];
    for step in steps {
        if step >= target {
            return step;
        }
    }
    600.0
}

fn section(ui: &mut Ui, title: &str, subtitle: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(egui::RichText::new(title).size(14.5).color(TEXT));
            ui.label(egui::RichText::new(subtitle).size(11.0).color(FAINT));
            ui.add_space(2.0);
            add(ui);
        });
}
