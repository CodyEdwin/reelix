//! Pure FFmpeg argument planning for X11 recordings.
//!
//! The plan is a deterministic `Vec<String>` so it can be unit-tested without
//! spawning FFmpeg. `RecordingSession` executes plans and owns pause/resume.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use crate::config::{Container, Encoder, Quality, VideoCodec, WebcamPosition};
use crate::geometry::Rect;
use crate::util;

pub const DEFAULT_WEBCAM_MARGIN: u32 = 24;

/// Webcam picture-in-picture overlay settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebcamOverlay {
    pub device: String,
    pub position: WebcamPosition,
    /// Output width of the overlay in pixels (clamped to 160–960 and rounded down to even).
    pub width: u32,
    /// Distance from the screen edges in pixels.
    pub margin: u32,
}

impl WebcamOverlay {
    pub fn new(device: impl Into<String>, position: WebcamPosition, width: u32) -> Self {
        Self {
            device: device.into(),
            position,
            width,
            margin: DEFAULT_WEBCAM_MARGIN,
        }
    }
}

/// Everything needed to build a recording command.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordRequest {
    /// X11 display, e.g. `:0.0`.
    pub display: String,
    /// Region of the virtual screen to capture.
    pub region: Rect,
    pub fps: u32,
    pub quality: Quality,
    pub container: Container,
    pub video_codec: VideoCodec,
    pub encoder: Encoder,
    pub capture_cursor: bool,
    /// PulseAudio/PipeWire monitor source name.
    pub system_audio: Option<String>,
    /// PulseAudio/PipeWire microphone source name.
    pub microphone: Option<String>,
    pub webcam: Option<WebcamOverlay>,
    pub output: PathBuf,
    /// Stop automatically after this much active (un-paused) recording time.
    pub duration: Option<Duration>,
    /// DRM render node used when `encoder` is `Vaapi`.
    pub vaapi_device: PathBuf,
}

impl RecordRequest {
    /// Baseline request: 60 FPS H.264 MP4 at High quality, cursor captured, no audio.
    pub fn new(output: PathBuf, display: impl Into<String>, region: Rect) -> Self {
        Self {
            display: display.into(),
            region,
            fps: 60,
            quality: Quality::High,
            container: Container::Mp4,
            video_codec: VideoCodec::Auto,
            encoder: Encoder::Auto,
            capture_cursor: true,
            system_audio: None,
            microphone: None,
            webcam: None,
            output,
            duration: None,
            vaapi_device: PathBuf::from("/dev/dri/renderD128"),
        }
    }

    /// The concrete codec after resolving `Auto` against the container.
    pub fn resolved_codec(&self) -> Result<ResolvedCodec, PlanError> {
        match (self.video_codec, self.container) {
            (VideoCodec::Auto, Container::Webm) | (VideoCodec::Vp9, Container::Webm) => {
                Ok(ResolvedCodec::Vp9)
            }
            (VideoCodec::Auto, Container::Mp4 | Container::Mkv)
            | (VideoCodec::H264, Container::Mp4 | Container::Mkv) => Ok(ResolvedCodec::H264),
            (VideoCodec::Hevc, Container::Mp4 | Container::Mkv) => Ok(ResolvedCodec::Hevc),
            (VideoCodec::Hevc, Container::Webm) => Err(PlanError::Invalid(
                "HEVC is not supported in WebM — use MP4/MKV or choose H.264/VP9".into(),
            )),
            (VideoCodec::Vp9, Container::Mp4 | Container::Mkv) => Err(PlanError::Invalid(
                "VP9 is only offered in the WebM container".into(),
            )),
            (VideoCodec::H264, Container::Webm) => Err(PlanError::Invalid(
                "WebM uses VP9 — choose Auto/VP9 or use MP4/MKV for H.264".into(),
            )),
        }
    }
}

/// The actual video codec encoded by a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedCodec {
    H264,
    Hevc,
    Vp9,
}

impl ResolvedCodec {
    pub fn label(self) -> &'static str {
        match self {
            ResolvedCodec::H264 => "H.264",
            ResolvedCodec::Hevc => "HEVC",
            ResolvedCodec::Vp9 => "VP9",
        }
    }
}

