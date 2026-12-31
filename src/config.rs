//! Persistent user configuration stored as TOML at `~/.config/reelix/config.toml`.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::util::{self, parse_hex_rgb};

pub const FPS_MIN: u32 = 15;
pub const FPS_MAX: u32 = 120;
pub const WEBCAM_WIDTH_MIN: u32 = 160;
pub const WEBCAM_WIDTH_MAX: u32 = 960;
pub const JPEG_QUALITY_MIN: u8 = 40;
pub const JPEG_QUALITY_MAX: u8 = 100;
pub const COUNTDOWN_MAX: u8 = 10;
pub const ANNOTATION_WIDTH_MIN: f32 = 1.0;
pub const ANNOTATION_WIDTH_MAX: f32 = 24.0;

/// Video quality preset.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum Quality {
    Compact,
    Balanced,
    High,
    Studio,
    Lossless,
}

impl Quality {
    pub const ALL: [Quality; 5] = [
        Quality::Compact,
        Quality::Balanced,
        Quality::High,
        Quality::Studio,
        Quality::Lossless,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Quality::Compact => "Compact",
            Quality::Balanced => "Balanced",
            Quality::High => "High",
            Quality::Studio => "Studio",
            Quality::Lossless => "Lossless",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Quality::Compact => "Smallest files · CRF 26",
            Quality::Balanced => "Great everyday quality · CRF 22",
            Quality::High => "Crisp text and UI · CRF 18",
            Quality::Studio => "Near-master quality · CRF 14",
            Quality::Lossless => "Pixel-perfect H.264 · QP 0",
        }
    }

    /// Constant rate factor for software encoders.
    pub fn crf(self) -> u32 {
        match self {
            Quality::Compact => 26,
            Quality::Balanced => 22,
            Quality::High => 18,
            Quality::Studio => 14,
            Quality::Lossless => 0,
        }
    }

    pub fn x264_preset(self) -> &'static str {
        match self {
            Quality::Compact => "veryfast",
            Quality::Balanced => "veryfast",
            Quality::High => "fast",
            Quality::Studio => "medium",
            Quality::Lossless => "ultrafast",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Quality::Compact => "compact",
            Quality::Balanced => "balanced",
            Quality::High => "high",
            Quality::Studio => "studio",
            Quality::Lossless => "lossless",
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        match input.trim().to_ascii_lowercase().as_str() {
            "compact" | "low" => Ok(Quality::Compact),
            "balanced" | "medium" => Ok(Quality::Balanced),
            "high" => Ok(Quality::High),
            "studio" | "max" => Ok(Quality::Studio),
            "lossless" => Ok(Quality::Lossless),
            other => Err(format!(
                "unknown quality '{other}' (use compact, balanced, high, studio or lossless)"
            )),
        }
    }
}

/// Output container/codec family.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum Container {
    Mp4,
    Mkv,
    Webm,
}

impl Container {
    pub const ALL: [Container; 3] = [Container::Mp4, Container::Mkv, Container::Webm];

    pub fn label(self) -> &'static str {
        match self {
            Container::Mp4 => "MP4",
            Container::Mkv => "MKV",
            Container::Webm => "WebM",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Container::Mp4 => "mp4",
            Container::Mkv => "mkv",
            Container::Webm => "webm",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Container::Mp4 => "H.264 + AAC · plays everywhere",
            Container::Mkv => "H.264 + AAC · resilient editing format",
            Container::Webm => "VP9 + Opus · open web format",
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        match input.trim().to_ascii_lowercase().as_str() {
            "mp4" => Ok(Container::Mp4),
            "mkv" | "matroska" => Ok(Container::Mkv),
            "webm" => Ok(Container::Webm),
            other => Err(format!("unknown format '{other}' (use mp4, mkv or webm)")),
        }
    }
}

/// Video codec selection. `Auto` follows the container (H.264 for MP4/MKV,
/// VP9 for WebM).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    Auto,
    H264,
    Hevc,
    Vp9,
}

