//! Runtime environment discovery: session, displays, FFmpeg capabilities, audio
//! devices, webcams, GPU render nodes and installed helper tools.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;

use crate::geometry::{Rect, parse_xrandr_geometry};
use crate::util;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionType {
    X11,
    Wayland,
    Unknown,
}

impl SessionType {
    pub fn label(self) -> &'static str {
        match self {
            SessionType::X11 => "X11",
            SessionType::Wayland => "Wayland",
            SessionType::Unknown => "Unknown",
        }
    }
}

/// The active desktop session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub session_type: SessionType,
    pub display: Option<String>,
    pub wayland_display: Option<String>,
    pub desktop: String,
}

impl SessionInfo {
    pub fn detect() -> Self {
        let non_empty = |key: &str| env::var(key).ok().filter(|v| !v.trim().is_empty());
        let display = non_empty("DISPLAY");
        let wayland_display = non_empty("WAYLAND_DISPLAY");
        let xdg = non_empty("XDG_SESSION_TYPE").map(|v| v.to_ascii_lowercase());
        let session_type = match xdg.as_deref() {
            Some("wayland") => SessionType::Wayland,
            Some("x11") => SessionType::X11,
            Some("tty") => SessionType::Unknown,
            _ => {
                if wayland_display.is_some() && display.is_none() {
                    SessionType::Wayland
                } else if display.is_some() {
                    SessionType::X11
                } else if wayland_display.is_some() {
                    SessionType::Wayland
                } else {
                    SessionType::Unknown
                }
            }
        };
        Self {
            session_type,
            display,
            wayland_display,
            desktop: non_empty("XDG_CURRENT_DESKTOP").unwrap_or_else(|| "Unknown desktop".to_string()),
        }
    }

    pub fn display_label(&self) -> String {
        match self.session_type {
            SessionType::Wayland => self
                .wayland_display
                .clone()
                .unwrap_or_else(|| "Wayland".to_string()),
            SessionType::X11 => self.display.clone().unwrap_or_else(|| "X11".to_string()),
            SessionType::Unknown => "no graphical session".to_string(),
        }
    }
}

/// A monitor output with its virtual-screen rectangle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub name: String,
    pub rect: Rect,
}

impl Monitor {
    pub fn label(&self) -> String {
        format!("{} · {}×{}", self.name, self.rect.width, self.rect.height)
    }
}

/// FFmpeg capabilities parsed from its CLI listings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FfmpegInfo {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub devices: Vec<String>,
    pub encoders: Vec<String>,
    pub filters: Vec<String>,
}

impl FfmpegInfo {
    pub fn available(&self) -> bool {
        self.path.is_some()
    }

    pub fn has_device(&self, name: &str) -> bool {
        self.devices.iter().any(|d| d == name)
    }

    pub fn has_encoder(&self, name: &str) -> bool {
        self.encoders.iter().any(|e| e == name)
    }

    pub fn has_filter(&self, name: &str) -> bool {
        self.filters.iter().any(|f| f == name)
    }

    pub fn program(&self) -> String {
        self.path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "ffmpeg".to_string())
    }

    /// Encoders relevant to Reelix's quality/format matrix.
    pub fn software_encoders(&self) -> Vec<&'static str> {
        ["libx264", "libx265", "libvpx-vp9", "libopus", "aac"]
            .into_iter()
            .filter(|name| self.has_encoder(name))
            .collect()
    }

    pub fn hardware_encoders(&self) -> Vec<&'static str> {
        [
            "h264_vaapi",
            "hevc_vaapi",
            "av1_vaapi",
            "h264_nvenc",
            "hevc_nvenc",
            "h264_amf",
            "hevc_amf",
        ]
        .into_iter()
        .filter(|name| self.has_encoder(name))
        .collect()
    }
}