/// A ready-to-run FFmpeg invocation.
#[derive(Clone, Debug, PartialEq)]
pub struct FfmpegPlan {
    pub program: String,
    /// Full argument vector including the output path as the final element.
    pub args: Vec<String>,
    pub output: PathBuf,
    pub container: Container,
    pub resolved_codec: ResolvedCodec,
    pub uses_vaapi: bool,
}

impl FfmpegPlan {
    /// Clone this plan and redirect its output to `new_output` (used for
    /// pause/resume segments and concatenation).
    pub fn for_output(&self, new_output: PathBuf) -> Self {
        let mut args = self.args.clone();
        if let Some(last) = args.last_mut() {
            *last = util::os_to_string(new_output.as_os_str());
        }
        Self {
            args,
            output: new_output,
            ..self.clone()
        }
    }

    /// Shell-ish rendering for logs and `--dry-run` output (single-quoted where needed).
    pub fn command_line(&self) -> String {
        let mut line = shell_quote(&self.program);
        for arg in &self.args {
            line.push(' ');
            line.push_str(&shell_quote(arg));
        }
        line
    }
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=+,@%".contains(c))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    Invalid(String),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlanError::Invalid(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for PlanError {}

/// Build the FFmpeg invocation for a recording request.
///
/// Pause/resume is handled by [`crate::record::session::RecordingSession`], which
/// executes this plan per segment and concatenates segments losslessly.
pub fn build_plan(request: &RecordRequest, ffmpeg_program: &str) -> Result<FfmpegPlan, PlanError> {
    if request.region.is_empty() {
        return Err(PlanError::Invalid(
            "capture region has zero width or height".into(),
        ));
    }
    if request.fps == 0 || request.fps > 120 {
        return Err(PlanError::Invalid(format!(
            "fps must be between 1 and 120, got {}",
            request.fps
        )));
    }
    if request.output.as_os_str().is_empty() {
        return Err(PlanError::Invalid("output path is empty".into()));
    }
    if let Some(cam) = &request.webcam
        && cam.device.trim().is_empty()
    {
        return Err(PlanError::Invalid("webcam device path is empty".into()));
    }
    let codec = request.resolved_codec()?;
    let uses_vaapi = request.encoder == Encoder::Vaapi;
    if uses_vaapi {
        if request.container == Container::Webm {
            return Err(PlanError::Invalid(
                "Hardware VAAPI encoding supports MP4 and MKV only — switch to Auto/Software or MP4".into(),
            ));
        }
        if codec == ResolvedCodec::Vp9 {
            return Err(PlanError::Invalid(
                "VAAPI encoding supports H.264 and HEVC only".into(),
            ));
        }
        if request.quality == Quality::Lossless {
            return Err(PlanError::Invalid(
                "Lossless quality requires software encoding — choose Studio or lower for VAAPI".into(),
            ));
        }
        if request.vaapi_device.as_os_str().is_empty() {
            return Err(PlanError::Invalid("VAAPI render node path is empty".into()));
        }
    }
    let output_str = util::os_to_string(request.output.as_os_str());
    if output_str.trim().is_empty() {
        return Err(PlanError::Invalid("output path is empty".into()));
    }

    let mut args: Vec<String> = Vec::new();
    push_args(&mut args, &["-hide_banner", "-loglevel", "error", "-y"]);
    if uses_vaapi {
        push_args(&mut args, &["-vaapi_device"]);
        args.push(util::os_to_string(request.vaapi_device.as_os_str()));
    }

    // Input 0: X11 display (x11grab).
    push_args(&mut args, &["-f", "x11grab", "-framerate"]);
    args.push(request.fps.to_string());
    push_args(&mut args, &["-video_size"]);
    args.push(format!("{}x{}", request.region.width, request.region.height));
    push_args(
        &mut args,
        &["-draw_mouse", if request.capture_cursor { "1" } else { "0" }],
    );
    push_args(&mut args, &["-i"]);
    args.push(x11grab_input(&request.display, request.region));

    // Input 1 (optional): webcam through V4L2. FFmpeg negotiates its native mode.
    if let Some(cam) = &request.webcam {
        push_args(&mut args, &["-f", "v4l2", "-i"]);
        args.push(cam.device.clone());
    }

    // Audio inputs follow the video inputs so index math stays simple and explicit.
    let mut next_input = 1u32 + u32::from(request.webcam.is_some());
    let mut system_audio_index = None;
    let mut microphone_index = None;
    if let Some(source) = &request.system_audio {
        push_args(&mut args, &["-f", "pulse", "-i"]);
        args.push(source.clone());
        system_audio_index = Some(next_input);
        next_input += 1;
    }
    if let Some(source) = &request.microphone {
        push_args(&mut args, &["-f", "pulse", "-i"]);
        args.push(source.clone());
        microphone_index = Some(next_input);
    }

    // Filter graph: webcam overlay -> optional VAAPI upload for video; amix for two audio inputs.
    let mut filters: Vec<String> = Vec::new();
    let mut video_label: Option<String> = None;

    if let Some(cam) = &request.webcam {
        let width = webcam_width(cam.width);
        let margin = cam.margin;
        let (x, y) = overlay_xy(cam.position, margin);
        filters.push(format!("[1:v]scale={width}:-2[wc]"));
        filters.push(format!("[0:v][wc]overlay={x}:{y}[vbase]"));
        video_label = Some("vbase".to_string());
    }

    if uses_vaapi {
        let input = match &video_label {
            Some(label) => format!("[{label}]"),
            None => "[0:v]".to_string(),
        };
        filters.push(format!("{input}format=nv12,hwupload[vout]"));
        video_label = Some("vout".to_string());
    }

    let audio_label = match (system_audio_index, microphone_index) {
        (Some(system), Some(mic)) => {
            filters.push(format!(
                "[{system}:a][{mic}:a]amix=inputs=2:duration=longest:dropout_transition=0:normalize=0[aout]"
            ));
            Some("aout".to_string())
        }
        _ => None,
    };

    if !filters.is_empty() {
        push_args(&mut args, &["-filter_complex"]);
        args.push(filters.join(";"));
    }

    // Video map.
    push_args(&mut args, &["-map"]);
    match &video_label {
        Some(label) => args.push(format!("[{label}]")),
        None => args.push("0:v".to_string()),
    }

    // Audio map.
    match (&audio_label, system_audio_index.or(microphone_index)) {
        (Some(label), _) => {
            push_args(&mut args, &["-map"]);
            args.push(format!("[{label}]"));
        }
        (None, Some(index)) => {
            push_args(&mut args, &["-map"]);
            args.push(format!("{index}:a"));
        }
        (None, None) => push_args(&mut args, &["-an"]),
    }

    // Video encoder.
    if uses_vaapi {
        let encoder = match codec {
            ResolvedCodec::H264 => "h264_vaapi",
            ResolvedCodec::Hevc => "hevc_vaapi",
            ResolvedCodec::Vp9 => unreachable!("rejected above"),
        };
        push_args(&mut args, &["-c:v", encoder, "-qp"]);
        args.push(vaapi_qp(request.quality).to_string());
    } else {
        match codec {
            ResolvedCodec::H264 => {
                push_args(
                    &mut args,
                    &[
                        "-c:v",
                        "libx264",
                        "-preset",
                        request.quality.x264_preset(),
                        "-crf",
                    ],
                );
                args.push(request.quality.crf().to_string());
            }
            ResolvedCodec::Hevc => {
                let preset = match request.quality {
                    Quality::Compact | Quality::Balanced => "veryfast",
                    Quality::High | Quality::Lossless => "fast",
                    Quality::Studio => "medium",
                };
                push_args(&mut args, &["-c:v", "libx265", "-preset", preset, "-crf"]);
                args.push(request.quality.crf().to_string());
                push_args(&mut args, &["-x265-params", "log-level=error"]);
                if request.container == Container::Mp4 {
                    push_args(&mut args, &["-tag:v", "hvc1"]);
                }
            }
            ResolvedCodec::Vp9 => {
                push_args(
                    &mut args,
                    &["-c:v", "libvpx-vp9", "-b:v", "0", "-deadline", "good"],
                );
                let cpu_used = match request.quality {
                    Quality::Compact | Quality::Balanced => "5",
                    Quality::High => "3",
                    Quality::Studio | Quality::Lossless => "2",
                };
                push_args(&mut args, &["-cpu-used", cpu_used, "-row-mt", "1"]);
                if request.quality == Quality::Lossless {
                    push_args(&mut args, &["-lossless", "1"]);
                } else {
                    push_args(&mut args, &["-crf"]);
                    args.push(request.quality.crf().to_string());
                }
            }
        }
        push_args(&mut args, &["-pix_fmt", "yuv420p"]);
    }

    // Audio encoder.
    if system_audio_index.is_some() || microphone_index.is_some() {
        match request.container {
            Container::Webm => push_args(&mut args, &["-c:a", "libopus", "-b:a", "160k", "-ar", "48000"]),
            Container::Mp4 | Container::Mkv => {
                push_args(&mut args, &["-c:a", "aac", "-b:a", "192k", "-ar", "48000"])
            }
        }
    }

    // Container-specific muxing options.
    if request.container == Container::Mp4 {
        push_args(&mut args, &["-movflags", "+faststart"]);
    }

    args.push(output_str);

    Ok(FfmpegPlan {
        program: ffmpeg_program.to_string(),
        args,
        output: request.output.clone(),
        container: request.container,
        resolved_codec: codec,
        uses_vaapi,
    })
}

fn push_args(args: &mut Vec<String>, items: &[&str]) {
    args.extend(items.iter().map(|s| (*s).to_string()));
}

/// Clamp webcam overlay width to the supported range and make it even.
pub fn webcam_width(width: u32) -> u32 {
    let clamped = width.clamp(160, 960);
    (clamped / 2) * 2
}

/// Overlay expressions for each corner; `W`/`H` are the main video dimensions
/// and `w`/`h` the scaled webcam dimensions in FFmpeg's overlay filter.
pub fn overlay_xy(position: WebcamPosition, margin: u32) -> (String, String) {
    match position {
        WebcamPosition::BottomRight => (format!("W-w-{margin}"), format!("H-h-{margin}")),
        WebcamPosition::BottomLeft => (format!("{margin}"), format!("H-h-{margin}")),
        WebcamPosition::TopRight => (format!("W-w-{margin}"), format!("{margin}")),
        WebcamPosition::TopLeft => (format!("{margin}"), format!("{margin}")),
    }
}

/// Make sure the X11 display has an explicit screen number and append the
/// region offset. `:0` becomes `:0.0+10,20`.
pub fn x11grab_input(display: &str, region: Rect) -> String {
    let trimmed = display.trim();
    let mut normalized = trimmed.to_string();
    if let Some((_, after_colon)) = trimmed.rsplit_once(':')
        && !after_colon.is_empty()
        && !after_colon.contains('.')
    {
        normalized.push_str(".0");
    }
    format!("{normalized}+{},{}", region.x, region.y)
}

fn vaapi_qp(quality: Quality) -> u32 {
    match quality {
        Quality::Compact => 30,
        Quality::Balanced => 26,
        Quality::High => 22,
        Quality::Studio => 18,
        Quality::Lossless => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> RecordRequest {
        let mut req = RecordRequest::new(PathBuf::from("/tmp/out.mp4"), ":0", Rect::new(10, 20, 1280, 720));
        req.fps = 60;
        req
    }

    fn arg_index(args: &[String], needle: &str) -> Option<usize> {
        args.iter().position(|a| a == needle)
    }

    fn value_after(args: &[String], flag: &str) -> Option<String> {
        arg_index(args, flag).and_then(|i| args.get(i + 1).cloned())
    }

    fn count(args: &[String], needle: &str) -> usize {
        args.iter().filter(|a| a.as_str() == needle).count()
    }

    #[test]
    fn minimal_mp4_plan_is_well_formed() {
        let plan = build_plan(&base(), "/usr/bin/ffmpeg").unwrap();
        assert_eq!(plan.program, "/usr/bin/ffmpeg");
        assert_eq!(plan.container, Container::Mp4);
        assert_eq!(plan.resolved_codec, ResolvedCodec::H264);
        assert!(!plan.uses_vaapi);
        assert_eq!(plan.output, PathBuf::from("/tmp/out.mp4"));
        let args = &plan.args;
        assert_eq!(args.last().unwrap(), "/tmp/out.mp4");
        assert_eq!(args[0..4], ["-hide_banner", "-loglevel", "error", "-y"]);
        assert_eq!(value_after(args, "-f").as_deref(), Some("x11grab"));
        assert_eq!(value_after(args, "-framerate").as_deref(), Some("60"));
        assert_eq!(value_after(args, "-video_size").as_deref(), Some("1280x720"));
        assert_eq!(value_after(args, "-draw_mouse").as_deref(), Some("1"));
        assert!(args.contains(&":0.0+10,20".to_string()));
        assert_eq!(value_after(args, "-c:v").as_deref(), Some("libx264"));
        assert_eq!(value_after(args, "-preset").as_deref(), Some("fast"));
        assert_eq!(value_after(args, "-crf").as_deref(), Some("18"));
        assert_eq!(value_after(args, "-pix_fmt").as_deref(), Some("yuv420p"));
        assert_eq!(value_after(args, "-movflags").as_deref(), Some("+faststart"));
        assert!(arg_index(args, "-an").is_some());
        assert!(arg_index(args, "-filter_complex").is_none());
        assert!(arg_index(args, "-f pulse").is_none());
        assert_eq!(value_after(args, "-map").as_deref(), Some("0:v"));
        assert_eq!(count(args, "-i"), 1);
        assert!(
            !args.iter().any(|a| a == "-nostdin"),
            "stdin must stay open for graceful q"
        );
        assert!(plan.command_line().contains("-f x11grab"));
    }

    #[test]
    fn quality_presets_change_rate_control() {
        for (quality, crf, preset) in [
            (Quality::Compact, "26", "veryfast"),
            (Quality::Balanced, "22", "veryfast"),
            (Quality::High, "18", "fast"),
            (Quality::Studio, "14", "medium"),
            (Quality::Lossless, "0", "ultrafast"),
        ] {
            let mut req = base();
            req.quality = quality;
            let plan = build_plan(&req, "ffmpeg").unwrap();
            assert_eq!(
                value_after(&plan.args, "-crf").as_deref(),
                Some(crf),
                "{quality:?}"
            );
            assert_eq!(
                value_after(&plan.args, "-preset").as_deref(),
                Some(preset),
                "{quality:?}"
            );
        }
    }

    #[test]
    fn full_plan_with_webcam_and_both_audio_sources() {
        let mut req = base();
        req.fps = 30;
        req.quality = Quality::Studio;
        req.capture_cursor = false;
        req.webcam = Some(WebcamOverlay::new(
            "/dev/video0",
            WebcamPosition::BottomRight,
            360,
        ));
        req.system_audio = Some("alsa_output.sink.monitor".into());
        req.microphone = Some("alsa_input.mic".into());
        let plan = build_plan(&req, "ffmpeg").unwrap();
        let args = &plan.args;
        assert_eq!(count(args, "-i"), 4);
        let inputs: Vec<&String> = args.iter().filter(|a| *a == "-i").collect();
        assert_eq!(inputs.len(), 4);
        assert_eq!(count(args, "-f"), 4, "x11grab, v4l2, 2x pulse");
        let devices: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "-f")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(devices, vec!["x11grab", "v4l2", "pulse", "pulse"]);
        assert!(args.contains(&"/dev/video0".to_string()));
        assert!(args.contains(&"alsa_output.sink.monitor".to_string()));
        assert!(args.contains(&"alsa_input.mic".to_string()));
        assert_eq!(value_after(args, "-draw_mouse").as_deref(), Some("0"));
        let filter = value_after(args, "-filter_complex").unwrap();
        assert!(filter.contains("[1:v]scale=360:-2[wc]"));
        assert!(filter.contains("[0:v][wc]overlay=W-w-24:H-h-24[vbase]"));
        assert!(
            filter
                .contains("[2:a][3:a]amix=inputs=2:duration=longest:dropout_transition=0:normalize=0[aout]")
        );
        let maps: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "-map")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(maps, vec!["[vbase]", "[aout]"]);
        assert_eq!(value_after(args, "-c:v").as_deref(), Some("libx264"));
        assert_eq!(value_after(args, "-c:a").as_deref(), Some("aac"));
        assert_eq!(value_after(args, "-b:a").as_deref(), Some("192k"));
        assert_eq!(value_after(args, "-preset").as_deref(), Some("medium"));
    }