impl VideoCodec {
    pub const ALL: [VideoCodec; 4] = [
        VideoCodec::Auto,
        VideoCodec::H264,
        VideoCodec::Hevc,
        VideoCodec::Vp9,
    ];

    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::Auto => "Auto",
            VideoCodec::H264 => "H.264",
            VideoCodec::Hevc => "HEVC (H.265)",
            VideoCodec::Vp9 => "VP9",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            VideoCodec::Auto => "auto",
            VideoCodec::H264 => "h264",
            VideoCodec::Hevc => "hevc",
            VideoCodec::Vp9 => "vp9",
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        match input.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(VideoCodec::Auto),
            "h264" | "avc" | "x264" => Ok(VideoCodec::H264),
            "hevc" | "h265" | "x265" => Ok(VideoCodec::Hevc),
            "vp9" | "libvpx-vp9" => Ok(VideoCodec::Vp9),
            other => Err(format!("unknown codec '{other}' (use auto, h264, hevc or vp9)")),
        }
    }
}

/// Encoder selection.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum Encoder {
    Auto,
    Software,
    Vaapi,
}

impl Encoder {
    pub const ALL: [Encoder; 3] = [Encoder::Auto, Encoder::Software, Encoder::Vaapi];

    pub fn label(self) -> &'static str {
        match self {
            Encoder::Auto => "Auto",
            Encoder::Software => "Software (x264)",
            Encoder::Vaapi => "Hardware (VAAPI)",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Encoder::Auto => "Best reliability: x264/x265/VP9 software encoding",
            Encoder::Software => "CPU encoding with libx264 / libx265 / libvpx-vp9",
            Encoder::Vaapi => "GPU encoding via VA-API (AMD/Intel); MP4/MKV only",
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        match input.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Encoder::Auto),
            "software" | "x264" | "cpu" => Ok(Encoder::Software),
            "vaapi" | "hardware" | "hw" | "gpu" => Ok(Encoder::Vaapi),
            other => Err(format!("unknown encoder '{other}' (use auto, software or vaapi)")),
        }
    }
}

/// Webcam overlay corner.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum WebcamPosition {
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
}

impl WebcamPosition {
    pub const ALL: [WebcamPosition; 4] = [
        WebcamPosition::BottomRight,
        WebcamPosition::BottomLeft,
        WebcamPosition::TopRight,
        WebcamPosition::TopLeft,
    ];

    pub fn label(self) -> &'static str {
        match self {
            WebcamPosition::BottomRight => "Bottom right",
            WebcamPosition::BottomLeft => "Bottom left",
            WebcamPosition::TopRight => "Top right",
            WebcamPosition::TopLeft => "Top left",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            WebcamPosition::BottomRight => "bottom-right",
            WebcamPosition::BottomLeft => "bottom-left",
            WebcamPosition::TopRight => "top-right",
            WebcamPosition::TopLeft => "top-left",
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        match input.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "bottom-right" | "br" => Ok(WebcamPosition::BottomRight),
            "bottom-left" | "bl" => Ok(WebcamPosition::BottomLeft),
            "top-right" | "tr" => Ok(WebcamPosition::TopRight),
            "top-left" | "tl" => Ok(WebcamPosition::TopLeft),
            other => Err(format!(
                "unknown webcam position '{other}' (use bottom-right, bottom-left, top-right or top-left)"
            )),
        }
    }
}

/// Screenshot file format.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ScreenshotFormat {
    Png,
    Jpeg,
}

impl ScreenshotFormat {
    pub const ALL: [ScreenshotFormat; 2] = [ScreenshotFormat::Png, ScreenshotFormat::Jpeg];

    pub fn label(self) -> &'static str {
        match self {
            ScreenshotFormat::Png => "PNG",
            ScreenshotFormat::Jpeg => "JPEG",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ScreenshotFormat::Png => "png",
            ScreenshotFormat::Jpeg => "jpg",
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        match input.trim().to_ascii_lowercase().as_str() {
            "png" => Ok(ScreenshotFormat::Png),
            "jpg" | "jpeg" => Ok(ScreenshotFormat::Jpeg),
            other => Err(format!("unknown image format '{other}' (use png or jpeg)")),
        }
    }
}

