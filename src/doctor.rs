//! Diagnostics model and rendering for `reelix doctor` and the GUI Doctor page.

use std::fmt::Write as _;

use serde::Serialize;

use crate::config::Config;
use crate::environment::{Environment, RecordingBackend, ScreenshotBackend, SessionType};
use crate::util;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Pass,
    Info,
    Warn,
    Fail,
}

impl CheckStatus {
    pub fn tag(self) -> &'static str {
        match self {
            CheckStatus::Pass => "OK",
            CheckStatus::Info => "INFO",
            CheckStatus::Warn => "WARN",
            CheckStatus::Fail => "FAIL",
        }
    }

    pub fn ansi(self) -> &'static str {
        match self {
            CheckStatus::Pass => "\x1b[32m",
            CheckStatus::Info => "\x1b[36m",
            CheckStatus::Warn => "\x1b[33m",
            CheckStatus::Fail => "\x1b[31m",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: String,
    pub status: CheckStatus,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl Check {
    fn new(name: &str, status: CheckStatus, detail: impl Into<String>) -> Self {
        Self {
            name: name.to_string(),
            status,
            detail: detail.into(),
            hint: None,
        }
    }

    fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

/// Result of all environment checks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub app: String,
    pub version: String,
    pub checks: Vec<Check>,
}

impl Report {
    pub fn count(&self, status: CheckStatus) -> usize {
        self.checks.iter().filter(|c| c.status == status).count()
    }

    pub fn failures(&self) -> usize {
        self.count(CheckStatus::Fail)
    }

    pub fn warnings(&self) -> usize {
        self.count(CheckStatus::Warn)
    }

    /// True when nothing critical failed.
    pub fn ok(&self) -> bool {
        self.failures() == 0
    }

    pub fn summary(&self) -> String {
        if self.ok() {
            match self.warnings() {
                0 => "Ready to record and capture".to_string(),
                n => format!("Ready to record and capture · {n} warning(s)"),
            }
        } else {
            format!("{} critical problem(s) need attention", self.failures())
        }
    }

    /// Render a compact terminal report. ANSI color is optional.
    pub fn render_text(&self, color: bool) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "Reelix {} · diagnostics", self.version);
        let _ = writeln!(out, "{}", "─".repeat(66));
        let width = self
            .checks
            .iter()
            .map(|c| c.name.chars().count())
            .max()
            .unwrap_or(12)
            .min(26);
        for check in &self.checks {
            let tag = format!("[{}]", check.status.tag());
            if color {
                let _ = writeln!(
                    out,
                    "\x1b[1m{}\x1b[0m {}{}\x1b[0m  {}",
                    pad_right(&check.name, width),
                    check.status.ansi(),
                    tag,
                    check.detail
                );
            } else {
                let _ = writeln!(out, "{} {}  {}", pad_right(&check.name, width), tag, check.detail);
            }
            if let Some(hint) = &check.hint {
                let _ = writeln!(out, "{}    ↳ {hint}", " ".repeat(width));
            }
        }
        let _ = writeln!(out, "{}", "─".repeat(66));
        let _ = writeln!(
            out,
            "{} pass · {} info · {} warn · {} fail — {}",
            self.count(CheckStatus::Pass),
            self.count(CheckStatus::Info),
            self.warnings(),
            self.failures(),
            self.summary()
        );
        out
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }
}

fn pad_right(value: &str, width: usize) -> String {
    let len = value.chars().count();
    if len >= width {
        value.to_string()
    } else {
        format!("{value}{}", " ".repeat(width - len))
    }
}