    #[test]
    fn single_audio_sources_map_directly_with_correct_indices() {
        let mut req = base();
        req.system_audio = Some("sys.monitor".into());
        let plan = build_plan(&req, "ffmpeg").unwrap();
        assert_eq!(value_after(&plan.args, "-map").as_deref(), Some("0:v"));
        assert_eq!(plan.args.iter().filter(|a| *a == "-map").count(), 2);
        assert!(plan.args.contains(&"1:a".to_string()));
        assert!(arg_index(&plan.args, "-filter_complex").is_none());
        assert!(arg_index(&plan.args, "-an").is_none());

        // With a webcam, system audio becomes input 2.
        req.webcam = Some(WebcamOverlay::new("/dev/video0", WebcamPosition::TopLeft, 320));
        let plan = build_plan(&req, "ffmpeg").unwrap();
        assert!(plan.args.contains(&"2:a".to_string()));
        assert!(plan.args.contains(&"[vbase]".to_string()));
        let filter = value_after(&plan.args, "-filter_complex").unwrap();
        assert!(filter.contains("overlay=24:24[vbase]"));
        assert!(!filter.contains("amix"));

        // Microphone only, no webcam -> input 1.
        let mut mic_only = base();
        mic_only.microphone = Some("mic".into());
        let plan = build_plan(&mic_only, "ffmpeg").unwrap();
        assert!(plan.args.contains(&"1:a".to_string()));

        // Webcam + mic only -> input 2 for the microphone.
        mic_only.webcam = Some(WebcamOverlay::new("/dev/video0", WebcamPosition::BottomLeft, 320));
        let plan = build_plan(&mic_only, "ffmpeg").unwrap();
        assert!(plan.args.contains(&"2:a".to_string()));
        let filter = value_after(&plan.args, "-filter_complex").unwrap();
        assert!(filter.contains("overlay=24:H-h-24[vbase]"));
    }

