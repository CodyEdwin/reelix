//! Reelix desktop application shell: navigation, job orchestration, global
//! overlays (countdown, toasts) and page dispatch.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, Context, CornerRadius, CursorIcon, FontId, Frame, Id, Key, Layout, Margin,
    Modal, Order, Rect, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2,
};

use crate::config::{Config, ScreenshotFormat};
use crate::environment::{Environment, RecordingBackend};
use crate::geometry::Rect as ScreenRect;
use crate::picker::{self, PickerMode};
use crate::record::{
    FfmpegPlan, RecordRequest, RecorderState, RecordingSession, RecordingStatus, RecordingSummary,
    WebcamOverlay, build_plan,
};
use crate::screenshot;
use crate::util;

use super::doctor::{DoctorEvent, DoctorState};
use super::editor::{EditorEvent, EditorState};
use super::library::{LibraryEvent, LibraryState, show_library};
use super::settings::{SettingsEvent, SettingsState};
use super::studio::{self, StudioEvent, StudioSource, StudioState, StudioView};
use super::theme::{self, Page, ToastKind};
use super::video::{VideoEvent, VideoState};
use super::widgets::{self, ButtonKind, Icon};

const TOAST_LIFETIME: Duration = Duration::from_millis(4400);

struct Toast {
    kind: ToastKind,
    message: String,
    created: Instant,
}

struct CountdownState {
    request: RecordRequest,
    plan: FfmpegPlan,
    started: Instant,
    secs: u8,
}

struct ActiveRecording {
    session: RecordingSession,
}