/// Run all diagnostics against a detected environment and configuration.
///
/// Side effect: creates the configured output/screenshot directories so their
/// writability can be verified.
pub fn build_report(env: &Environment, config: &Config) -> Report {
    let mut checks = Vec::new();

    // Session
    let session = &env.session;
    match session.session_type {
        SessionType::Unknown => checks.push(
            Check::new("Session", CheckStatus::Fail, "no X11 or Wayland display detected")
                .with_hint("Run Reelix from a graphical login (DISPLAY or WAYLAND_DISPLAY must be set)."),
        ),
        other => checks.push(Check::new(
            "Session",
            CheckStatus::Pass,
            format!(
                "{} on {} · display {}",
                other.label(),
                session.desktop,
                session.display_label()
            ),
        )),
    }

    // Displays
    if env.monitors.is_empty() {
        checks.push(
            Check::new("Displays", CheckStatus::Fail, "no display geometry available").with_hint(
                "Install xrandr and make sure an X11 display is reachable, or check WAYLAND_DISPLAY.",
            ),
        );
    } else {
        let names: Vec<String> = env
            .monitors
            .iter()
            .map(|m| {
                format!(
                    "{} {}×{} at {}+{}",
                    m.name, m.rect.width, m.rect.height, m.rect.x, m.rect.y
                )
            })
            .collect();
        let bounds = env.virtual_bounds();
        checks.push(Check::new(
            "Displays",
            CheckStatus::Pass,
            format!(
                "{} output(s) · desktop {}×{} · {}",
                env.monitors.len(),
                bounds.width,
                bounds.height,
                names.join(", ")
            ),
        ));
    }

    // FFmpeg
    if !env.ffmpeg.available() {
        checks.push(
            Check::new("FFmpeg", CheckStatus::Fail, "ffmpeg was not found in PATH").with_hint(
                "Install FFmpeg (Arch: sudo pacman -S ffmpeg · Debian/Ubuntu: sudo apt install ffmpeg).",
            ),
        );
    } else {
        let missing_devices: Vec<&str> = if env.session.session_type == SessionType::Wayland {
            vec![]
        } else {
            ["x11grab", "pulse", "v4l2"]
                .into_iter()
                .filter(|d| !env.ffmpeg.has_device(d))
                .collect()
        };
        let detail = if missing_devices.is_empty() {
            format!(
                "{} · version {} · x11grab, pulse and v4l2 devices present",
                env.ffmpeg.program(),
                env.ffmpeg.version.as_deref().unwrap_or("unknown")
            )
        } else {
            format!(
                "{} · version {} · missing FFmpeg devices: {}",
                env.ffmpeg.program(),
                env.ffmpeg.version.as_deref().unwrap_or("unknown"),
                missing_devices.join(", ")
            )
        };
        checks.push(Check::new("FFmpeg", CheckStatus::Pass, detail));
    }

    // Encoders
    let software = env.ffmpeg.software_encoders();
    let hardware = env.ffmpeg.hardware_encoders();
    let has_x264 = env.ffmpeg.has_encoder("libx264");
    if !env.ffmpeg.available() {
        checks.push(
            Check::new("Encoders", CheckStatus::Fail, "cannot inspect encoders without FFmpeg")
                .with_hint("Install FFmpeg with libx264 (Arch: sudo pacman -S ffmpeg · Debian/Ubuntu: sudo apt install ffmpeg)."),
        );
    } else if !has_x264 {
        checks.push(
            Check::new(
                "Encoders",
                CheckStatus::Fail,
                format!(
                    "libx264 is missing · software: {} · hardware: {}",
                    list_or_none(&software),
                    list_or_none(&hardware)
                ),
            )
            .with_hint(
                "Use an FFmpeg build with --enable-libx264 (the default Arch/Ubuntu packages include it).",
            ),
        );
    } else {
        let mut warning = None;
        if !env.ffmpeg.has_filter("overlay") || !env.ffmpeg.has_filter("amix") {
            warning = Some("overlay/amix filters missing — webcam overlays and mixed audio may not work");
        }
        let mut check = Check::new(
            "Encoders",
            if warning.is_some() {
                CheckStatus::Warn
            } else {
                CheckStatus::Pass
            },
            format!(
                "software: {} · hardware: {}",
                software.join(", "),
                list_or_none(&hardware)
            ),
        );
        if let Some(hint) = warning {
            check = check.with_hint(hint);
        } else if hardware.is_empty() {
            check = check.with_hint(
                "No hardware encoders detected — software H.264 is used (high quality and reliable).",
            );
        }
        checks.push(check);
    }

    // Recording backend
    match env.recording_backend() {
        RecordingBackend::X11Ffmpeg => checks.push(Check::new(
            "Recording",
            CheckStatus::Pass,
            "FFmpeg x11grab · H.264/HEVC/VP9 · system audio, microphone, webcam overlay and pause/resume available",
        )),
        backend @ (RecordingBackend::WaylandWfRecorder | RecordingBackend::WaylandGpuScreenRecorder) => {
            checks.push(Check::new(
                "Recording",
                CheckStatus::Pass,
                format!(
                    "{} · system audio, microphone and webcam overlay are handled by the Wayland helper",
                    backend.label()
                ),
            ));
        }
        RecordingBackend::Unsupported => {
            let detail = if env.session.session_type == SessionType::Wayland {
                "no Wayland recording helper found (wf-recorder or gpu-screen-recorder)"
            } else if env.ffmpeg.available() {
                "FFmpeg lacks the x11grab input device"
            } else {
                "neither a supported session nor FFmpeg is available"
            };
            checks.push(
                Check::new("Recording", CheckStatus::Fail, detail).with_hint(
                    "X11: install FFmpeg with x11grab. Wayland: install wf-recorder (wlroots) or gpu-screen-recorder.",
                ),
            );
        }
    }

    // Screenshot backend
    match env.screenshot_backend() {
        ScreenshotBackend::X11Native => checks.push(Check::new(
            "Screenshots",
            CheckStatus::Pass,
            "native X11 capture via x11rb · PNG/JPEG · clipboard · annotation editor",
        )),
        ScreenshotBackend::WaylandGrim => checks.push(Check::new(
            "Screenshots",
            CheckStatus::Pass,
            "grim (wlroots) · region via slurp when installed · PNG/JPEG and annotation editor",
        )),
        ScreenshotBackend::WaylandGnome => checks.push(Check::new(
            "Screenshots",
            CheckStatus::Pass,
            "gnome-screenshot helper · PNG/JPEG and annotation editor",
        )),
        ScreenshotBackend::WaylandSpectacle => checks.push(Check::new(
            "Screenshots",
            CheckStatus::Pass,
            "spectacle helper · PNG/JPEG and annotation editor",
        )),
        ScreenshotBackend::Unsupported => checks.push(
            Check::new(
                "Screenshots",
                CheckStatus::Fail,
                "no screenshot backend is available for this session",
            )
            .with_hint("X11: check DISPLAY. Wayland: install grim (wlroots), gnome-screenshot (GNOME) or spectacle (KDE)."),
        ),
    }

    // Picker overlay
    if env.picker_supported() {
        checks.push(Check::new(
            "Picker overlay",
            CheckStatus::Pass,
            "frozen-screen region/window selector (native X11 + egui)",
        ));
    } else if env.session.session_type == SessionType::Wayland {
        if env.helpers.has("slurp") && env.helpers.has("grim") {
            checks.push(Check::new(
                "Picker overlay",
                CheckStatus::Pass,
                "slurp region selector with grim (slurp window selection where supported)",
            ));
        } else {
            checks.push(
                Check::new(
                    "Picker overlay",
                    CheckStatus::Info,
                    "overlay picker is X11-only; Wayland uses explicit --region X,Y,W,H selectors",
                )
                .with_hint("Install slurp + grim for interactive region selection on wlroots."),
            );
        }
    } else {
        checks.push(Check::new(
            "Picker overlay",
            CheckStatus::Info,
            "requires an X11 display",
        ));
    }

    // Audio
    if env.audio.sources.is_empty() {
        checks.push(
            Check::new(
                "Audio",
                CheckStatus::Info,
                "no PulseAudio/PipeWire sources detected — recordings will be silent unless a mic is attached later",
            )
            .with_hint("Start PipeWire/PulseAudio to record desktop audio and microphone."),
        );
    } else {
        let monitor = env.audio.select_monitor(config.system_audio_source.as_deref());
        let mic = env.audio.select_microphone(config.microphone_source.as_deref());
        checks.push(Check::new(
            "Audio",
            CheckStatus::Pass,
            format!(
                "{} · {} source(s) · desktop: {} · microphone: {}",
                env.audio.server_name.as_deref().unwrap_or("PulseAudio/PipeWire"),
                env.audio.sources.len(),
                monitor.map(|m| m.name.as_str()).unwrap_or("none"),
                mic.map(|m| m.name.as_str()).unwrap_or("none detected")
            ),
        ));
    }

    // Webcams
    if env.webcams.is_empty() {
        checks.push(Check::new(
            "Webcam",
            CheckStatus::Info,
            "no /dev/video* device detected — webcam overlay is optional",
        ));
    } else {
        let names: Vec<String> = env.webcams.iter().map(|w| w.label()).collect();
        checks.push(Check::new(
            "Webcam",
            CheckStatus::Pass,
            format!("{} device(s): {}", env.webcams.len(), names.join(", ")),
        ));
    }

    // GPU / VA-API
    if env.render_nodes.is_empty() {
        checks.push(Check::new(
            "GPU encoding",
            CheckStatus::Info,
            "no DRM render node found — software encoding available",
        ));
    } else if env.ffmpeg.has_encoder("h264_vaapi") {
        let nodes: Vec<String> = env
            .render_nodes
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        checks.push(Check::new(
            "GPU encoding",
            CheckStatus::Pass,
            format!(
                "VA-API available ({}) — optional Hardware encoder in Settings",
                nodes.join(", ")
            ),
        ));
    } else {
        checks.push(Check::new(
            "GPU encoding",
            CheckStatus::Info,
            format!(
                "render node present ({}) but this FFmpeg has no h264_vaapi encoder",
                env.render_nodes[0].display()
            ),
        ));
    }

    // Output directories
    let rec_dir = Config::resolved_dir(&config.output_dir);
    match util::ensure_writable_dir(&rec_dir) {
        Ok(()) => checks.push(Check::new(
            "Recording folder",
            CheckStatus::Pass,
            format!("{} is writable", rec_dir.display()),
        )),
        Err(err) => checks.push(
            Check::new("Recording folder", CheckStatus::Fail, err)
                .with_hint("Choose a different folder in Settings or fix its permissions."),
        ),
    }
    let shot_dir = Config::resolved_dir(&config.screenshot_dir);
    match util::ensure_writable_dir(&shot_dir) {
        Ok(()) => checks.push(Check::new(
            "Screenshot folder",
            CheckStatus::Pass,
            format!("{} is writable", shot_dir.display()),
        )),
        Err(err) => checks.push(
            Check::new("Screenshot folder", CheckStatus::Fail, err)
                .with_hint("Choose a different folder in Settings or fix its permissions."),
        ),
    }

    // Desktop integration
    if env.helpers.has("xdg-open") {
        checks.push(Check::new(
            "Desktop integration",
            CheckStatus::Pass,
            "xdg-open available for opening captures and folders",
        ));
    } else {
        checks.push(Check::new(
            "Desktop integration",
            CheckStatus::Info,
            "xdg-open not found — Show in folder buttons will be disabled",
        ));
    }

    Report {
        app: "reelix".to_string(),
        version: crate::VERSION.to_string(),
        checks,
    }
}