    #[test]
    fn webcam_width_is_clamped_even_and_positions_are_exact() {
        assert_eq!(webcam_width(50), 160);
        assert_eq!(webcam_width(361), 360);
        assert_eq!(webcam_width(5000), 960);
        let mut req = base();
        req.webcam = Some(WebcamOverlay::new("/dev/video0", WebcamPosition::TopRight, 361));
        let plan = build_plan(&req, "ffmpeg").unwrap();
        let filter = value_after(&plan.args, "-filter_complex").unwrap();
        assert!(filter.contains("scale=360:-2"));
        assert!(filter.contains("overlay=W-w-24:24[vbase]"));
        req.webcam = Some(WebcamOverlay::new("/dev/video0", WebcamPosition::BottomLeft, 361));
        let plan = build_plan(&req, "ffmpeg").unwrap();
        assert!(
            value_after(&plan.args, "-filter_complex")
                .unwrap()
                .contains("overlay=24:H-h-24[vbase]")
        );
        assert_eq!(
            overlay_xy(WebcamPosition::TopLeft, 16),
            ("16".to_string(), "16".to_string())
        );
    }

    #[test]
    fn webm_uses_vp9_opus_and_lossless_flag() {
        let mut req = base();
        req.container = Container::Webm;
        req.output = PathBuf::from("/tmp/out.webm");
        let plan = build_plan(&req, "ffmpeg").unwrap();
        assert_eq!(plan.resolved_codec, ResolvedCodec::Vp9);
        assert_eq!(value_after(&plan.args, "-c:v").as_deref(), Some("libvpx-vp9"));
        assert_eq!(value_after(&plan.args, "-crf").as_deref(), Some("18"));
        assert_eq!(value_after(&plan.args, "-b:v").as_deref(), Some("0"));
        assert!(arg_index(&plan.args, "-movflags").is_none());
        req.quality = Quality::Lossless;
        req.system_audio = Some("sys.monitor".into());
        let plan = build_plan(&req, "ffmpeg").unwrap();
        assert_eq!(value_after(&plan.args, "-lossless").as_deref(), Some("1"));
        assert!(arg_index(&plan.args, "-crf").is_none());
        assert_eq!(value_after(&plan.args, "-c:a").as_deref(), Some("libopus"));
        assert_eq!(value_after(&plan.args, "-b:a").as_deref(), Some("160k"));
        // Single audio has no filter graph, video maps directly.
        assert!(arg_index(&plan.args, "-filter_complex").is_none());
        assert_eq!(value_after(&plan.args, "-map").as_deref(), Some("0:v"));
    }