/// All persisted Reelix preferences.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Directory for recordings.
    pub output_dir: PathBuf,
    /// Directory for screenshots.
    pub screenshot_dir: PathBuf,
    /// Recording frame rate.
    pub fps: u32,
    /// Quality preset.
    pub quality: Quality,
    /// Output container / codec family.
    pub container: Container,
    /// Video codec preference.
    pub video_codec: VideoCodec,
    /// Encoder preference.
    pub encoder: Encoder,
    /// Capture the mouse pointer in recordings (X11).
    pub capture_cursor: bool,
    /// Mix desktop audio into recordings.
    pub record_system_audio: bool,
    /// PulseAudio/PipeWire source for desktop audio; `None` auto-selects the first monitor.
    pub system_audio_source: Option<String>,
    /// Mix a microphone into recordings.
    pub record_microphone: bool,
    /// PulseAudio/PipeWire microphone source; `None` auto-selects the first non-monitor input.
    pub microphone_source: Option<String>,
    /// Overlay a webcam feed on recordings.
    pub webcam_enabled: bool,
    /// V4L2 device path; `None` auto-selects the first `/dev/video*` capture device.
    pub webcam_device: Option<String>,
    /// Webcam overlay corner.
    pub webcam_position: WebcamPosition,
    /// Webcam overlay width in pixels.
    pub webcam_width: u32,
    /// Countdown before a recording starts.
    pub countdown_secs: u8,
    /// Default screenshot file format.
    pub screenshot_format: ScreenshotFormat,
    /// JPEG export quality (40–100).
    pub jpeg_quality: u8,
    /// Copy new screenshots to the clipboard automatically.
    pub copy_screenshot_to_clipboard: bool,
    /// Open the annotation editor after taking a screenshot in the GUI.
    pub auto_open_editor: bool,
    /// Default annotation color (`#RRGGBB`).
    pub annotation_color: String,
    /// Default annotation stroke width in image pixels.
    pub annotation_width: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            output_dir: util::default_recording_dir(),
            screenshot_dir: util::default_screenshot_dir(),
            fps: 60,
            quality: Quality::High,
            container: Container::Mp4,
            video_codec: VideoCodec::Auto,
            encoder: Encoder::Auto,
            capture_cursor: true,
            record_system_audio: true,
            system_audio_source: None,
            record_microphone: false,
            microphone_source: None,
            webcam_enabled: false,
            webcam_device: None,
            webcam_position: WebcamPosition::BottomRight,
            webcam_width: 360,
            countdown_secs: 3,
            screenshot_format: ScreenshotFormat::Png,
            jpeg_quality: 92,
            copy_screenshot_to_clipboard: true,
            auto_open_editor: true,
            annotation_color: "#FF6B57".to_string(),
            annotation_width: 4.0,
        }
    }
}