struct ShotOutcome {
    path: PathBuf,
    width: u32,
    height: u32,
    format: ScreenshotFormat,
    copied: bool,
    copy_error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerPurpose {
    SetRegion,
    SetWindow,
    RegionRecord,
    RegionScreenshot,
    WindowRecord,
    WindowScreenshot,
}

impl PickerPurpose {
    fn mode(self) -> PickerMode {
        match self {
            PickerPurpose::SetRegion | PickerPurpose::RegionRecord | PickerPurpose::RegionScreenshot => {
                PickerMode::Region
            }
            PickerPurpose::SetWindow | PickerPurpose::WindowRecord | PickerPurpose::WindowScreenshot => {
                PickerMode::Window
            }
        }
    }
}

enum JobResult {
    Picked {
        purpose: PickerPurpose,
        result: Result<Option<ScreenRect>, String>,
    },
    ShotDone {
        result: Result<ShotOutcome, String>,
        open_editor: bool,
    },
    RecordStopped(Result<RecordingSummary, String>),
}

pub struct ReelixApp {
    page: Page,
    env: Environment,
    config: Config,
    studio: StudioState,
    video: VideoState,
    editor: EditorState,
    library: LibraryState,
    settings: SettingsState,
    doctor: DoctorState,
    toasts: Vec<Toast>,
    job_tx: Sender<JobResult>,
    job_rx: Receiver<JobResult>,
    picker_pending: Option<PickerPurpose>,
    shot_pending: bool,
    countdown: Option<CountdownState>,
    recorder: Option<ActiveRecording>,
    finishing: bool,
    finishing_status: Option<RecordingStatus>,
}

impl ReelixApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply_theme(&cc.egui_ctx);
        let (config, config_warning) = Config::load_or_default();
        let env = Environment::detect();
        let mut library = LibraryState::new();
        library.refresh(&config);
        let (job_tx, job_rx) = mpsc::channel();
        let mut app = Self {
            page: Page::Studio,
            env,
            config,
            studio: StudioState::default(),
            video: VideoState::new(),
            editor: EditorState::new(),
            library,
            settings: SettingsState::default(),
            doctor: DoctorState::default(),
            toasts: Vec::new(),
            job_tx,
            job_rx,
            picker_pending: None,
            shot_pending: false,
            countdown: None,
            recorder: None,
            finishing: false,
            finishing_status: None,
        };
        if let Some(warning) = config_warning {
            app.toast(ToastKind::Error, warning);
        }
        let backend = app.env.recording_backend();
        if backend == RecordingBackend::Unsupported {
            app.toast(
                ToastKind::Error,
                "No recording backend found — open Doctor for details and fixes.".to_string(),
            );
        }
        app
    }

    fn toast(&mut self, kind: ToastKind, message: impl Into<String>) {
        let message = message.into();
        if self.toasts.iter().any(|t| {
            t.message == message && t.kind == kind && t.created.elapsed() < Duration::from_millis(900)
        }) {
            return;
        }
        self.toasts.push(Toast {
            kind,
            message,
            created: Instant::now(),
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn goto_page(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        if self.page == Page::Video {
            // Never keep decoding frames for a page the user left.
            self.video.pause();
        }
        self.page = page;
        match page {
            Page::Settings => self.settings.sync(&self.config),
            Page::Library => self.library.mark_stale(),
            Page::Doctor => self.doctor.invalidate(),
            _ => {}
        }
    }

    fn handle_video_event(&mut self, event: VideoEvent) {
        match event {
            VideoEvent::Notice(kind, message) => self.toast(kind, message),
            VideoEvent::Exported(path) => {
                self.library.invalidate(&path, &self.config);
            }
            VideoEvent::OpenStudio => self.goto_page(Page::Studio),
            VideoEvent::OpenLibrary => self.goto_page(Page::Library),
            VideoEvent::OpenVideo(path) => {
                match self
                    .video
                    .open_path(&path, &self.env.ffmpeg.program(), &self.config)
                {
                    Ok(()) => {}
                    Err(err) => self.toast(ToastKind::Error, err),
                }
            }
        }
    }

    fn live_status(&self) -> Option<RecordingStatus> {
        if let Some(recording) = &self.recorder {
            Some(recording.session.status())
        } else if self.finishing {
            self.finishing_status.clone()
        } else {
            None
        }
    }

    // ---------------------------------------------------------------- jobs

    fn poll_jobs(&mut self, ctx: &Context) {
        while let Ok(job) = self.job_rx.try_recv() {
            match job {
                JobResult::Picked { purpose, result } => self.handle_picked(purpose, result, ctx),
                JobResult::ShotDone { result, open_editor } => self.finish_shot(result, open_editor, ctx),
                JobResult::RecordStopped(result) => {
                    self.finishing = false;
                    self.finishing_status = None;
                    self.finish_recording(result);
                }
            }
        }
    }

    fn poll_recording(&mut self) {
        let Some(recording) = &self.recorder else { return };
        let status = recording.session.status();
        if matches!(status.state, RecorderState::Failed | RecorderState::Finished) {
            let recording = self.recorder.take().expect("recording exists");
            let result = recording.session.wait();
            self.finish_recording(result);
        }
    }

    fn start_picker(&mut self, purpose: PickerPurpose, ctx: &Context) {
        if self.picker_pending.is_some() {
            return;
        }
        self.picker_pending = Some(purpose);
        let env = self.env.clone();
        let tx = self.job_tx.clone();
        thread::spawn(move || {
            let result = picker::select(&env, purpose.mode());
            let _ = tx.send(JobResult::Picked { purpose, result });
        });
        ctx.request_repaint();
    }

    fn handle_picked(
        &mut self,
        purpose: PickerPurpose,
        result: Result<Option<ScreenRect>, String>,
        ctx: &Context,
    ) {
        self.picker_pending = None;
        match result {
            Err(err) => self.toast(ToastKind::Error, err),
            Ok(None) => self.toast(ToastKind::Info, "Selection cancelled".to_string()),
            Ok(Some(rect)) => {
                let bounds = self.env.virtual_bounds();
                let rect = match crate::cli::validate_region(rect, bounds) {
                    Ok(rect) => rect,
                    Err(err) => {
                        self.toast(ToastKind::Error, err);
                        return;
                    }
                };
                self.studio.source = match purpose {
                    PickerPurpose::SetRegion
                    | PickerPurpose::RegionRecord
                    | PickerPurpose::RegionScreenshot => StudioSource::Region(Some(rect)),
                    PickerPurpose::SetWindow
                    | PickerPurpose::WindowRecord
                    | PickerPurpose::WindowScreenshot => StudioSource::Window(Some(rect)),
                };
                match purpose {
                    PickerPurpose::SetRegion | PickerPurpose::SetWindow => {}
                    PickerPurpose::RegionRecord | PickerPurpose::WindowRecord => self.begin_record_flow(ctx),
                    PickerPurpose::RegionScreenshot | PickerPurpose::WindowScreenshot => {
                        self.launch_screenshot_job(Some(rect), self.config.auto_open_editor)
                    }
                }
            }
        }
    }

    fn finish_shot(&mut self, result: Result<ShotOutcome, String>, open_editor: bool, ctx: &Context) {
        self.shot_pending = false;
        match result {
            Err(err) => self.toast(ToastKind::Error, format!("Screenshot failed: {err}")),
            Ok(outcome) => {
                let mut message = format!(
                    "Screenshot saved · {}×{} {}",
                    outcome.width,
                    outcome.height,
                    outcome.format.label()
                );
                if outcome.copied {
                    message.push_str(" · copied to clipboard");
                }
                self.toast(ToastKind::Success, message);
                if let Some(err) = outcome.copy_error {
                    self.toast(ToastKind::Error, err);
                }
                self.library.invalidate(&outcome.path, &self.config);
                if open_editor {
                    match self.editor.open_path(ctx, &outcome.path, &self.config) {
                        Ok(()) => {
                            self.page = Page::Editor;
                        }
                        Err(err) => self.toast(ToastKind::Error, err),
                    }
                }
            }
        }
    }

    fn handle_studio_event(&mut self, event: StudioEvent, ctx: &Context) {
        match event {
            StudioEvent::StartRecording => self.begin_record_flow(ctx),
            StudioEvent::PauseRecording => {
                if let Some(recording) = &self.recorder
                    && !recording.session.pause()
                {
                    self.toast(ToastKind::Error, "Could not pause the recording".to_string());
                }
            }
            StudioEvent::ResumeRecording => {
                if let Some(recording) = &self.recorder
                    && !recording.session.resume()
                {
                    self.toast(ToastKind::Error, "Could not resume the recording".to_string());
                }
            }
            StudioEvent::StopRecording => self.stop_recording_async(),
            StudioEvent::TakeScreenshot => self.begin_screenshot_flow(ctx),
            StudioEvent::PickRegion => self.start_picker(PickerPurpose::SetRegion, ctx),
            StudioEvent::PickWindow => self.start_picker(PickerPurpose::SetWindow, ctx),
            StudioEvent::OpenSettings => self.goto_page(Page::Settings),
            StudioEvent::OpenLibrary => self.goto_page(Page::Library),
            StudioEvent::OpenCapture(path) => self.open_capture_path(&path, ctx),
        }
    }

    fn handle_editor_event(&mut self, event: EditorEvent, _ctx: &Context) {
        match event {
            EditorEvent::Notice(kind, message) => self.toast(kind, message),
            EditorEvent::Saved(path) => {
                self.library.invalidate(&path, &self.config);
            }
            EditorEvent::CaptureScreenshot => self.launch_screenshot_job(None, true),
            EditorEvent::OpenLibrary => self.goto_page(Page::Library),
        }
    }

    fn handle_library_event(&mut self, event: LibraryEvent, ctx: &Context) {
        match event {
            LibraryEvent::OpenScreenshot(path) => self.open_capture_path(&path, ctx),
            LibraryEvent::OpenVideo(path) => self.open_capture_path(&path, ctx),
            LibraryEvent::OpenStudio => self.goto_page(Page::Studio),
            LibraryEvent::Notice(kind, message) => self.toast(kind, message),
        }
    }

    fn handle_settings_event(&mut self, event: SettingsEvent) {
        match event {
            SettingsEvent::Saved(config) => {
                self.config = config;
                self.doctor.invalidate();
                self.library.mark_stale();
                self.toast(ToastKind::Success, "Settings saved".to_string());
            }
            SettingsEvent::Notice(kind, message) => self.toast(kind, message),
        }
    }

    fn handle_doctor_event(&mut self, event: DoctorEvent) {
        match event {
            DoctorEvent::Refresh => {
                self.env = Environment::detect();
                self.doctor.refresh(&self.env, &self.config);
                self.toast(ToastKind::Info, "Diagnostics refreshed".to_string());
            }
            DoctorEvent::OpenSettings => self.goto_page(Page::Settings),
        }
    }

    fn open_capture_path(&mut self, path: &std::path::Path, ctx: &Context) {
        let is_video = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "mkv" | "webm"))
            .unwrap_or(false);
        if is_video {
            match self
                .video
                .open_path(path, &self.env.ffmpeg.program(), &self.config)
            {
                Ok(()) => {
                    self.goto_page(Page::Video);
                    ctx.request_repaint();
                }
                Err(err) => self.toast(ToastKind::Error, err),
            }
            return;
        }
        match self.editor.open_path(ctx, path, &self.config) {
            Ok(()) => {
                self.page = Page::Editor;
                self.toast(
                    ToastKind::Info,
                    format!(
                        "Opened {}",
                        path.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    ),
                );
            }
            Err(err) => self.toast(ToastKind::Error, err),
        }
    }

    // ----------------------------------------------------------- screenshots

    fn begin_screenshot_flow(&mut self, ctx: &Context) {
        if self.shot_pending || self.picker_pending.is_some() {
            return;
        }
        let region = match &self.studio.source {
            StudioSource::Display(idx) => Some(
                self.env
                    .monitors
                    .get(*idx)
                    .map(|m| m.rect)
                    .unwrap_or_else(|| self.env.virtual_bounds()),
            ),
            StudioSource::Region(Some(rect)) | StudioSource::Window(Some(rect)) => Some(*rect),
            StudioSource::Region(None) => {
                self.start_picker(PickerPurpose::RegionScreenshot, ctx);
                return;
            }
            StudioSource::Window(None) => {
                self.start_picker(PickerPurpose::WindowScreenshot, ctx);
                return;
            }
        };
        self.launch_screenshot_job(region, self.config.auto_open_editor);
    }

    fn launch_screenshot_job(&mut self, region: Option<ScreenRect>, open_editor: bool) {
        if self.shot_pending {
            return;
        }
        self.shot_pending = true;
        let env = self.env.clone();
        let config = self.config.clone();
        let tx = self.job_tx.clone();
        thread::spawn(move || {
            let result = (|| -> Result<ShotOutcome, String> {
                let capture = screenshot::capture(&env, region)?;
                let format = config.screenshot_format;
                let dir = Config::resolved_dir(&config.screenshot_dir);
                let path = util::default_capture_path(&dir, format.extension())?;
                screenshot::save_image(&capture.image, &path, format, config.jpeg_quality)?;
                let mut copied = false;
                let mut copy_error = None;
                if config.copy_screenshot_to_clipboard {
                    match screenshot::copy_to_clipboard(&capture.image) {
                        Ok(()) => copied = true,
                        Err(err) => copy_error = Some(err),
                    }
                }
                Ok(ShotOutcome {
                    path,
                    width: capture.image.width(),
                    height: capture.image.height(),
                    format,
                    copied,
                    copy_error,
                })
            })();
            let _ = tx.send(JobResult::ShotDone { result, open_editor });
        });
    }

    // ------------------------------------------------------------- recording

    fn begin_record_flow(&mut self, ctx: &Context) {
        if self.recorder.is_some() || self.finishing || self.countdown.is_some() {
            return;
        }
        if !matches!(self.env.recording_backend(), RecordingBackend::X11Ffmpeg) {
            self.toast(
                ToastKind::Error,
                "Studio recording needs an X11 session with FFmpeg x11grab — see Doctor.".to_string(),
            );
            return;
        }
        let region = match &self.studio.source {
            StudioSource::Display(idx) => self
                .env
                .monitors
                .get(*idx)
                .map(|m| m.rect)
                .unwrap_or_else(|| self.env.virtual_bounds()),
            StudioSource::Region(Some(rect)) | StudioSource::Window(Some(rect)) => *rect,
            StudioSource::Region(None) => {
                self.start_picker(PickerPurpose::RegionRecord, ctx);
                return;
            }
            StudioSource::Window(None) => {
                self.start_picker(PickerPurpose::WindowRecord, ctx);
                return;
            }
        };
        match self.build_studio_recording(region) {
            Err(err) => self.toast(ToastKind::Error, err),
            Ok((request, plan)) => {
                let countdown = self.config.countdown_secs.min(10);
                if countdown > 0 {
                    self.countdown = Some(CountdownState {
                        request,
                        plan,
                        started: Instant::now(),
                        secs: countdown,
                    });
                } else if let Err(err) = self.begin_recording_session(request, plan) {
                    self.toast(ToastKind::Error, format!("Recording failed to start: {err}"));
                }
            }
        }
    }

    fn build_studio_recording(&self, region: ScreenRect) -> Result<(RecordRequest, FfmpegPlan), String> {
        let display = self
            .env
            .session
            .display
            .clone()
            .ok_or_else(|| "DISPLAY is not set — X11 recording needs a display".to_string())?;
        let container = self.config.container;
        let dir = Config::resolved_dir(&self.config.output_dir);
        let output = util::default_capture_path(&dir, container.extension())?;
        let mut request = RecordRequest::new(output, display, region);
        request.fps = self.config.fps;
        request.quality = self.config.quality;
        request.container = container;
        request.video_codec = self.config.video_codec;
        request.encoder = self.config.encoder;
        request.capture_cursor = self.config.capture_cursor;
        request.duration = None;
        if self.config.record_system_audio {
            request.system_audio = self
                .env
                .audio
                .select_monitor(self.config.system_audio_source.as_deref())
                .map(|s| s.name.clone());
        }
        if self.config.record_microphone {
            request.microphone = self
                .env
                .audio
                .select_microphone(self.config.microphone_source.as_deref())
                .map(|s| s.name.clone());
        }
        if self.config.webcam_enabled {
            let device = self
                .config
                .webcam_device
                .clone()
                .or_else(|| self.env.webcams.first().map(|w| w.device.clone()))
                .ok_or_else(|| "Webcam overlay is enabled, but no camera was found. Connect a camera or disable the overlay.".to_string())?;
            request.webcam = Some(WebcamOverlay::new(
                device,
                self.config.webcam_position,
                self.config.webcam_width,
            ));
        }
        if let Some(node) = self.env.render_nodes.first() {
            request.vaapi_device = node.clone();
        }
        let plan = build_plan(&request, &self.env.ffmpeg.program()).map_err(|e| e.to_string())?;
        Ok((request, plan))
    }

    fn begin_recording_session(&mut self, request: RecordRequest, plan: FfmpegPlan) -> Result<(), String> {
        let session = RecordingSession::start(plan, &request)?;
        self.recorder = Some(ActiveRecording { session });
        Ok(())
    }

    fn stop_recording_async(&mut self) {
        let Some(recording) = self.recorder.take() else {
            return;
        };
        self.finishing_status = Some(recording.session.status());
        self.finishing = true;
        let tx = self.job_tx.clone();
        thread::spawn(move || {
            let result = recording.session.stop();
            let _ = tx.send(JobResult::RecordStopped(result));
        });
    }

    fn finish_recording(&mut self, result: Result<RecordingSummary, String>) {
        match result {
            Ok(summary) => {
                self.toast(
                    ToastKind::Success,
                    format!(
                        "Recording saved · {} · {} · {} segment(s)",
                        util::human_duration(summary.duration),
                        util::human_bytes(summary.size),
                        summary.segments
                    ),
                );
                self.library.invalidate(&summary.output, &self.config);
            }
            Err(err) => self.toast(ToastKind::Error, format!("Recording failed: {err}")),
        }
    }

    // ------------------------------------------------------------------- UI

    fn show_page(&mut self, ui: &mut Ui, ctx: &Context) {
        match self.page {
            Page::Studio => {
                let before = self.config.clone();
                let events = {
                    let live = self.live_status();
                    let view = StudioView {
                        env: &self.env,
                        config: &mut self.config,
                        library: &mut self.library,
                        recording: live.as_ref(),
                        finishing: self.finishing,
                        picker_pending: self.picker_pending.is_some(),
                        shot_pending: self.shot_pending,
                        busy: self.countdown.is_some(),
                    };
                    studio::show_studio(ui, ctx, &mut self.studio, view)
                };
                if self.config != before {
                    self.config.sanitize();
                    if self.config.encoder == crate::config::Encoder::Vaapi
                        && self.config.quality == crate::config::Quality::Lossless
                    {
                        self.config.encoder = crate::config::Encoder::Auto;
                    }
                    if let Err(err) = self.config.save() {
                        self.toast(ToastKind::Error, format!("Could not save settings: {err}"));
                    }
                    self.doctor.invalidate();
                }
                for event in events {
                    self.handle_studio_event(event, ctx);
                }
            }
            Page::Video => {
                let events = self
                    .video
                    .show(ui, ctx, &self.env, &self.config, &mut self.library);
                for event in events {
                    self.handle_video_event(event);
                }
            }
            Page::Editor => {
                let events = self.editor.show(ui, ctx, &self.config);
                for event in events {
                    self.handle_editor_event(event, ctx);
                }
            }
            Page::Library => {
                let events = show_library(ui, ctx, &mut self.library, &self.config);
                for event in events {
                    self.handle_library_event(event, ctx);
                }
            }
            Page::Settings => {
                let path_display = util::config_path().display().to_string();
                let events = self
                    .settings
                    .show(ui, ctx, &self.config, &self.env, &path_display);
                for event in events {
                    self.handle_settings_event(event);
                }
            }
            Page::Doctor => {
                let events = self.doctor.show(ui, ctx, &self.env, &self.config);
                for event in events {
                    self.handle_doctor_event(event);
                }
            }
        }
    }

    fn show_sidebar(&mut self, ctx: &Context) {
        let mut goto: Option<Page> = None;
        let recording_active = self.recorder.is_some() || self.countdown.is_some();
        let editor_dirty = self.editor.is_dirty();
        let doctor_bad = self.doctor.report.as_ref().is_some_and(|r| !r.ok());
        egui::SidePanel::left("reelix-sidebar")
            .exact_width(228.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(theme::SIDEBAR)
                    .inner_margin(Margin::symmetric(14, 16)),
            )
            .show(ctx, |ui| {
                ui.set_width(ui.available_width());
                // Brand.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                    widgets::draw_logo(ui.painter(), rect);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new("Reelix").size(20.0).color(theme::TEXT));
                        ui.label(RichText::new("Capture Studio").size(11.0).color(theme::FAINT));
                    });
                });
                ui.add_space(22.0);

                nav_section(ui, "WORKSPACE");
                if nav_item(
                    ui,
                    Icon::Studio,
                    "Studio",
                    self.page == Page::Studio,
                    None,
                    recording_active.then_some(theme::RECORD),
                )
                .clicked()
                {
                    goto = Some(Page::Studio);
                }
                let video_busy = self.video.is_busy();
                if nav_item(
                    ui,
                    Icon::Film,
                    "Video",
                    self.page == Page::Video,
                    None,
                    (video_busy && self.page != Page::Video).then_some(theme::TEAL),
                )
                .clicked()
                {
                    goto = Some(Page::Video);
                }
                if nav_item(
                    ui,
                    Icon::Editor,
                    "Editor",
                    self.page == Page::Editor,
                    None,
                    (editor_dirty && self.page != Page::Editor).then_some(theme::WARNING),
                )
                .clicked()
                {
                    goto = Some(Page::Editor);
                }
                let count_badge = if self.library.items.is_empty() {
                    None
                } else {
                    Some(self.library.items.len().to_string())
                };
                if nav_item(
                    ui,
                    Icon::Library,
                    "Library",
                    self.page == Page::Library,
                    count_badge,
                    None,
                )
                .clicked()
                {
                    goto = Some(Page::Library);
                }
                ui.add_space(14.0);
                nav_section(ui, "SYSTEM");
                if nav_item(
                    ui,
                    Icon::Settings,
                    "Settings",
                    self.page == Page::Settings,
                    None,
                    None,
                )
                .clicked()
                {
                    goto = Some(Page::Settings);
                }
                if nav_item(
                    ui,
                    Icon::Doctor,
                    "Doctor",
                    self.page == Page::Doctor,
                    None,
                    doctor_bad.then_some(theme::DANGER),
                )
                .clicked()
                {
                    goto = Some(Page::Doctor);
                }

                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("Reelix {} · native Rust", crate::VERSION))
                            .size(10.5)
                            .color(theme::FAINT),
                    );
                    ui.add_space(8.0);
                    let (dot, title, subtitle) = if recording_active {
                        (
                            theme::RECORD,
                            "Recording in progress".to_string(),
                            "Studio is capturing right now".to_string(),
                        )
                    } else if matches!(self.env.recording_backend(), RecordingBackend::X11Ffmpeg) {
                        (
                            theme::SUCCESS,
                            "Capture engine ready".to_string(),
                            format!(
                                "{} · FFmpeg {}",
                                self.env.session.session_type.label(),
                                self.env.ffmpeg.version.as_deref().unwrap_or("?")
                            ),
                        )
                    } else if self.doctor.report.as_ref().is_some_and(|r| r.ok()) {
                        (
                            theme::SUCCESS,
                            "Capture helpers ready".to_string(),
                            self.env.recording_backend().label().to_string(),
                        )
                    } else {
                        (
                            theme::WARNING,
                            "Check capture setup".to_string(),
                            "Open Doctor for diagnostics".to_string(),
                        )
                    };
                    Frame::new()
                        .fill(theme::PANEL_DEEP)
                        .stroke(Stroke::new(1.0_f32, theme::BORDER_SOFT))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(vec2(10.0, 34.0), Sense::hover());
                                ui.painter().circle_filled(rect.center(), 4.0, dot);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.label(RichText::new(title).size(12.0).color(theme::TEXT));
                                    ui.label(RichText::new(subtitle).size(10.0).color(theme::FAINT));
                                });
                            });
                        });
                    ui.add_space(6.0);
                });
            });
        if let Some(page) = goto {
            self.goto_page(page);
        }
    }

    fn header_pills(&self) -> Vec<(String, Color32, Color32)> {
        let mut pills = Vec::new();
        if let Some(countdown) = &self.countdown {
            let remaining = ((countdown.secs as f32) - countdown.started.elapsed().as_secs_f32())
                .ceil()
                .max(0.0) as u32;
            pills.push((
                format!("● Countdown · {remaining}s"),
                theme::WARNING,
                theme::WARNING_SOFT,
            ));
        } else if let Some(status) = self.live_status() {
            if self.finishing || status.state == RecorderState::Finalizing {
                pills.push((
                    "● Finishing recording".to_string(),
                    theme::MUTED,
                    theme::PANEL_ALT,
                ));
            } else if status.state == RecorderState::Paused {
                pills.push((
                    format!("● Paused · {}", util::human_clock(status.elapsed.as_secs_f64())),
                    theme::WARNING,
                    theme::WARNING_SOFT,
                ));
            } else {
                pills.push((
                    format!("● REC · {}", util::human_clock(status.elapsed.as_secs_f64())),
                    theme::RECORD,
                    theme::DANGER_SOFT,
                ));
            }
        } else if self.picker_pending.is_some() {
            pills.push(("● Selecting…".to_string(), theme::INFO, theme::INFO_SOFT));
        } else if self.shot_pending {
            pills.push(("● Capturing…".to_string(), theme::INFO, theme::INFO_SOFT));
        } else if let Some(progress) = self.video.export_progress() {
            pills.push((
                format!("● Exporting video · {:.0}%", progress * 100.0),
                theme::INFO,
                theme::INFO_SOFT,
            ));
        } else {
            let (label, fg, bg) = if self.doctor.report.as_ref().is_some_and(|r| !r.ok()) {
                ("● Needs attention", theme::WARNING, theme::WARNING_SOFT)
            } else {
                ("● Ready", theme::SUCCESS, theme::SUCCESS_SOFT)
            };
            pills.push((label.to_string(), fg, bg));
        }
        let bounds = self.env.virtual_bounds();
        pills.push((
            format!(
                "{} · {}×{}",
                self.env.session.session_type.label(),
                bounds.width,
                bounds.height
            ),
            theme::MUTED,
            theme::PANEL_ALT,
        ));
        if let Some(version) = &self.env.ffmpeg.version {
            pills.push((format!("FFmpeg {version}"), theme::MUTED, theme::PANEL_ALT));
        } else {
            pills.push(("FFmpeg missing".to_string(), theme::DANGER, theme::DANGER_SOFT));
        }
        pills
    }

    fn show_header(&self, ctx: &Context) {
        egui::TopBottomPanel::top("reelix-header")
            .exact_height(76.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(theme::BG)
                    .inner_margin(Margin::symmetric(24, 11)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new(self.page.title()).size(23.0).color(theme::TEXT));
                        ui.label(RichText::new(self.page.subtitle()).size(12.5).color(theme::MUTED));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for (text, fg, bg) in self.header_pills() {
                            widgets::pill(ui, &text, fg, bg);
                        }
                    });
                });
            });
    }

    fn show_countdown(&mut self, ctx: &Context) {
        let Some(countdown) = &self.countdown else { return };
        let elapsed = countdown.started.elapsed().as_secs_f32();
        let total = countdown.secs.max(1) as f32;
        if elapsed >= total {
            let countdown = self.countdown.take().expect("countdown exists");
            if let Err(err) = self.begin_recording_session(countdown.request, countdown.plan) {
                self.toast(ToastKind::Error, format!("Recording failed to start: {err}"));
            }
            return;
        }
        let remaining = (total - elapsed).ceil().max(1.0) as u32;
        let fraction = (elapsed / total).clamp(0.0, 1.0);
        let mut cancel = false;
        let modal = Modal::new(Id::new("reelix-countdown"))
            .backdrop_color(Color32::from_black_alpha(170))
            .frame(
                Frame::new()
                    .fill(theme::PANEL)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER))
                    .corner_radius(CornerRadius::same(22))
                    .inner_margin(Margin::same(28)),
            );
        let response = modal.show(ctx, |ui| {
            ui.set_width(340.0);
            ui.vertical_centered(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(58.0, 58.0), Sense::hover());
                ui.painter()
                    .circle_filled(rect.center(), 28.0, theme::DANGER_SOFT);
                ui.painter().circle_filled(rect.center(), 11.0, theme::RECORD);
                ui.add_space(4.0);
                ui.label(
                    RichText::new("RECORDING STARTS IN")
                        .size(11.0)
                        .color(theme::ACCENT),
                );
                ui.label(
                    RichText::new(remaining.to_string())
                        .font(FontId::monospace(78.0))
                        .color(theme::TEXT),
                );
                ui.label(
                    RichText::new("Switch to the window or screen you want to capture.")
                        .size(12.5)
                        .color(theme::MUTED),
                );
                ui.add_space(12.0);
                widgets::progress_bar(ui, fraction, theme::ACCENT, 6.0);
                ui.add_space(14.0);
                if widgets::button_icon(ui, "Cancel", ButtonKind::Secondary, Icon::Close).clicked() {
                    cancel = true;
                }
            });
        });
        if cancel || ctx.input(|i| i.key_pressed(Key::Escape)) || response.should_close() {
            self.countdown = None;
            self.toast(ToastKind::Info, "Recording cancelled".to_string());
        }
    }

    fn show_toasts(&mut self, ctx: &Context) {
        self.toasts.retain(|t| t.created.elapsed() < TOAST_LIFETIME);
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(Id::new("reelix-toasts"))
            .order(Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -16.0))
            .interactable(false)
            .show(ctx, |ui| {
                ui.with_layout(Layout::bottom_up(Align::RIGHT), |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for toast in self.toasts.iter().rev() {
                        let (fg, icon) = match toast.kind {
                            ToastKind::Success => (theme::SUCCESS, Icon::Check),
                            ToastKind::Error => (theme::DANGER, Icon::Alert),
                            ToastKind::Info => (theme::INFO, Icon::Sparkle),
                        };
                        Frame::new()
                            .fill(theme::PANEL)
                            .stroke(Stroke::new(1.0_f32, theme::BORDER))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_max_width(380.0);
                                ui.horizontal(|ui| {
                                    let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(7),
                                        match toast.kind {
                                            ToastKind::Success => theme::SUCCESS_SOFT,
                                            ToastKind::Error => theme::DANGER_SOFT,
                                            ToastKind::Info => theme::INFO_SOFT,
                                        },
                                    );
                                    widgets::draw_icon(
                                        ui.painter(),
                                        Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
                                        icon,
                                        fg,
                                    );
                                    ui.add_space(2.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&toast.message).size(12.5).color(theme::TEXT),
                                        )
                                        .wrap(),
                                    );
                                });
                            });
                    }
                });
            });
    }
}