    #[test]
    fn hevc_uses_libx265_and_hvc1_tag_for_mp4() {
        let mut req = base();
        req.video_codec = VideoCodec::Hevc;
        let plan = build_plan(&req, "ffmpeg").unwrap();
        assert_eq!(plan.resolved_codec, ResolvedCodec::Hevc);
        assert_eq!(value_after(&plan.args, "-c:v").as_deref(), Some("libx265"));
        assert_eq!(value_after(&plan.args, "-tag:v").as_deref(), Some("hvc1"));
        assert_eq!(
            value_after(&plan.args, "-x265-params").as_deref(),
            Some("log-level=error")
        );
        assert_eq!(value_after(&plan.args, "-preset").as_deref(), Some("fast"));
        req.container = Container::Mkv;
        req.output = PathBuf::from("/tmp/out.mkv");
        let plan = build_plan(&req, "ffmpeg").unwrap();
        assert!(arg_index(&plan.args, "-tag:v").is_none());
        assert!(arg_index(&plan.args, "-movflags").is_none());
        assert_eq!(value_after(&plan.args, "-c:v").as_deref(), Some("libx265"));
    }

    #[test]
    fn invalid_codec_container_combinations_are_rejected() {
        let mut req = base();
        req.container = Container::Webm;
        req.video_codec = VideoCodec::Hevc;
        assert!(
            build_plan(&req, "ffmpeg")
                .unwrap_err()
                .to_string()
                .contains("HEVC")
        );

        let mut req = base();
        req.video_codec = VideoCodec::Vp9;
        assert!(
            build_plan(&req, "ffmpeg")
                .unwrap_err()
                .to_string()
                .contains("VP9")
        );

        let mut req = base();
        req.container = Container::Webm;
        req.video_codec = VideoCodec::H264;
        assert!(
            build_plan(&req, "ffmpeg")
                .unwrap_err()
                .to_string()
                .contains("WebM")
        );

        let mut req = base();
        req.container = Container::Mkv;
        req.video_codec = VideoCodec::Vp9;
        assert!(build_plan(&req, "ffmpeg").is_err());
    }