impl AudioKind {
    pub fn label(self) -> &'static str {
        match self {
            AudioKind::Monitor => "Desktop audio",
            AudioKind::Microphone => "Microphone",
            AudioKind::Other => "Audio source",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioKind {
    Monitor,
    Microphone,
    Other,
}

/// A PulseAudio/PipeWire recording source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSource {
    pub index: String,
    pub name: String,
    pub driver: String,
    pub kind: AudioKind,
}

impl AudioSource {
    pub fn friendly_name(&self) -> String {
        let lower = self.name.to_ascii_lowercase();
        let device = if lower.contains("alsa_output") || lower.contains("alsa_input") {
            if lower.contains("analog-stereo") {
                "Built-in audio · Analog stereo".to_string()
            } else if lower.contains("hdmi") {
                "HDMI audio".to_string()
            } else {
                "Built-in audio".to_string()
            }
        } else if lower.contains("bluez") {
            "Bluetooth audio".to_string()
        } else if lower.contains("usb") {
            "USB audio".to_string()
        } else {
            util::truncate_chars(&self.name, 42)
        };
        match self.kind {
            AudioKind::Monitor => format!("{device} · monitor"),
            AudioKind::Microphone => format!("{device} · mic"),
            AudioKind::Other => format!("{device} · source"),
        }
    }
}

/// PulseAudio/PipeWire server info and sources.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioInfo {
    pub server: Option<String>,
    pub server_name: Option<String>,
    pub default_sink: Option<String>,
    pub default_source: Option<String>,
    pub sources: Vec<AudioSource>,
}

impl AudioInfo {
    pub fn monitors(&self) -> Vec<&AudioSource> {
        self.sources
            .iter()
            .filter(|s| s.kind == AudioKind::Monitor)
            .collect()
    }

    pub fn microphones(&self) -> Vec<&AudioSource> {
        self.sources
            .iter()
            .filter(|s| s.kind == AudioKind::Microphone)
            .collect()
    }

    /// Pick the desktop-audio monitor: explicit config override when it exists,
    /// otherwise the default sink's monitor, otherwise the first monitor.
    pub fn select_monitor<'a>(&'a self, configured: Option<&str>) -> Option<&'a AudioSource> {
        if let Some(name) = configured {
            if let Some(src) = self
                .sources
                .iter()
                .find(|s| s.name == name && s.kind == AudioKind::Monitor)
            {
                return Some(src);
            }
        }
        if let Some(sink) = &self.default_sink {
            let monitor_name = format!("{sink}.monitor");
            if let Some(src) = self.sources.iter().find(|s| s.name == monitor_name) {
                return Some(src);
            }
        }
        self.sources.iter().find(|s| s.kind == AudioKind::Monitor)
    }

    /// Pick a microphone: explicit config override when present, otherwise the
    /// default source if it is a microphone, otherwise the first microphone.
    pub fn select_microphone<'a>(&'a self, configured: Option<&str>) -> Option<&'a AudioSource> {
        if let Some(name) = configured {
            if let Some(src) = self
                .sources
                .iter()
                .find(|s| s.name == name && s.kind == AudioKind::Microphone)
            {
                return Some(src);
            }
        }
        if let Some(default) = &self.default_source {
            if let Some(src) = self
                .sources
                .iter()
                .find(|s| &s.name == default && s.kind == AudioKind::Microphone)
            {
                return Some(src);
            }
        }
        self.sources.iter().find(|s| s.kind == AudioKind::Microphone)
    }
}

/// A V4L2 webcam device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Webcam {
    pub device: String,
    pub name: String,
}

impl Webcam {
    pub fn label(&self) -> String {
        format!("{} · {}", self.name, self.device)
    }
}

/// Optional helper binaries used for Wayland and desktop integration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Helpers {
    pub tools: BTreeMap<String, Option<PathBuf>>,
}

impl Helpers {
    pub const TRACKED: [&'static str; 10] = [
        "wf-recorder",
        "gpu-screen-recorder",
        "grim",
        "slurp",
        "gnome-screenshot",
        "spectacle",
        "wl-copy",
        "xdg-open",
        "notify-send",
        "xrandr",
    ];

    pub fn detect() -> Self {
        let mut tools = BTreeMap::new();
        for name in Self::TRACKED {
            tools.insert(name.to_string(), util::find_in_path(name));
        }
        Self { tools }
    }

    pub fn has(&self, name: &str) -> bool {
        self.tools.get(name).is_some_and(Option::is_some)
    }

    pub fn path(&self, name: &str) -> Option<&Path> {
        self.tools.get(name).and_then(|p| p.as_deref())
    }

    pub fn installed(&self) -> Vec<&str> {
        Self::TRACKED.into_iter().filter(|name| self.has(name)).collect()
    }

    pub fn missing(&self) -> Vec<&str> {
        Self::TRACKED.into_iter().filter(|name| !self.has(name)).collect()
    }
}