impl eframe::App for ReelixApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll_jobs(ctx);
        self.poll_recording();
        for event in self.video.poll_export() {
            self.handle_video_event(event);
        }

        self.show_sidebar(ctx);
        self.show_header(ctx);
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::BG)
                    .inner_margin(Margin::symmetric(22, 10)),
            )
            .show(ctx, |ui| {
                theme::paint_backdrop(ui);
                self.show_page(ui, ctx);
            });

        self.show_countdown(ctx);
        self.show_toasts(ctx);

        let busy = self.recorder.is_some()
            || self.finishing
            || self.countdown.is_some()
            || self.picker_pending.is_some()
            || self.shot_pending
            || self.video.is_busy()
            || !self.toasts.is_empty();
        ctx.request_repaint_after(if busy {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(350)
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Dropping the session asks FFmpeg to finalize and joins the worker.
        self.video.pause();
        self.recorder.take();
    }
}

fn nav_section(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(text).size(10.0).color(theme::FAINT));
    });
    ui.add_space(2.0);
}

fn nav_item(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    selected: bool,
    badge: Option<String>,
    dot: Option<Color32>,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let hovered = response.hovered();
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, CornerRadius::same(11), theme::PANEL_ALT);
            let bar = Rect::from_min_size(pos2(rect.left() + 2.0, rect.center().y - 9.0), vec2(3.0, 18.0));
            painter.rect_filled(bar, CornerRadius::same(2), theme::ACCENT);
        } else if hovered {
            painter.rect_filled(rect, CornerRadius::same(11), theme::PANEL_DEEP);
        }
        let fg = if selected || hovered {
            theme::TEXT
        } else {
            theme::MUTED
        };
        let icon_color = if selected { theme::ACCENT } else { fg };
        let ir = Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), Vec2::splat(18.0));
        widgets::draw_icon(painter, ir, icon, icon_color);
        painter.text(
            pos2(rect.left() + 43.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.5),
            fg,
        );
        if let Some(text) = badge {
            let galley = painter.layout_no_wrap(text, FontId::proportional(11.0), theme::MUTED);
            let bw = (galley.size().x + 14.0).max(24.0);
            let badge_rect = Rect::from_center_size(
                pos2(rect.right() - bw / 2.0 - 8.0, rect.center().y),
                vec2(bw, 20.0),
            );
            painter.rect_filled(badge_rect, CornerRadius::same(7), theme::PANEL_DEEP);
            painter.galley(
                pos2(
                    badge_rect.center().x - galley.size().x / 2.0,
                    badge_rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                theme::MUTED,
            );
        }
        if let Some(color) = dot {
            painter.circle_filled(pos2(rect.right() - 18.0, rect.center().y), 3.5, color);
        }
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Launch the Reelix desktop studio on the current display.
pub fn run_gui() -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Reelix — Capture Studio")
            .with_inner_size([1360.0, 840.0])
            .with_min_inner_size([1120.0, 700.0])
            .with_app_id("reelix")
            .with_icon(std::sync::Arc::new(crate::icon::app_icon(128))),
        ..Default::default()
    };
    eframe::run_native("Reelix", options, Box::new(|cc| Ok(Box::new(ReelixApp::new(cc)))))
        .map_err(|e| format!("could not start the Reelix desktop studio: {e}"))
}