    #[test]
    fn vaapi_plan_uploads_frames_and_uses_qp() {
        let mut req = base();
        req.encoder = Encoder::Vaapi;
        req.system_audio = Some("sys.monitor".into());
        let plan = build_plan(&req, "ffmpeg").unwrap();
        assert!(plan.uses_vaapi);
        let args = &plan.args;
        assert_eq!(
            value_after(args, "-vaapi_device").as_deref(),
            Some("/dev/dri/renderD128")
        );
        assert!(arg_index(args, "-vaapi_device").unwrap() < arg_index(args, "-i").unwrap());
        let filter = value_after(args, "-filter_complex").unwrap();
        assert_eq!(filter, "[0:v]format=nv12,hwupload[vout]");
        assert_eq!(value_after(args, "-map").as_deref(), Some("[vout]"));
        assert_eq!(value_after(args, "-c:v").as_deref(), Some("h264_vaapi"));
        assert_eq!(value_after(args, "-qp").as_deref(), Some("22"));
        assert!(arg_index(args, "-pix_fmt").is_none());
        assert!(args.contains(&"1:a".to_string()));
        assert_eq!(value_after(args, "-movflags").as_deref(), Some("+faststart"));
    }

    #[test]
    fn vaapi_with_webcam_and_two_audio_sources_chains_filters() {
        let mut req = base();
        req.encoder = Encoder::Vaapi;
        req.video_codec = VideoCodec::Hevc;
        req.quality = Quality::Studio;
        req.webcam = Some(WebcamOverlay::new("/dev/video2", WebcamPosition::TopRight, 320));
        req.system_audio = Some("sys.monitor".into());
        req.microphone = Some("mic".into());
        let plan = build_plan(&req, "ffmpeg").unwrap();
        let filter = value_after(&plan.args, "-filter_complex").unwrap();
        assert!(filter.contains("[1:v]scale=320:-2[wc]"));
        assert!(filter.contains("[0:v][wc]overlay=W-w-24:24[vbase]"));
        assert!(filter.contains("[vbase]format=nv12,hwupload[vout]"));
        assert!(filter.contains("[2:a][3:a]amix="));
        let maps: Vec<&str> = plan
            .args
            .windows(2)
            .filter(|w| w[0] == "-map")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(maps, vec!["[vout]", "[aout]"]);
        assert_eq!(value_after(&plan.args, "-c:v").as_deref(), Some("hevc_vaapi"));
        assert_eq!(value_after(&plan.args, "-qp").as_deref(), Some("18"));
    }