/// Which engine will capture recordings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingBackend {
    /// Native FFmpeg x11grab capture (full-featured, default on X11).
    X11Ffmpeg,
    /// wlroots Wayland via `wf-recorder`.
    WaylandWfRecorder,
    /// Generic Wayland via `gpu-screen-recorder`.
    WaylandGpuScreenRecorder,
    Unsupported,
}

impl RecordingBackend {
    pub fn label(self) -> &'static str {
        match self {
            RecordingBackend::X11Ffmpeg => "FFmpeg x11grab (native X11)",
            RecordingBackend::WaylandWfRecorder => "wf-recorder (Wayland / wlroots)",
            RecordingBackend::WaylandGpuScreenRecorder => "gpu-screen-recorder (Wayland)",
            RecordingBackend::Unsupported => "Unsupported",
        }
    }
}

/// Which engine will capture screenshots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenshotBackend {
    /// Native X11 root-window capture through x11rb.
    X11Native,
    /// wlroots Wayland via `grim`.
    WaylandGrim,
    /// GNOME Wayland via `gnome-screenshot`.
    WaylandGnome,
    /// KDE Plasma Wayland via `spectacle`.
    WaylandSpectacle,
    Unsupported,
}

impl ScreenshotBackend {
    pub fn label(self) -> &'static str {
        match self {
            ScreenshotBackend::X11Native => "Native X11 (x11rb)",
            ScreenshotBackend::WaylandGrim => "grim (Wayland / wlroots)",
            ScreenshotBackend::WaylandGnome => "gnome-screenshot (Wayland / GNOME)",
            ScreenshotBackend::WaylandSpectacle => "spectacle (Wayland / KDE)",
            ScreenshotBackend::Unsupported => "Unsupported",
        }
    }
}

/// Complete snapshot of the runtime environment.
#[derive(Clone, Debug)]
pub struct Environment {
    pub session: SessionInfo,
    pub monitors: Vec<Monitor>,
    pub ffmpeg: FfmpegInfo,
    pub audio: AudioInfo,
    pub webcams: Vec<Webcam>,
    pub helpers: Helpers,
    pub render_nodes: Vec<PathBuf>,
}

impl Environment {
    /// Probe the machine. This runs a handful of quick read-only commands and
    /// is safe to call from the GUI background thread at startup/refresh.
    pub fn detect() -> Self {
        let session = SessionInfo::detect();
        let helpers = Helpers::detect();
        let monitors = detect_monitors(&session, &helpers);
        let ffmpeg = detect_ffmpeg();
        let audio = detect_audio();
        let webcams = scan_webcams();
        let render_nodes = scan_render_nodes();
        Self {
            session,
            monitors,
            ffmpeg,
            audio,
            webcams,
            helpers,
            render_nodes,
        }
    }

    /// Bounding rectangle of every detected monitor (or the X11 root window).
    pub fn virtual_bounds(&self) -> Rect {
        let mut bounds: Option<Rect> = None;
        for monitor in &self.monitors {
            bounds = Some(match bounds {
                Some(current) => current.union(&monitor.rect),
                None => monitor.rect,
            });
        }
        bounds.unwrap_or_else(|| Rect::new(0, 0, 1600, 900))
    }

    pub fn primary_monitor(&self) -> Option<&Monitor> {
        self.monitors.first()
    }

    pub fn monitor_named(&self, name: &str) -> Option<&Monitor> {
        self.monitors.iter().find(|m| m.name == name)
    }

    pub fn has_x11(&self) -> bool {
        self.session.display.is_some()
    }

    pub fn has_wayland(&self) -> bool {
        self.session.wayland_display.is_some()
    }

    /// Choose the recording backend from the session and available helpers.
    pub fn recording_backend(&self) -> RecordingBackend {
        match self.session.session_type {
            SessionType::X11 => {
                if self.ffmpeg.has_device("x11grab") {
                    RecordingBackend::X11Ffmpeg
                } else {
                    RecordingBackend::Unsupported
                }
            }
            SessionType::Wayland => {
                if self.helpers.has("wf-recorder") {
                    RecordingBackend::WaylandWfRecorder
                } else if self.helpers.has("gpu-screen-recorder") {
                    RecordingBackend::WaylandGpuScreenRecorder
                } else {
                    RecordingBackend::Unsupported
                }
            }
            SessionType::Unknown => RecordingBackend::Unsupported,
        }
    }