impl Config {
    /// Clamp every field into a supported range, fixing any hand-edited values.
    pub fn sanitize(&mut self) {
        let defaults = Config::default();
        self.fps = self.fps.clamp(FPS_MIN, FPS_MAX);
        self.webcam_width = self.webcam_width.clamp(WEBCAM_WIDTH_MIN, WEBCAM_WIDTH_MAX);
        self.webcam_width = (self.webcam_width / 2) * 2;
        self.jpeg_quality = self.jpeg_quality.clamp(JPEG_QUALITY_MIN, JPEG_QUALITY_MAX);
        self.countdown_secs = self.countdown_secs.min(COUNTDOWN_MAX);
        if !self.annotation_width.is_finite() {
            self.annotation_width = defaults.annotation_width;
        }
        self.annotation_width = self
            .annotation_width
            .clamp(ANNOTATION_WIDTH_MIN, ANNOTATION_WIDTH_MAX);
        if parse_hex_rgb(&self.annotation_color).is_none() {
            self.annotation_color = defaults.annotation_color;
        } else if let Some(rgb) = parse_hex_rgb(&self.annotation_color) {
            self.annotation_color = util::hex_rgb(rgb);
        }
        if self.output_dir.as_os_str().is_empty() {
            self.output_dir = defaults.output_dir;
        }
        if self.screenshot_dir.as_os_str().is_empty() {
            self.screenshot_dir = defaults.screenshot_dir;
        }
        // Keep the container/codec/encoder combination encodable.
        if self.container == Container::Webm {
            // WebM is VP9 + Opus in Reelix; VAAPI and HEVC are not wired to it.
            if self.video_codec == VideoCodec::Hevc {
                self.video_codec = VideoCodec::Auto;
            }
            if self.encoder == Encoder::Vaapi {
                self.encoder = Encoder::Auto;
            }
        } else if self.video_codec == VideoCodec::Vp9 {
            // VP9 is offered only through the WebM container.
            self.video_codec = VideoCodec::Auto;
        }
        if self.encoder == Encoder::Vaapi && self.video_codec == VideoCodec::Vp9 {
            self.video_codec = VideoCodec::Auto;
        }
        if self
            .system_audio_source
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            self.system_audio_source = None;
        }
        if self
            .microphone_source
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            self.microphone_source = None;
        }
        if self.webcam_device.as_deref().is_some_and(|s| s.trim().is_empty()) {
            self.webcam_device = None;
        }
    }

    /// Load from an explicit path; a missing file yields defaults.
    pub fn load_from(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Ok(Config::default());
        }
        let text =
            fs::read_to_string(path).map_err(|e| ConfigError::Io(path.to_path_buf(), e.to_string()))?;
        let mut config: Config =
            toml::from_str(&text).map_err(|e| ConfigError::Parse(path.to_path_buf(), e.to_string()))?;
        config.sanitize();
        Ok(config)
    }

    /// Save to an explicit path, creating parent directories.
    pub fn save_to(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| ConfigError::Io(parent.to_path_buf(), e.to_string()))?;
        }
        let mut clean = self.clone();
        clean.sanitize();
        let body = toml::to_string_pretty(&clean).map_err(|e| ConfigError::Serialize(e.to_string()))?;
        let header = "# Reelix configuration — edit in the app or with care.\n# Paths support a leading ~ for your home directory.\n";
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, format!("{header}{body}"))
            .map_err(|e| ConfigError::Io(tmp.clone(), e.to_string()))?;
        fs::rename(&tmp, path).map_err(|e| ConfigError::Io(path.to_path_buf(), e.to_string()))?;
        Ok(())
    }

    /// Load the default config file or fall back to defaults with a warning.
    pub fn load_or_default() -> (Self, Option<String>) {
        let path = util::config_path();
        match Config::load_from(&path) {
            Ok(config) => (config, None),
            Err(err) => (Config::default(), Some(format!("{} — using defaults", err))),
        }
    }

    /// Save to the default config file.
    pub fn save(&self) -> Result<(), ConfigError> {
        self.save_to(&util::config_path())
    }

    /// Resolve a configured directory, expanding a leading `~`.
    pub fn resolved_dir(path: &Path) -> PathBuf {
        util::expand_tilde(&path.to_string_lossy())
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io(PathBuf, String),
    Parse(PathBuf, String),
    Serialize(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(path, err) => write!(f, "cannot access config {}: {err}", path.display()),
            ConfigError::Parse(path, err) => write!(f, "invalid config {}: {err}", path.display()),
            ConfigError::Serialize(err) => write!(f, "cannot encode config: {err}"),
        }
    }
}