    #[test]
    fn vaapi_rejects_lossless_value_and_webm() {
        let mut req = base();
        req.encoder = Encoder::Vaapi;
        req.quality = Quality::Lossless;
        assert!(
            build_plan(&req, "ffmpeg")
                .unwrap_err()
                .to_string()
                .contains("Lossless")
        );
        let mut req = base();
        req.encoder = Encoder::Vaapi;
        req.container = Container::Webm;
        req.output = PathBuf::from("/tmp/out.webm");
        assert!(
            build_plan(&req, "ffmpeg")
                .unwrap_err()
                .to_string()
                .contains("VAAPI")
        );
    }

    #[test]
    fn request_validation_errors_are_clear() {
        let mut req = base();
        req.region = Rect::new(0, 0, 0, 10);
        assert!(
            build_plan(&req, "ffmpeg")
                .unwrap_err()
                .to_string()
                .contains("region")
        );
        let mut req = base();
        req.fps = 0;
        assert!(
            build_plan(&req, "ffmpeg")
                .unwrap_err()
                .to_string()
                .contains("fps")
        );
        req.fps = 121;
        assert!(build_plan(&req, "ffmpeg").is_err());
        let mut req = base();
        req.output = PathBuf::new();
        assert!(
            build_plan(&req, "ffmpeg")
                .unwrap_err()
                .to_string()
                .contains("output")
        );
        let mut req = base();
        req.webcam = Some(WebcamOverlay::new("   ", WebcamPosition::TopLeft, 320));
        assert!(
            build_plan(&req, "ffmpeg")
                .unwrap_err()
                .to_string()
                .contains("webcam")
        );
    }