    /// Choose the screenshot backend from the session and available helpers.
    pub fn screenshot_backend(&self) -> ScreenshotBackend {
        match self.session.session_type {
            SessionType::X11 => {
                if self.session.display.is_some() && self.ffmpeg.available() {
                    ScreenshotBackend::X11Native
                } else {
                    ScreenshotBackend::Unsupported
                }
            }
            SessionType::Wayland => {
                if self.helpers.has("grim") {
                    ScreenshotBackend::WaylandGrim
                } else if self.helpers.has("gnome-screenshot") {
                    ScreenshotBackend::WaylandGnome
                } else if self.helpers.has("spectacle") {
                    ScreenshotBackend::WaylandSpectacle
                } else if self.session.display.is_some() && self.ffmpeg.available() {
                    // XWayland fallback: captures X11 windows, not native Wayland surfaces.
                    ScreenshotBackend::X11Native
                } else {
                    ScreenshotBackend::Unsupported
                }
            }
            SessionType::Unknown => ScreenshotBackend::Unsupported,
        }
    }

    /// True when the region/window picker overlay can be used.
    pub fn picker_supported(&self) -> bool {
        self.session.session_type == SessionType::X11 && self.session.display.is_some()
    }

    /// Human-readable list of detected hardware encoder names.
    pub fn hardware_encoders(&self) -> Vec<&'static str> {
        self.ffmpeg.hardware_encoders()
    }
}

fn detect_monitors(session: &SessionInfo, helpers: &Helpers) -> Vec<Monitor> {
    let mut monitors = Vec::new();
    if let Some(xrandr) = helpers.path("xrandr")
        && session.display.is_some()
    {
        let output = std::process::Command::new(xrandr)
            .arg("--current")
            .stdin(std::process::Stdio::null())
            .output()
            .ok();
        if let Some(output) = output
            && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            monitors = parse_xrandr_geometry(&text)
                .into_iter()
                .map(|(name, rect)| Monitor { name, rect })
                .collect();
        }
    }
    if monitors.is_empty()
        && session.session_type == SessionType::X11
        && let Some(rect) = x11_root_rect()
    {
        monitors.push(Monitor {
            name: "screen".to_string(),
            rect,
        });
    }
    monitors
}

/// Query the X11 root window size directly through x11rb.
fn x11_root_rect() -> Option<Rect> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let screen = conn.setup().roots.get(screen_num)?;
    let geom = conn.get_geometry(screen.root).ok()?.reply().ok()?;
    Some(Rect::new(
        geom.x as i32,
        geom.y as i32,
        geom.width as u32,
        geom.height as u32,
    ))
}

/// Detect FFmpeg and query its version, devices, encoders and filters.
pub fn detect_ffmpeg() -> FfmpegInfo {
    let Some(path) = util::find_in_path("ffmpeg") else {
        return FfmpegInfo::default();
    };
    let program = path.to_string_lossy().into_owned();
    let version_out = util::run_stdout(&program, &["-hide_banner", "-version"]).unwrap_or_default();
    let devices_out = util::run_stdout(&program, &["-hide_banner", "-devices"]).unwrap_or_default();
    let encoders_out = util::run_stdout(&program, &["-hide_banner", "-encoders"]).unwrap_or_default();
    let filters_out = util::run_stdout(&program, &["-hide_banner", "-filters"]).unwrap_or_default();
    FfmpegInfo {
        path: Some(path),
        version: parse_ffmpeg_version(&version_out),
        devices: parse_ffmpeg_devices(&devices_out),
        encoders: parse_ffmpeg_encoders(&encoders_out),
        filters: parse_ffmpeg_filters(&filters_out),
    }
}

/// Extract the version token from the first `ffmpeg version …` line.
pub fn parse_ffmpeg_version(output: &str) -> Option<String> {
    let line = output.lines().next()?.trim();
    let rest = line.strip_prefix("ffmpeg version ")?;
    rest.split_whitespace().next().map(str::to_string)
}