fn list_or_none(items: &[&str]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::{AudioKind, AudioSource, FfmpegInfo, Helpers, Monitor, SessionInfo};
    use crate::geometry::Rect;
    use std::path::PathBuf;

    fn full_env(_dir: &std::path::Path) -> Environment {
        let mut helpers = Helpers::default();
        helpers
            .tools
            .insert("xdg-open".into(), Some(PathBuf::from("/usr/bin/xdg-open")));
        let mut ffmpeg = FfmpegInfo {
            path: Some(PathBuf::from("/usr/bin/ffmpeg")),
            version: Some("n9.1".into()),
            devices: vec!["x11grab".into(), "pulse".into(), "v4l2".into()],
            encoders: vec![
                "libx264".into(),
                "libx265".into(),
                "libvpx-vp9".into(),
                "libopus".into(),
                "aac".into(),
                "h264_vaapi".into(),
            ],
            filters: vec!["overlay".into(), "amix".into(), "scale".into(), "hwupload".into()],
        };
        ffmpeg.encoders.sort();
        let audio = crate::environment::audio_from_outputs(
            "Server Name: PulseAudio (on PipeWire 1.6.12)\nDefault Sink: sinks.pea\nDefault Source: mic.input\n",
            "1\tsinks.pea.monitor\tPipeWire\ts16le 2ch 48000Hz\tRUNNING\n2\tmic.input\tPipeWire\ts16le 1ch 48000Hz\tSUSPENDED\n",
        );
        Environment {
            session: SessionInfo {
                session_type: SessionType::X11,
                display: Some(":0".into()),
                wayland_display: None,
                desktop: "XFCE".into(),
            },
            monitors: vec![Monitor {
                name: "DVI-I-1".into(),
                rect: Rect::new(0, 0, 1600, 900),
            }],
            ffmpeg,
            audio,
            webcams: vec![],
            helpers,
            render_nodes: vec![PathBuf::from("/dev/dri/renderD128")],
        }
    }

    fn config_in(dir: &std::path::Path) -> Config {
        Config {
            output_dir: dir.join("videos"),
            screenshot_dir: dir.join("shots"),
            ..Config::default()
        }
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("reelix-doctor-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn healthy_environment_passes() {
        let dir = temp_dir("ok");
        let report = build_report(&full_env(&dir), &config_in(&dir));
        assert!(report.ok(), "unexpected failures: {:?}", report.checks);
        let session = report.checks.iter().find(|c| c.name == "Session").unwrap();
        assert_eq!(session.status, CheckStatus::Pass);
        assert!(session.detail.contains("XFCE"));
        let audio = report.checks.iter().find(|c| c.name == "Audio").unwrap();
        assert!(audio.detail.contains("sinks.pea.monitor"));
        assert!(audio.detail.contains("mic.input"));
        let encoders = report.checks.iter().find(|c| c.name == "Encoders").unwrap();
        assert!(encoders.detail.contains("hardware: h264_vaapi"));
        let gpu = report.checks.iter().find(|c| c.name == "GPU encoding").unwrap();
        assert_eq!(gpu.status, CheckStatus::Pass);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_environment_reports_failures() {
        let dir = temp_dir("bad");
        let env = Environment {
            session: SessionInfo {
                session_type: SessionType::Unknown,
                display: None,
                wayland_display: None,
                desktop: "none".into(),
            },
            monitors: vec![],
            ffmpeg: FfmpegInfo::default(),
            audio: Default::default(),
            webcams: vec![],
            helpers: Helpers::default(),
            render_nodes: vec![],
        };
        let report = build_report(&env, &config_in(&dir));
        assert!(!report.ok());
        for name in [
            "Session",
            "Displays",
            "FFmpeg",
            "Encoders",
            "Recording",
            "Screenshots",
        ] {
            let check = report.checks.iter().find(|c| c.name == name).unwrap();
            assert_eq!(check.status, CheckStatus::Fail, "{name} should fail");
            assert!(check.hint.is_some(), "{name} should have a hint");
        }
        assert!(report.failures() >= 6);
        let text = report.render_text(false);
        assert!(text.contains("[FAIL]"));
        assert!(text.contains("critical problem"));
        let json = report.to_json();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["app"], "reelix");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_x264_is_a_failure_and_audio_none_is_info() {
        let dir = temp_dir("nox264");
        let mut env = full_env(&dir);
        env.ffmpeg.encoders.retain(|e| e != "libx264");
        env.audio.sources.clear();
        env.ffmpeg.encoders.retain(|e| !e.is_empty());
        env.recording_backend();
        let report = build_report(&env, &config_in(&dir));
        let encoders = report.checks.iter().find(|c| c.name == "Encoders").unwrap();
        assert_eq!(encoders.status, CheckStatus::Fail);
        let audio = report.checks.iter().find(|c| c.name == "Audio").unwrap();
        assert_eq!(audio.status, CheckStatus::Info);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unwritable_output_is_a_failure() {
        let dir = temp_dir("unwritable");
        let mut config = config_in(&dir);
        // /proc is a read-only pseudo-filesystem for unprivileged users.
        config.output_dir = PathBuf::from("/proc/reelix-cannot-create");
        let report = build_report(&full_env(&dir), &config);
        let rec = report
            .checks
            .iter()
            .find(|c| c.name == "Recording folder")
            .unwrap();
        assert_eq!(rec.status, CheckStatus::Fail);
        assert!(!report.ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wayland_without_helpers_fails_recording_and_screenshots() {
        let dir = temp_dir("wayland");
        let mut env = full_env(&dir);
        env.session.session_type = SessionType::Wayland;
        env.session.display = None;
        env.session.wayland_display = Some("wayland-1".into());
        env.session.desktop = "GNOME".into();
        env.helpers = Helpers::default();
        env.ffmpeg.devices.clear();
        let report = build_report(&env, &config_in(&dir));
        let rec = report.checks.iter().find(|c| c.name == "Recording").unwrap();
        assert_eq!(rec.status, CheckStatus::Fail);
        assert!(rec.hint.as_deref().unwrap_or("").contains("wf-recorder"));
        let shots = report.checks.iter().find(|c| c.name == "Screenshots").unwrap();
        assert_eq!(shots.status, CheckStatus::Fail);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audio_source_kind_is_used_in_report() {
        let dir = temp_dir("audio");
        let env = full_env(&dir);
        let source = AudioSource {
            index: "1".into(),
            name: "custom.output".into(),
            driver: "PipeWire".into(),
            kind: AudioKind::Monitor,
        };
        assert_eq!(source.friendly_name().split(" · ").last(), Some("monitor"));
        let report = build_report(&env, &config_in(&dir));
        assert!(report.render_text(false).contains("Reelix"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