    #[test]
    fn x11grab_input_normalizes_display_and_offsets() {
        let r = Rect::new(300, 200, 800, 600);
        assert_eq!(x11grab_input(":0", r), ":0.0+300,200");
        assert_eq!(x11grab_input(":0.1", r), ":0.1+300,200");
        assert_eq!(x11grab_input("localhost:10", r), "localhost:10.0+300,200");
        assert_eq!(x11grab_input(" :1.0 ", Rect::new(0, 0, 10, 10)), ":1.0+0,0");
    }

    #[test]
    fn for_output_redirects_only_output() {
        let plan = build_plan(&base(), "ffmpeg").unwrap();
        let seg = plan.for_output(PathBuf::from("/tmp/seg-1.mp4"));
        assert_eq!(seg.output, PathBuf::from("/tmp/seg-1.mp4"));
        assert_eq!(seg.args.last().unwrap(), "/tmp/seg-1.mp4");
        assert_eq!(seg.args.len(), plan.args.len());
        assert_eq!(
            &seg.args[..plan.args.len() - 1],
            &plan.args[..plan.args.len() - 1]
        );
        assert_eq!(seg.program, plan.program);
        assert_eq!(seg.resolved_codec, plan.resolved_codec);
    }

    #[test]
    fn command_line_quotes_paths_with_spaces() {
        let mut req = base();
        req.output = PathBuf::from("/tmp/My Captures/demo's clip.mp4");
        let plan = build_plan(&req, "ffmpeg").unwrap();
        let line = plan.command_line();
        assert!(line.contains("'/tmp/My Captures/demo'\\''s clip.mp4'"));
        assert!(line.starts_with("ffmpeg -hide_banner"));
        assert_eq!(shell_quote("simple-1.0"), "simple-1.0");
    }
}