/// Parse `ffmpeg -devices`. Device lines look like ` D  x11grab            X11 screen capture`.
/// Combined aliases (`video4linux2,v4l2`) are split into individual names.
pub fn parse_ffmpeg_devices(output: &str) -> Vec<String> {
    let mut devices = Vec::new();
    let mut in_table = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--") {
            in_table = true;
            continue;
        }
        if !in_table || trimmed.starts_with("Devices:") || trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let flags = parts.next().unwrap_or("");
        let Some(name) = parts.next() else { continue };
        if flags.len() > 2 || flags.starts_with('-') {
            continue;
        }
        for alias in name.split(',') {
            if !alias.is_empty() {
                devices.push(alias.to_string());
            }
        }
    }
    devices
}

/// Parse `ffmpeg -encoders`. Encoder lines have a flags token followed by the name.
pub fn parse_ffmpeg_encoders(output: &str) -> Vec<String> {
    parse_ffmpeg_named_table(output, 1)
}

/// Parse `ffmpeg -filters`. Filter lines have flags, name, then input→output arrows.
pub fn parse_ffmpeg_filters(output: &str) -> Vec<String> {
    parse_ffmpeg_named_table(output, 1)
}

fn parse_ffmpeg_named_table(output: &str, name_index: usize) -> Vec<String> {
    let mut names = Vec::new();
    let mut in_table = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("------") {
            in_table = true;
            continue;
        }
        if !in_table || trimmed.is_empty() {
            continue;
        }
        if trimmed.ends_with(':') && !trimmed.starts_with('-') {
            // Section headers such as "Encoders:" or "Filters:".
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        let Some(name) = parts.get(name_index) else {
            continue;
        };
        // Flags in FFmpeg listings are short tokens of capital letters/dots (e.g. "V....D", "T..").
        let flags = parts[0];
        if flags.is_empty()
            || !flags
                .chars()
                .all(|c| c.is_ascii_uppercase() || c == '.' || c == 'S' || c == 'B' || c == 'D')
        {
            continue;
        }
        // Filter descriptions contain "->"; names never do.
        if name.contains("->") || name.starts_with('-') {
            continue;
        }
        if parts.len() >= 3 || name_index == 1 {
            names.push(name.to_string());
        }
    }
    names.sort();
    names.dedup();
    names
}

/// Detect PulseAudio/PipeWire through `pactl`.
pub fn detect_audio() -> AudioInfo {
    let Some(pactl) = util::find_in_path("pactl") else {
        return AudioInfo::default();
    };
    let program = pactl.to_string_lossy().into_owned();
    let info = util::run_stdout(&program, &["info"]).unwrap_or_default();
    let sources = util::run_stdout(&program, &["list", "short", "sources"]).unwrap_or_default();
    audio_from_outputs(&info, &sources)
}

/// Build [`AudioInfo`] from raw `pactl info` and `pactl list short sources` output.
pub fn audio_from_outputs(info_output: &str, sources_output: &str) -> AudioInfo {
    let mut audio = parse_pactl_info(info_output);
    audio.sources = parse_pactl_sources(sources_output);
    audio
}

/// Parse `pactl info` key/value lines.
pub fn parse_pactl_info(output: &str) -> AudioInfo {
    let mut info = AudioInfo::default();
    for line in output.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "Server String" => info.server = Some(value.to_string()),
            "Server Name" => info.server_name = Some(value.to_string()),
            "Default Sink" => info.default_sink = Some(value.to_string()),
            "Default Source" => info.default_source = Some(value.to_string()),
            _ => {}
        }
    }
    info
}

/// Parse `pactl list short sources` (tab or whitespace separated):
/// `index name driver sample-spec state`.
pub fn parse_pactl_sources(output: &str) -> Vec<AudioSource> {
    let mut sources = Vec::new();
    for line in output.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 5 {
            continue;
        }
        // Index and sample spec are numeric-ish; reject garbage lines.
        if fields[0].parse::<u32>().is_err() {
            continue;
        }
        let name = fields[1].to_string();
        let lower = name.to_ascii_lowercase();
        let kind = if lower.ends_with(".monitor") || lower.contains(".monitor") {
            AudioKind::Monitor
        } else if lower.contains("input") || lower.contains("mic") || lower.contains("source") {
            AudioKind::Microphone
        } else {
            AudioKind::Other
        };
        sources.push(AudioSource {
            index: fields[0].to_string(),
            name,
            driver: fields[2].to_string(),
            kind,
        });
    }
    sources
}