impl std::error::Error for ConfigError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("reelix-config-test-{}-{}.toml", tag, std::process::id()))
    }

    #[test]
    fn defaults_are_sensible() {
        let c = Config::default();
        assert_eq!(c.fps, 60);
        assert_eq!(c.quality, Quality::High);
        assert_eq!(c.container, Container::Mp4);
        assert_eq!(c.encoder, Encoder::Auto);
        assert!(c.capture_cursor && c.record_system_audio && !c.record_microphone);
        assert!(!c.webcam_enabled);
        assert_eq!(c.webcam_width, 360);
        assert!(c.output_dir.ends_with("Videos/Reelix"));
        assert!(c.screenshot_dir.ends_with("Pictures/Reelix"));
        assert_eq!(c.annotation_color, "#FF6B57");
        let mut clean = c.clone();
        clean.sanitize();
        assert_eq!(clean, c);
    }

    #[test]
    fn round_trip_preserves_non_defaults() {
        let path = temp_config_path("roundtrip");
        let _ = fs::remove_file(&path);
        let mut c = Config {
            fps: 30,
            quality: Quality::Studio,
            container: Container::Webm,
            encoder: Encoder::Software,
            video_codec: VideoCodec::Hevc,
            capture_cursor: false,
            system_audio_source: Some("alsa_output.usb.monitor".into()),
            record_microphone: true,
            microphone_source: Some("alsa_input.usb".into()),
            webcam_enabled: true,
            webcam_device: Some("/dev/video2".into()),
            webcam_position: WebcamPosition::TopLeft,
            webcam_width: 480,
            countdown_secs: 5,
            screenshot_format: ScreenshotFormat::Jpeg,
            jpeg_quality: 85,
            annotation_color: "#00c2a8".into(),
            annotation_width: 8.0,
            ..Config::default()
        };
        c.save_to(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("quality = \"studio\""));
        assert!(text.contains("container = \"webm\""));
        assert!(text.contains("webcam_position = \"top-left\""));
        let loaded = Config::load_from(&path).unwrap();
        assert_eq!(loaded.fps, 30);
        assert_eq!(loaded.quality, Quality::Studio);
        assert_eq!(loaded.container, Container::Webm);
        assert_eq!(
            loaded.video_codec,
            VideoCodec::Auto,
            "HEVC is normalized for WebM"
        );
        assert!(!loaded.capture_cursor);
        assert_eq!(
            loaded.system_audio_source.as_deref(),
            Some("alsa_output.usb.monitor")
        );
        assert_eq!(loaded.microphone_source.as_deref(), Some("alsa_input.usb"));
        assert_eq!(loaded.webcam_position, WebcamPosition::TopLeft);
        assert_eq!(loaded.annotation_color, "#00C2A8");
        c.video_codec = VideoCodec::Auto;
        c.annotation_color = "#00C2A8".to_string();
        assert_eq!(loaded, c);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn missing_file_is_default() {
        let path = temp_config_path("missing");
        let _ = fs::remove_file(&path);
        assert_eq!(Config::load_from(&path).unwrap(), Config::default());
    }

    #[test]
    fn invalid_toml_is_an_error() {
        let path = temp_config_path("invalid");
        fs::write(&path, "fps = [not valid").unwrap();
        assert!(matches!(Config::load_from(&path), Err(ConfigError::Parse(_, _))));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn partial_and_unknown_keys_use_defaults() {
        let path = temp_config_path("partial");
        fs::write(&path, "fps = 24\nfuture_option = true\n").unwrap();
        let c = Config::load_from(&path).unwrap();
        assert_eq!(c.fps, 24);
        assert_eq!(c.quality, Config::default().quality);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn sanitize_clamps_out_of_range_values() {
        let path = temp_config_path("clamp");
        fs::write(
            &path,
            r##"
fps = 500
webcam_width = 9999
jpeg_quality = 5
countdown_secs = 200
annotation_color = "not-a-color"
annotation_width = 0.1
encoder = "vaapi"
container = "webm"
system_audio_source = "   "
"##,
        )
        .unwrap();
        let c = Config::load_from(&path).unwrap();
        assert_eq!(c.fps, FPS_MAX);
        assert_eq!(c.webcam_width, WEBCAM_WIDTH_MAX);
        assert_eq!(c.jpeg_quality, JPEG_QUALITY_MIN);
        assert_eq!(c.countdown_secs, COUNTDOWN_MAX);
        assert_eq!(c.annotation_color, "#FF6B57");
        assert_eq!(c.annotation_width, ANNOTATION_WIDTH_MIN);
        assert_eq!(c.encoder, Encoder::Auto, "VAAPI + WebM falls back to Auto");
        assert_eq!(c.system_audio_source, None);
        // VideoCodec parsing
        assert_eq!(VideoCodec::parse("H265").unwrap(), VideoCodec::Hevc);
        assert!(VideoCodec::parse("mpeg2").is_err());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn enum_parsing_accepts_aliases_and_rejects_garbage() {
        assert_eq!(Quality::parse("STUDIO").unwrap(), Quality::Studio);
        assert_eq!(Quality::parse("low").unwrap(), Quality::Compact);
        assert!(Quality::parse("ultra").is_err());
        assert_eq!(Container::parse("Matroska").unwrap(), Container::Mkv);
        assert!(Container::parse("avi").is_err());
        assert_eq!(Encoder::parse("gpu").unwrap(), Encoder::Vaapi);
        assert!(Encoder::parse("magic").is_err());
        assert_eq!(
            WebcamPosition::parse("top_left").unwrap(),
            WebcamPosition::TopLeft
        );
        assert_eq!(ScreenshotFormat::parse("JPG").unwrap(), ScreenshotFormat::Jpeg);
        assert!(ScreenshotFormat::parse("bmp").is_err());
    }

    #[test]
    fn quality_and_container_tables_are_consistent() {
        assert!(Quality::ALL.iter().any(|q| q.key() == "lossless" && q.crf() == 0));
        for c in Container::ALL {
            assert!(Container::parse(c.extension()).is_ok());
            assert!(!c.label().is_empty() && !c.detail().is_empty());
        }
    }
}