/// Scan `/dev/video*` and resolve names from `/sys/class/video4linux`.
pub fn scan_webcams() -> Vec<Webcam> {
    scan_webcams_in(Path::new("/dev"), Path::new("/sys/class/video4linux"))
}

/// Testable webcam scan against arbitrary device and sysfs roots.
pub fn scan_webcams_in(dev_dir: &Path, sys_dir: &Path) -> Vec<Webcam> {
    let mut entries: Vec<(u32, String)> = Vec::new();
    let Ok(read_dir) = fs::read_dir(dev_dir) else {
        return Vec::new();
    };
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(number) = name.strip_prefix("video").and_then(|n| n.parse::<u32>().ok()) {
            entries.push((number, name));
        }
    }
    entries.sort_by_key(|(number, _)| *number);
    entries
        .into_iter()
        .map(|(_, name)| {
            let sys_name = sys_dir.join(&name).join("name");
            let device = format!("/dev/{name}");
            let friendly = fs::read_to_string(&sys_name)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Video device {device}"));
            Webcam {
                device,
                name: friendly,
            }
        })
        .collect()
}

/// Find DRM render nodes (`/dev/dri/renderD*`) usable by VA-API.
pub fn scan_render_nodes() -> Vec<PathBuf> {
    let mut nodes: Vec<(u32, PathBuf)> = Vec::new();
    if let Ok(read_dir) = fs::read_dir("/dev/dri") {
        for entry in read_dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(number) = name.strip_prefix("renderD").and_then(|n| n.parse::<u32>().ok()) {
                nodes.push((number, entry.path()));
            }
        }
    }
    nodes.sort_by_key(|(n, _)| *n);
    nodes.into_iter().map(|(_, path)| path).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FFMPEG_DEVICES: &str = "\
Devices:
 D. = Demuxing supported
 .E = Muxing supported
 --
 DE alsa            ALSA audio output
 D  kmsgrab         KMS screen capture
 DE pulse           Pulse audio output
 DE video4linux2,v4l2 Video4Linux2 output device
 D  x11grab         X11 screen capture, using XCB
";

    const FFMPEG_ENCODERS: &str = "\
Encoders:
 V..... = Video
 A..... = Audio
 ------
 V....D libx264              libx264 H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10 (codec h264)
 V....D libx265              libx265 H.265 / HEVC (codec hevc)
 V....D libvpx-vp9           libvpx VP9 (codec vp9)
 V....D h264_vaapi           H.264/AVC (VAAPI) (codec h264)
 A....D aac                  AAC (Advanced Audio Coding)
 A....D libopus              Opus (codec opus)
";

    const FFMPEG_FILTERS: &str = "\
Filters:
 T.. = Timeline support
 .S. = Slice threading
 ..C = Command support
 A = Audio input/output
 V = Video input/output
 N = Dynamic number and/or type of input/output
 | = Source or sink filter
 ------
 ... amix               Mix multiple audio streams into a single output.
 ... overlay            Overlay a video source on top of the input.
 ... scale              Scale the input video size and/or convert the image format.
 ... hwupload           Upload a video frame to a hardware surface.
";

    #[test]
    fn parses_ffmpeg_version() {
        assert_eq!(
            parse_ffmpeg_version(
                "ffmpeg version n9.1 Copyright (c) 2000-2026 the FFmpeg developers\nbuilt with gcc"
            ),
            Some("n9.1".to_string())
        );
        assert_eq!(parse_ffmpeg_version("not ffmpeg"), None);
        assert_eq!(parse_ffmpeg_version(""), None);
    }

    #[test]
    fn parses_ffmpeg_devices_including_aliases() {
        let devices = parse_ffmpeg_devices(FFMPEG_DEVICES);
        assert!(devices.contains(&"x11grab".to_string()));
        assert!(devices.contains(&"pulse".to_string()));
        assert!(devices.contains(&"v4l2".to_string()));
        assert!(devices.contains(&"video4linux2".to_string()));
        assert!(!devices.contains(&"Devices:".to_string()));
        assert!(
            !devices.contains(&"alsa".to_string()) || devices.iter().filter(|d| *d == "alsa").count() == 1
        );
    }

    #[test]
    fn parses_ffmpeg_encoders_and_filters() {
        let encoders = parse_ffmpeg_encoders(FFMPEG_ENCODERS);
        for expected in ["libx264", "libx265", "libvpx-vp9", "h264_vaapi", "aac", "libopus"] {
            assert!(encoders.contains(&expected.to_string()), "missing {expected}");
        }
        assert!(!encoders.contains(&"Encoders:".to_string()));
        assert!(!encoders.contains(&"------".to_string()));
        let filters = parse_ffmpeg_filters(FFMPEG_FILTERS);
        for expected in ["amix", "overlay", "scale", "hwupload"] {
            assert!(filters.contains(&expected.to_string()), "missing {expected}");
        }
        assert!(filters.len() == 4, "unexpected filters: {filters:?}");
    }

    #[test]
    fn ffmpeg_info_classifies_encoders() {
        let info = FfmpegInfo {
            path: Some(PathBuf::from("/usr/bin/ffmpeg")),
            version: Some("n9.1".into()),
            devices: parse_ffmpeg_devices(FFMPEG_DEVICES),
            encoders: parse_ffmpeg_encoders(FFMPEG_ENCODERS),
            filters: parse_ffmpeg_filters(FFMPEG_FILTERS),
        };
        assert!(info.available());
        assert!(info.has_device("x11grab"));
        assert!(info.has_filter("overlay"));
        assert!(info.software_encoders().contains(&"libx264"));
        assert!(info.software_encoders().contains(&"libopus"));
        assert_eq!(info.hardware_encoders(), vec!["h264_vaapi"]);
        assert_eq!(info.program(), "/usr/bin/ffmpeg");
    }

    #[test]
    fn parses_pactl_info_and_sources() {
        let info_out = "\
Server String: /run/user/1000/pulse/native
Server Name: PulseAudio (on PipeWire 1.6.12)
Default Sink: alsa_output.pci-0000_00_1f.3.analog-stereo
Default Source: alsa_input.pci-0000_00_1f.3.analog-stereo
";
        let sources_out = "\
58\talsa_output.pci-0000_00_1f.3.analog-stereo.monitor\tPipeWire\ts32le 2ch 48000Hz\tRUNNING
59\talsa_input.pci-0000_00_1f.3.analog-stereo\tPipeWire\ts32le 2ch 48000Hz\tSUSPENDED
60\tusb_mic.monitor\tPipeWire\ts16le 1ch 48000Hz\tIDLE
61\tUSB_Microphone\tPipeWire\ts16le 1ch 48000Hz\tSUSPENDED
garbage line
";
        let audio = audio_from_outputs(info_out, sources_out);
        assert_eq!(
            audio.server_name.as_deref(),
            Some("PulseAudio (on PipeWire 1.6.12)")
        );
        assert_eq!(audio.sources.len(), 4);
        assert_eq!(audio.monitors().len(), 2);
        assert_eq!(audio.microphones().len(), 2);
        let monitor = audio.select_monitor(None).unwrap();
        assert_eq!(monitor.name, "alsa_output.pci-0000_00_1f.3.analog-stereo.monitor");
        assert!(monitor.friendly_name().contains("monitor"));
        let mic = audio.select_microphone(None).unwrap();
        assert_eq!(mic.name, "alsa_input.pci-0000_00_1f.3.analog-stereo");
        // Explicit overrides are honored only when the source matches the category.
        assert_eq!(
            audio.select_monitor(Some("usb_mic.monitor")).unwrap().name,
            "usb_mic.monitor"
        );
        assert_eq!(
            audio.select_monitor(Some("not-there")).unwrap().name,
            "alsa_output.pci-0000_00_1f.3.analog-stereo.monitor"
        );
        assert_eq!(
            audio.select_microphone(Some("USB_Microphone")).unwrap().name,
            "USB_Microphone"
        );
        assert_eq!(
            audio
                .select_monitor(Some("alsa_input.pci-0000_00_1f.3.analog-stereo"))
                .unwrap()
                .kind,
            AudioKind::Monitor
        );
    }

    #[test]
    fn empty_pactl_output_is_empty_audio() {
        let audio = audio_from_outputs("", "");
        assert!(audio.sources.is_empty());
        assert!(audio.select_monitor(None).is_none());
        assert!(audio.select_microphone(None).is_none());
    }

    #[test]
    fn webcam_scan_uses_sysfs_names_and_numeric_order() {
        let root = env::temp_dir().join(format!("reelix-webcam-test-{}", std::process::id()));
        let dev = root.join("dev");
        let sys = root.join("sys");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&dev).unwrap();
        fs::create_dir_all(sys.join("video0")).unwrap();
        fs::create_dir_all(sys.join("video10")).unwrap();
        fs::create_dir_all(sys.join("video2")).unwrap();
        fs::write(dev.join("video0"), b"").unwrap();
        fs::write(dev.join("video10"), b"").unwrap();
        fs::write(dev.join("video2"), b"").unwrap();
        fs::write(dev.join("not-a-video"), b"").unwrap();
        fs::write(sys.join("video0/name"), "Integrated Camera\n").unwrap();
        fs::write(sys.join("video10/name"), "USB Capture\n").unwrap();
        // video2 intentionally has no sysfs name entry.
        let cams = scan_webcams_in(&dev, &sys);
        let names: Vec<&str> = cams.iter().map(|c| c.device.as_str()).collect();
        assert_eq!(names, vec!["/dev/video0", "/dev/video2", "/dev/video10"]);
        assert_eq!(cams[0].name, "Integrated Camera");
        assert_eq!(cams[1].name, "Video device /dev/video2");
        assert_eq!(cams[2].name, "USB Capture");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn virtual_bounds_unions_monitors() {
        let env = Environment {
            session: SessionInfo {
                session_type: SessionType::X11,
                display: Some(":0".into()),
                wayland_display: None,
                desktop: "XFCE".into(),
            },
            monitors: vec![
                Monitor {
                    name: "DP-1".into(),
                    rect: Rect::new(0, 0, 1920, 1080),
                },
                Monitor {
                    name: "HDMI-1".into(),
                    rect: Rect::new(1920, 0, 1600, 900),
                },
            ],
            ffmpeg: FfmpegInfo {
                path: Some(PathBuf::from("ffmpeg")),
                devices: vec!["x11grab".into()],
                ..Default::default()
            },
            audio: AudioInfo::default(),
            webcams: vec![],
            helpers: Helpers::default(),
            render_nodes: vec![],
        };
        assert_eq!(env.virtual_bounds(), Rect::new(0, 0, 3520, 1080));
        assert_eq!(env.primary_monitor().unwrap().name, "DP-1");
        assert_eq!(env.monitor_named("HDMI-1").unwrap().rect.width, 1600);
        assert_eq!(env.recording_backend(), RecordingBackend::X11Ffmpeg);
        assert_eq!(env.screenshot_backend(), ScreenshotBackend::X11Native);
        assert!(env.picker_supported());
    }

    #[test]
    fn wayland_backend_selection() {
        let mut env = Environment {
            session: SessionInfo {
                session_type: SessionType::Wayland,
                display: Some(":0".into()),
                wayland_display: Some("wayland-1".into()),
                desktop: "sway".into(),
            },
            monitors: vec![],
            ffmpeg: FfmpegInfo::default(),
            audio: AudioInfo::default(),
            webcams: vec![],
            helpers: Helpers::default(),
            render_nodes: vec![],
        };
        assert_eq!(env.recording_backend(), RecordingBackend::Unsupported);
        assert_eq!(env.screenshot_backend(), ScreenshotBackend::Unsupported);
        env.helpers
            .tools
            .insert("wf-recorder".into(), Some(PathBuf::from("wf-recorder")));
        assert_eq!(env.recording_backend(), RecordingBackend::WaylandWfRecorder);
        env.helpers
            .tools
            .insert("grim".into(), Some(PathBuf::from("grim")));
        assert_eq!(env.screenshot_backend(), ScreenshotBackend::WaylandGrim);
        assert!(!env.picker_supported());
        // gpu-screen-recorder is the fallback recorder.
        env.helpers.tools.insert("wf-recorder".into(), None);
        env.helpers.tools.insert(
            "gpu-screen-recorder".into(),
            Some(PathBuf::from("gpu-screen-recorder")),
        );
        assert_eq!(
            env.recording_backend(),
            RecordingBackend::WaylandGpuScreenRecorder
        );
    }

    #[test]
    fn session_detect_reads_real_environment() {
        let session = SessionInfo::detect();
        assert!(matches!(
            session.session_type,
            SessionType::X11 | SessionType::Wayland | SessionType::Unknown
        ));
        if session.session_type == SessionType::Unknown {
            assert_eq!(session.display_label(), "no graphical session");
        }
    }
}
