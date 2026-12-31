//! Video Studio core: probing, non-destructive clip projects, aspect crops,
//! title rendering, FFmpeg export planning, background export with progress and
//! cancel, plus frame-command builders for the embedded player.

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use image::{ImageFormat, Rgba, RgbaImage};
use serde_json::Value;

use crate::config::Quality;
use crate::editor::render;
use crate::util;

pub const MAX_TITLE_SIZE_RATIO: f32 = 0.052;
pub const TITLE_MARGIN: u32 = 48;
pub const PREVIEW_MAX_W: u32 = 1024;
pub const PREVIEW_MAX_H: u32 = 576;
const LOG_LIMIT: usize = 12 * 1024;

/// Metadata for a video file, obtained through `ffprobe`.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub duration: f64,
    pub fps: f64,
    pub video_codec: String,
    pub audio_codec: Option<String>,
    pub has_audio: bool,
}

impl VideoInfo {
    pub fn label(&self) -> String {
        format!(
            "{}×{} · {:.0} fps · {}",
            self.width,
            self.height,
            self.fps,
            format_timecode(self.duration)
        )
    }

    pub fn audio_label(&self) -> &str {
        self.audio_codec.as_deref().unwrap_or("no audio")
    }
}

/// Probe a video file with `ffprobe -print_format json`.
pub fn probe_video(path: &Path) -> Result<VideoInfo, String> {
    let ffprobe = util::find_in_path("ffprobe")
        .ok_or_else(|| "ffprobe was not found in PATH (install FFmpeg)".to_string())?;
    let output = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run ffprobe: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "ffprobe could not read {}: {}",
            path.display(),
            util::truncate_chars(stderr.trim(), 300)
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut info = parse_ffprobe_json(&text, path)?;
    info.path = path.to_path_buf();
    Ok(info)
}

/// Parse `ffprobe` JSON into [`VideoInfo`]. Exposed for tests.
pub fn parse_ffprobe_json(json: &str, path: &Path) -> Result<VideoInfo, String> {
    let root: Value = serde_json::from_str(json).map_err(|e| format!("invalid ffprobe JSON: {e}"))?;
    let streams = root["streams"]
        .as_array()
        .ok_or_else(|| "ffprobe output has no streams".to_string())?;
    let video = streams
        .iter()
        .find(|s| {
            s["codec_type"].as_str() == Some("video")
                && s["disposition"]["attached_pic"].as_i64().unwrap_or(0) == 0
        })
        .ok_or_else(|| "no video stream found".to_string())?;
    let width = video["width"].as_u64().unwrap_or(0) as u32;
    let height = video["height"].as_u64().unwrap_or(0) as u32;
    if width == 0 || height == 0 {
        return Err("video stream has no dimensions".to_string());
    }
    let fps = video["avg_frame_rate"]
        .as_str()
        .and_then(parse_fraction)
        .filter(|f| *f > 0.1 && *f < 1000.0)
        .or_else(|| video["r_frame_rate"].as_str().and_then(parse_fraction))
        .unwrap_or(30.0);
    let format_duration = root["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse::<f64>().ok());
    let stream_duration = video["duration"].as_str().and_then(|d| d.parse::<f64>().ok());
    let duration = format_duration
        .or(stream_duration)
        .filter(|d| d.is_finite() && *d > 0.0)
        .unwrap_or(0.0);
    let audio = streams.iter().find(|s| s["codec_type"].as_str() == Some("audio"));
    let audio_codec = audio.and_then(|s| s["codec_name"].as_str()).map(str::to_string);
    Ok(VideoInfo {
        path: path.to_path_buf(),
        width,
        height,
        duration,
        fps,
        video_codec: video["codec_name"].as_str().unwrap_or("unknown").to_string(),
        has_audio: audio.is_some(),
        audio_codec,
    })
}

/// Parse a rational frame rate such as `"30/1"` or `"30000/1001"`.
pub fn parse_fraction(text: &str) -> Option<f64> {
    let (num, den) = text.split_once('/')?;
    let num: f64 = num.parse().ok()?;
    let den: f64 = den.parse().ok()?;
    if den == 0.0 { None } else { Some(num / den) }
}

/// Normalized crop rectangle (fractions of the source frame, 0..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormalizedRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl NormalizedRect {
    pub const fn full() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        }
    }

    pub fn new_clamped(x: f32, y: f32, width: f32, height: f32) -> Self {
        let mut rect = Self { x, y, width, height };
        rect.clamp();
        rect
    }

    /// Clamp into [0,1] while keeping at least a 5% crop in each dimension.
    pub fn clamp(&mut self) {
        if !self.x.is_finite() || !self.y.is_finite() || !self.width.is_finite() || !self.height.is_finite() {
            *self = Self::full();
            return;
        }
        self.width = self.width.clamp(0.05, 1.0);
        self.height = self.height.clamp(0.05, 1.0);
        self.x = self.x.clamp(0.0, 1.0 - self.width);
        self.y = self.y.clamp(0.0, 1.0 - self.height);
    }

    pub fn from_corners(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        let mut rect = Self {
            x: x1.min(x2),
            y: y1.min(y2),
            width: (x2 - x1).abs(),
            height: (y2 - y1).abs(),
        };
        rect.clamp();
        rect
    }

    pub fn is_full(&self) -> bool {
        self.x.abs() < 1e-4
            && self.y.abs() < 1e-4
            && (self.width - 1.0).abs() < 1e-4
            && (self.height - 1.0).abs() < 1e-4
    }

    /// Convert to integer source pixels. Crop width/height are always even so
    /// H.264 yuv420p output is valid.
    pub fn pixels(&self, source_w: u32, source_h: u32) -> CropPixels {
        let mut rect = *self;
        rect.clamp();
        let max_w = make_even(source_w).max(2);
        let max_h = make_even(source_h).max(2);
        let crop_w =
            make_even(((source_w as f32 * rect.width).round() as u32).clamp(2, source_w.max(2))).min(max_w);
        let crop_h =
            make_even(((source_h as f32 * rect.height).round() as u32).clamp(2, source_h.max(2))).min(max_h);
        let max_x = source_w.saturating_sub(crop_w) as i32;
        let max_y = source_h.saturating_sub(crop_h) as i32;
        let x = ((source_w as f32 * rect.x).round() as i32).clamp(0, max_x) as u32;
        let y = ((source_h as f32 * rect.y).round() as i32).clamp(0, max_y) as u32;
        CropPixels {
            x,
            y,
            width: crop_w,
            height: crop_h,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropPixels {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Make a dimension even and at least 2.
pub fn make_even(value: u32) -> u32 {
    let v = value.max(2);
    if v % 2 == 0 { v } else { v - 1 }
}

/// Crop/aspect presets shown as chips in the Video Studio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AspectPreset {
    Original,
    Landscape16x9,
    Portrait9x16,
    Square,
    Classic4x3,
    Custom,
}

impl AspectPreset {
    pub const ALL: [AspectPreset; 5] = [
        AspectPreset::Original,
        AspectPreset::Landscape16x9,
        AspectPreset::Portrait9x16,
        AspectPreset::Square,
        AspectPreset::Classic4x3,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AspectPreset::Original => "Original",
            AspectPreset::Landscape16x9 => "16:9",
            AspectPreset::Portrait9x16 => "9:16",
            AspectPreset::Square => "1:1",
            AspectPreset::Classic4x3 => "4:3",
            AspectPreset::Custom => "Custom crop",
        }
    }

    pub fn ratio(self) -> Option<f32> {
        match self {
            AspectPreset::Original | AspectPreset::Custom => None,
            AspectPreset::Landscape16x9 => Some(16.0 / 9.0),
            AspectPreset::Portrait9x16 => Some(9.0 / 16.0),
            AspectPreset::Square => Some(1.0),
            AspectPreset::Classic4x3 => Some(4.0 / 3.0),
        }
    }

    /// Centered crop for a source of the given dimensions.
    pub fn crop_for(self, source_w: u32, source_h: u32) -> NormalizedRect {
        match self.ratio() {
            None => NormalizedRect::full(),
            Some(target) => {
                let src_aspect = source_w as f32 / source_h.max(1) as f32;
                if (src_aspect - target).abs() < 1e-3 {
                    NormalizedRect::full()
                } else if src_aspect > target {
                    let width = target / src_aspect;
                    NormalizedRect {
                        x: (1.0 - width) / 2.0,
                        y: 0.0,
                        width,
                        height: 1.0,
                    }
                } else {
                    let height = src_aspect / target;
                    NormalizedRect {
                        x: 0.0,
                        y: (1.0 - height) / 2.0,
                        width: 1.0,
                        height,
                    }
                }
            }
        }
    }
}

/// One source range on the project timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub info: VideoInfo,
    pub start: f64,
    pub end: f64,
}

impl Clip {
    pub fn full(info: VideoInfo) -> Self {
        let end = info.duration;
        Self {
            info,
            start: 0.0,
            end,
        }
    }

    pub fn duration(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }

    pub fn name(&self) -> String {
        self.info
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "clip".to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitlePosition {
    Top,
    Center,
    Bottom,
}

impl TitlePosition {
    pub const ALL: [TitlePosition; 3] = [TitlePosition::Top, TitlePosition::Center, TitlePosition::Bottom];

    pub fn label(self) -> &'static str {
        match self {
            TitlePosition::Top => "Top",
            TitlePosition::Center => "Center",
            TitlePosition::Bottom => "Bottom",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TitleOverlay {
    pub enabled: bool,
    pub text: String,
    pub position: TitlePosition,
}

impl Default for TitleOverlay {
    fn default() -> Self {
        Self {
            enabled: false,
            text: String::new(),
            position: TitlePosition::Bottom,
        }
    }
}

impl TitleOverlay {
    pub fn active(&self) -> bool {
        self.enabled && !self.text.trim().is_empty()
    }
}

/// The complete non-destructive edit project.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoProject {
    pub clips: Vec<Clip>,
    pub crop: NormalizedRect,
    pub aspect: AspectPreset,
    pub title: TitleOverlay,
    pub mute: bool,
    pub volume: f32,
    pub quality: Quality,
    pub fps: u32,
}

impl VideoProject {
    pub fn new(info: VideoInfo) -> Self {
        Self {
            clips: vec![Clip::full(info)],
            crop: NormalizedRect::full(),
            aspect: AspectPreset::Original,
            title: TitleOverlay::default(),
            mute: false,
            volume: 1.0,
            quality: Quality::High,
            fps: 30,
        }
    }

    pub fn total_duration(&self) -> f64 {
        self.clips.iter().map(Clip::duration).sum()
    }

    pub fn first_info(&self) -> Option<&VideoInfo> {
        self.clips.first().map(|c| &c.info)
    }

    pub fn any_audio(&self) -> bool {
        !self.mute && self.clips.iter().any(|c| c.info.has_audio)
    }

    /// Output dimensions after the project crop is applied to the first clip
    /// (all clips are normalized to this canvas).
    pub fn output_dimensions(&self) -> Result<(u32, u32), String> {
        let first = self
            .clips
            .first()
            .ok_or_else(|| "The timeline is empty".to_string())?;
        let pixels = self.crop.pixels(first.info.width, first.info.height);
        Ok((pixels.width, pixels.height))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.clips.is_empty() {
            return Err("Add at least one clip to the timeline".to_string());
        }
        for (i, clip) in self.clips.iter().enumerate() {
            if !clip.start.is_finite() || !clip.end.is_finite() {
                return Err(format!("Clip {} has invalid trim values", i + 1));
            }
            if clip.start < 0.0 || clip.end <= clip.start {
                return Err(format!("Clip {} needs an out point after its in point", i + 1));
            }
            if clip.end > clip.info.duration + 0.06 {
                return Err(format!(
                    "Clip {} out point {:.2}s exceeds the source duration {:.2}s",
                    i + 1,
                    clip.end,
                    clip.info.duration
                ));
            }
            if clip.duration() < 0.05 {
                return Err(format!("Clip {} is shorter than 0.05s", i + 1));
            }
        }
        if !(0.04..=1.0).contains(&self.crop.width)
            || !(0.04..=1.0).contains(&self.crop.height)
            || self.crop.x < -1e-4
            || self.crop.y < -1e-4
            || self.crop.x + self.crop.width > 1.0005
            || self.crop.y + self.crop.height > 1.0005
        {
            return Err("Crop rectangle must stay inside the source frame".to_string());
        }
        if !(15..=120).contains(&self.fps) {
            return Err("Export FPS must be between 15 and 120".to_string());
        }
        if !self.volume.is_finite() || !(0.0..=2.0).contains(&self.volume) {
            return Err("Volume must be between 0% and 200%".to_string());
        }
        Ok(())
    }

    /// Set an aspect preset relative to the first clip's source dimensions.
    pub fn set_aspect(&mut self, preset: AspectPreset) -> Result<(), String> {
        let first = self.clips.first().ok_or_else(|| "No clip loaded".to_string())?;
        let (w, h) = (first.info.width, first.info.height);
        if preset != AspectPreset::Custom {
            self.crop = preset.crop_for(w, h);
            self.aspect = preset;
        }
        self.crop.clamp();
        Ok(())
    }

    /// Set a custom crop from normalized coordinates.
    pub fn set_custom_crop(&mut self, rect: NormalizedRect) {
        self.crop = NormalizedRect::new_clamped(rect.x, rect.y, rect.width, rect.height);
        self.aspect = AspectPreset::Custom;
    }

    /// Timeline time → (clip index, seconds into the clip's trimmed range).
    pub fn locate(&self, time: f64) -> (usize, f64) {
        if self.clips.is_empty() {
            return (0, 0.0);
        }
        let mut remaining = time.clamp(0.0, self.total_duration());
        for (i, clip) in self.clips.iter().enumerate() {
            let d = clip.duration();
            if remaining < d || i + 1 == self.clips.len() {
                return (i, remaining.clamp(0.0, d));
            }
            remaining -= d;
        }
        (self.clips.len() - 1, 0.0)
    }

    /// Output-timeline start time of a clip.
    pub fn clip_timeline_start(&self, index: usize) -> f64 {
        self.clips.iter().take(index).map(Clip::duration).sum()
    }

    /// Source time for a timeline position: `(clip index, source start, clip remaining duration)`.
    pub fn source_time_at(&self, timeline_time: f64) -> Option<(usize, f64, f64)> {
        if self.clips.is_empty() {
            return None;
        }
        let (index, local) = self.locate(timeline_time);
        let clip = &self.clips[index];
        Some((index, clip.start + local, (clip.duration() - local).max(0.0)))
    }

    /// Trim a clip (source seconds, validated).
    pub fn trim_clip(&mut self, index: usize, start: f64, end: f64) -> Result<(), String> {
        let Some(clip) = self.clips.get_mut(index) else {
            return Err("Clip index out of range".to_string());
        };
        let max_end = clip.info.duration;
        let start = start.clamp(0.0, max_end);
        let end = end.clamp(0.0, max_end);
        if end - start < 0.05 {
            return Err("A clip must stay at least 0.05 seconds long".to_string());
        }
        clip.start = start;
        clip.end = end;
        Ok(())
    }

    /// Split the clip at a project timeline position. Returns the new clip's index.
    pub fn split_at(&mut self, timeline_time: f64) -> Result<usize, String> {
        if self.clips.is_empty() {
            return Err("The timeline is empty".to_string());
        }
        let (index, local) = self.locate(timeline_time);
        let clip = &self.clips[index];
        let split_source = clip.start + local;
        if split_source - clip.start < 0.1 || clip.end - split_source < 0.1 {
            return Err("Move the playhead further inside a clip to split it".to_string());
        }
        let info = clip.info.clone();
        let first = Clip {
            info: info.clone(),
            start: clip.start,
            end: split_source,
        };
        let second = Clip {
            info,
            start: split_source,
            end: clip.end,
        };
        self.clips[index] = first;
        self.clips.insert(index + 1, second);
        Ok(index + 1)
    }

    pub fn remove_clip(&mut self, index: usize) -> Result<(), String> {
        if self.clips.len() <= 1 {
            return Err("Keep at least one clip on the timeline".to_string());
        }
        if index >= self.clips.len() {
            return Err("Clip index out of range".to_string());
        }
        self.clips.remove(index);
        Ok(())
    }

    /// Move a clip to a new index (shifting the others), e.g. reorder.
    pub fn move_clip(&mut self, from: usize, to: usize) -> Result<(), String> {
        if from >= self.clips.len() || to >= self.clips.len() {
            return Err("Clip index out of range".to_string());
        }
        if from == to {
            return Ok(());
        }
        let clip = self.clips.remove(from);
        self.clips.insert(to, clip);
        Ok(())
    }

    pub fn add_clip(&mut self, clip: Clip) {
        self.clips.push(clip);
    }
}

/// Format seconds as `MM:SS.d` (or `HH:MM:SS.d` for long videos).
pub fn format_timecode(seconds: f64) -> String {
    let total_tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let tenths = total_tenths % 10;
    let total_secs = total_tenths / 10;
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}.{tenths}")
    } else {
        format!("{m:02}:{s:02}.{tenths}")
    }
}

// ----------------------------------------------------------------- title PNG

/// Wrap text to lines no wider than `max_width` pixels in the title font.
pub fn wrap_title_lines(text: &str, size_px: f32, max_width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.trim().split('\n') {
        let paragraph = paragraph.trim();
        if paragraph.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if !current.is_empty() && render::measure_text(&candidate, size_px).0 > max_width {
                lines.push(current);
                current = word.to_string();
            } else {
                current = candidate;
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub fn title_font_size(output_height: u32) -> f32 {
    ((output_height as f32 * MAX_TITLE_SIZE_RATIO).clamp(22.0, 84.0)).round()
}

/// Render the title overlay as a transparent RGBA PNG image sized to fit the
/// export canvas. Uses the embedded font, so export never depends on system
/// fonts or drawtext escaping.
pub fn render_title_image(text: &str, output_w: u32, output_h: u32) -> Option<RgbaImage> {
    let text = text.trim();
    if text.is_empty() || output_w < 16 || output_h < 16 {
        return None;
    }
    let font_px = title_font_size(output_h);
    let max_text_w = (output_w as f32 * 0.84).max(60.0);
    let lines = wrap_title_lines(text, font_px, max_text_w);
    let line_height = render::measure_text("Ag", font_px).1;
    let text_w = lines
        .iter()
        .map(|line| render::measure_text(line, font_px).0)
        .fold(0.0f32, f32::max)
        .min(max_text_w);
    let text_h = line_height * lines.len() as f32;
    let pad_x = (font_px * 0.55).round();
    let pad_y = (font_px * 0.34).round();
    let img_w = ((text_w + pad_x * 2.0).ceil() as u32 + 4).min(output_w).max(8);
    let img_h = ((text_h + pad_y * 2.0).ceil() as u32 + 4).min(output_h).max(8);
    let mut image = RgbaImage::from_pixel(img_w, img_h, Rgba([0, 0, 0, 0]));
    render::fill_rounded_rect(
        &mut image,
        1.0,
        1.0,
        (img_w - 2) as f32,
        (img_h - 2) as f32,
        (font_px * 0.42).clamp(8.0, 28.0),
        [8, 10, 16, 182],
    );
    let mut y = pad_y + 2.0;
    for line in &lines {
        let line_w = render::measure_text(line, font_px).0;
        let x = ((img_w as f32 - line_w) / 2.0).max(pad_x * 0.5);
        render::draw_text(&mut image, line, x, y, font_px, [255, 255, 255, 255]);
        y += line_height;
    }
    Some(image)
}

pub fn encode_png(image: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(|e| format!("cannot encode title image: {e}"))?;
    Ok(bytes.into_inner())
}

/// Top-left position of the title image on the export canvas.
pub fn title_overlay_xy(
    position: TitlePosition,
    output_w: u32,
    output_h: u32,
    image_w: u32,
    image_h: u32,
) -> (u32, u32) {
    let x = output_w.saturating_sub(image_w) / 2;
    let y = match position {
        TitlePosition::Top => TITLE_MARGIN,
        TitlePosition::Center => output_h.saturating_sub(image_h) / 2,
        TitlePosition::Bottom => output_h.saturating_sub(image_h + TITLE_MARGIN),
    };
    (x, y)
}

// --------------------------------------------------------------- export plan

/// A fully built FFmpeg export invocation.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoExportPlan {
    pub program: String,
    pub args: Vec<String>,
    pub output: PathBuf,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
    pub clip_count: usize,
}

impl VideoExportPlan {
    pub fn command_line(&self) -> String {
        let mut line = self.program.clone();
        for arg in &self.args {
            line.push(' ');
            if arg.is_empty() || arg.chars().any(|c| c.is_whitespace() || "'\"\\$`".contains(c)) {
                line.push('\'');
                line.push_str(&arg.replace('\'', "'\\''"));
                line.push('\'');
            } else {
                line.push_str(arg);
            }
        }
        line
    }
}

fn push(args: &mut Vec<String>, items: &[&str]) {
    args.extend(items.iter().map(|s| (*s).to_string()));
}

/// Build the filtergraph + encoder arguments for exporting `project` to
/// `output`. `title_png` must point at a PNG made by [`render_title_image`]
/// when the title overlay is active.
pub fn build_export_plan(
    project: &VideoProject,
    output: &Path,
    ffmpeg_program: &str,
    title_png: Option<&Path>,
) -> Result<VideoExportPlan, String> {
    project.validate()?;
    if output.as_os_str().is_empty() {
        return Err("Export output path is empty".to_string());
    }
    if project.title.active() && title_png.is_none() {
        return Err("Title overlay is enabled but no title image was prepared".to_string());
    }
    let (out_w, out_h) = project.output_dimensions()?;
    let fps = project.fps;
    let total: f64 = project.total_duration();
    let has_audio = project.any_audio();
    let clip_count = project.clips.len();

    let mut args: Vec<String> = Vec::new();
    push(
        &mut args,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-nostats",
            "-progress",
            "pipe:1",
        ],
    );

    // One input per clip; input-side -ss/-t gives fast, frame-accurate trims.
    for clip in &project.clips {
        args.push("-ss".into());
        args.push(format!("{:.3}", clip.start));
        args.push("-t".into());
        args.push(format!("{:.3}", clip.duration()));
        args.push("-i".into());
        args.push(util::os_to_string(clip.info.path.as_os_str()));
    }
    let title_input_index = clip_count;
    if project.title.active()
        && let Some(path) = title_png
    {
        push(&mut args, &["-loop", "1", "-framerate"]);
        args.push(fps.to_string());
        args.push("-i".into());
        args.push(util::os_to_string(path.as_os_str()));
    }

    // Filtergraph: normalize each clip → concat → optional title overlay → volume.
    let mut filters: Vec<String> = Vec::new();
    for (i, clip) in project.clips.iter().enumerate() {
        let px = project.crop.pixels(clip.info.width, clip.info.height);
        filters.push(format!(
            "[{i}:v]setpts=PTS-STARTPTS,fps={fps},crop={}:{}:{}:{},scale={out_w}:{out_h}:force_original_aspect_ratio=decrease:flags=lanczos,pad={out_w}:{out_h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,format=yuv420p[v{i}]",
            px.width, px.height, px.x, px.y
        ));
        if has_audio {
            if clip.info.has_audio {
                filters.push(format!(
                    "[{i}:a]asetpts=PTS-STARTPTS,aresample=48000:async=1,aformat=sample_fmts=fltp:channel_layouts=stereo[a{i}]"
                ));
            } else {
                let dur = clip.duration();
                filters.push(format!(
                    "anullsrc=r=48000:cl=stereo,atrim=duration={dur:.3},asetpts=PTS-STARTPTS[a{i}]"
                ));
            }
        }
    }

    let (mut video_label, mut audio_label): (String, Option<String>) = if clip_count == 1 {
        ("v0".to_string(), has_audio.then(|| "a0".to_string()))
    } else {
        let mut chain = String::new();
        for i in 0..clip_count {
            let _ = write!(chain, "[v{i}]");
            if has_audio {
                let _ = write!(chain, "[a{i}]");
            }
        }
        let _ = write!(chain, "concat=n={clip_count}:v=1:a={}", u8::from(has_audio));
        if has_audio {
            chain.push_str("[vcat][acat]");
            filters.push(chain);
            ("vcat".to_string(), Some("acat".to_string()))
        } else {
            chain.push_str("[vcat]");
            filters.push(chain);
            ("vcat".to_string(), None)
        }
    };

    if project.title.active() {
        let title_image = render_title_image(&project.title.text, out_w, out_h)
            .ok_or_else(|| "Title text is empty".to_string())?;
        let (iw, ih) = title_image.dimensions();
        let (x, y) = title_overlay_xy(project.title.position, out_w, out_h, iw, ih);
        filters.push(format!(
            "[{video_label}][{title_input_index}:v]overlay=x={x}:y={y}:enable='between(t,0,{total:.3})'[vout]"
        ));
        video_label = "vout".to_string();
    }

    if let Some(audio) = &audio_label
        && (project.volume - 1.0).abs() > 0.004
    {
        filters.push(format!(
            "[{audio}]volume={:.3}[aout]",
            project.volume.clamp(0.0, 2.0)
        ));
        audio_label = Some("aout".to_string());
    }

    push(&mut args, &["-filter_complex"]);
    args.push(filters.join(";"));
    push(&mut args, &["-map"]);
    args.push(format!("[{video_label}]"));
    if let Some(audio) = &audio_label {
        push(&mut args, &["-map"]);
        args.push(format!("[{audio}]"));
    } else {
        push(&mut args, &["-an"]);
    }

    // H.264/AAC MP4 encode using the shared quality presets.
    push(
        &mut args,
        &[
            "-c:v",
            "libx264",
            "-preset",
            project.quality.x264_preset(),
            "-crf",
        ],
    );
    args.push(project.quality.crf().to_string());
    push(&mut args, &["-pix_fmt", "yuv420p"]);
    if audio_label.is_some() {
        push(
            &mut args,
            &["-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-ac", "2"],
        );
    }
    push(&mut args, &["-t"]);
    args.push(format!("{total:.3}"));
    push(&mut args, &["-movflags", "+faststart"]);
    args.push(util::os_to_string(output.as_os_str()));

    Ok(VideoExportPlan {
        program: ffmpeg_program.to_string(),
        args,
        output: output.to_path_buf(),
        duration: total,
        width: out_w,
        height: out_h,
        has_audio,
        clip_count,
    })
}

/// Create the temporary export workspace and the title PNG (if active), then
/// build the FFmpeg plan. The caller owns and cleans up `work_dir`.
pub fn prepare_export(
    project: &VideoProject,
    output: &Path,
    ffmpeg_program: &str,
) -> Result<(VideoExportPlan, PathBuf), String> {
    project.validate()?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&parent)
        .map_err(|e| format!("cannot create export folder {}: {e}", parent.display()))?;
    let work_dir = util::unique_path(
        &parent,
        &format!(".reelix-edit-{}-{}", std::process::id(), util::file_stamp()),
        "tmp",
    );
    fs::create_dir_all(&work_dir).map_err(|e| format!("cannot create export workspace: {e}"))?;
    let title_path = if project.title.active() {
        let (w, h) = project.output_dimensions()?;
        let image =
            render_title_image(&project.title.text, w, h).ok_or_else(|| "Title text is empty".to_string())?;
        let bytes = encode_png(&image)?;
        let path = work_dir.join("title.png");
        fs::write(&path, bytes).map_err(|e| format!("cannot write title image: {e}"))?;
        Some(path)
    } else {
        None
    };
    match build_export_plan(project, output, ffmpeg_program, title_path.as_deref()) {
        Ok(plan) => Ok((plan, work_dir)),
        Err(err) => {
            let _ = fs::remove_dir_all(&work_dir);
            Err(err)
        }
    }
}

/// Convert consecutive RGBA frames to YUV inside libx264. Kept in the builder
/// above; documented here for readers comparing with the recording plan.

#[derive(Clone, Debug, PartialEq)]
pub struct ExportResult {
    pub output: PathBuf,
    pub size: u64,
    pub duration: f64,
}

type ExportOutcome = Result<ExportResult, String>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A running background export with live progress and cancellation.
pub struct ExportSession {
    progress_us: Arc<AtomicU64>,
    cancelled: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    worker: Option<JoinHandle<()>>,
    rx: Receiver<ExportOutcome>,
    total_us: u64,
    plan: VideoExportPlan,
    work_dir: PathBuf,
    finished: bool,
}

impl ExportSession {
    /// Prepare the workspace, spawn FFmpeg and start reading its progress.
    pub fn start(project: &VideoProject, output: &Path, ffmpeg_program: &str) -> Result<Self, String> {
        let (plan, work_dir) = prepare_export(project, output, ffmpeg_program)?;
        let mut child = match Command::new(&plan.program)
            .args(&plan.args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(err) => {
                let _ = fs::remove_dir_all(&work_dir);
                return Err(format!("failed to start FFmpeg export: {err}"));
            }
        };
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "FFmpeg export stdout unavailable".to_string())?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| "FFmpeg export stderr unavailable".to_string())?;

        let log = Arc::new(Mutex::new(String::new()));
        let log_reader = Arc::clone(&log);
        let stderr_handle = thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                match stderr.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut text = lock(&log_reader);
                        text.push_str(&String::from_utf8_lossy(&buffer[..n]));
                        if text.len() > LOG_LIMIT {
                            let mut cut = text.len() - LOG_LIMIT;
                            while cut < text.len() && !text.is_char_boundary(cut) {
                                cut += 1;
                            }
                            text.drain(..cut);
                        }
                    }
                }
            }
        });

        let progress_us = Arc::new(AtomicU64::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        let child_slot = Arc::new(Mutex::new(Some(child)));
        let (tx, rx) = mpsc::channel();
        let plan_clone = plan.clone();
        let work_clone = work_dir.clone();
        let progress_worker = Arc::clone(&progress_us);
        let cancelled_worker = Arc::clone(&cancelled);
        let child_worker = Arc::clone(&child_slot);
        let worker = thread::Builder::new()
            .name("reelix-export".into())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines().map_while(Result::ok) {
                    if let Some(value) = line.trim().strip_prefix("out_time_us=") {
                        if let Ok(us) = value.trim().parse::<u64>() {
                            progress_worker.store(us, Ordering::SeqCst);
                        }
                    }
                }
                let status = {
                    let mut guard = lock(&child_worker);
                    guard.as_mut().map(|child| child.wait())
                };
                let _ = stderr_handle.join();
                let was_cancelled = cancelled_worker.load(Ordering::SeqCst);
                let outcome: ExportOutcome = match status {
                    Some(Ok(status)) if status.success() => fs::metadata(&plan_clone.output)
                        .map(|meta| ExportResult {
                            output: plan_clone.output.clone(),
                            size: meta.len(),
                            duration: plan_clone.duration,
                        })
                        .map_err(|e| format!("export finished but output is missing: {e}")),
                    Some(Ok(status)) if was_cancelled => {
                        let _ = status;
                        Err("Export cancelled".to_string())
                    }
                    Some(Ok(status)) => {
                        let text = lock(&log).trim().to_string();
                        let detail: Vec<&str> =
                            text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
                        Err(format!(
                            "FFmpeg export failed ({status}): {}",
                            util::truncate_chars(&detail.join(" · "), 500)
                        ))
                    }
                    Some(Err(err)) => Err(format!("cannot wait for FFmpeg export: {err}")),
                    None => Err("FFmpeg export process was already reaped".to_string()),
                };
                let _ = fs::remove_dir_all(&work_clone);
                let _ = tx.send(outcome);
            })
            .map_err(|e| format!("cannot start export thread: {e}"))?;

        Ok(Self {
            progress_us,
            cancelled,
            child: child_slot,
            worker: Some(worker),
            rx,
            total_us: ((plan.duration.max(0.001)) * 1_000_000.0) as u64,
            plan,
            work_dir,
            finished: false,
        })
    }

    pub fn plan(&self) -> &VideoExportPlan {
        &self.plan
    }

    /// Fraction of the output timeline written so far, clamped to 0..1.
    pub fn progress(&self) -> f32 {
        (self.progress_us.load(Ordering::SeqCst) as f32 / self.total_us as f32).clamp(0.0, 1.0)
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Non-blocking poll for the final result.
    pub fn poll(&mut self) -> Option<ExportOutcome> {
        match self.rx.try_recv() {
            Ok(outcome) => {
                self.finished = true;
                Some(outcome)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                if self.finished {
                    None
                } else {
                    self.finished = true;
                    Some(Err("Export worker stopped unexpectedly".to_string()))
                }
            }
        }
    }

    /// Ask FFmpeg to stop; the worker reports `Err("Export cancelled")`.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(child) = lock(&self.child).as_mut() {
            let _ = child.kill();
        }
    }
}

impl Drop for ExportSession {
    fn drop(&mut self) {
        if self.worker.is_some() && !self.finished {
            self.cancel();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // Defensive cleanup if the worker never ran its cleanup path.
        if self.finished && self.work_dir.exists() {
            let _ = fs::remove_dir_all(&self.work_dir);
        }
    }
}

/// Run an export to completion (used by tests and automation).
pub fn export_blocking(
    project: &VideoProject,
    output: &Path,
    ffmpeg_program: &str,
) -> Result<ExportResult, String> {
    let mut session = ExportSession::start(project, output, ffmpeg_program)?;
    loop {
        if let Some(result) = session.poll() {
            return result;
        }
        thread::sleep(Duration::from_millis(40));
    }
}

// ----------------------------------------------------------- player commands

/// Preview frame dimensions that preserve the source aspect and fit inside
/// 1024×576, with even dimensions for FFmpeg rawvideo scaling.
pub fn preview_dimensions(source_w: u32, source_h: u32) -> (u32, u32) {
    let sw = source_w.max(2) as f32;
    let sh = source_h.max(2) as f32;
    let scale = (PREVIEW_MAX_W as f32 / sw)
        .min(PREVIEW_MAX_H as f32 / sh)
        .min(1.0);
    let w = make_even((sw * scale).round() as u32);
    let h = make_even((sh * scale).round() as u32);
    (w.max(2), h.max(2))
}

/// FFmpeg input arguments for streaming real-time RGBA preview frames of a
/// clip range to stdout (`-re` paces the decode to native speed).
pub fn stream_decode_args(
    source: &Path,
    start: f64,
    duration: f64,
    fps: u32,
    width: u32,
    height: u32,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    push(&mut args, &["-hide_banner", "-loglevel", "error", "-re"]);
    if start > 0.0005 {
        args.push("-ss".into());
        args.push(format!("{start:.3}"));
    }
    args.push("-i".into());
    args.push(util::os_to_string(source.as_os_str()));
    push(&mut args, &["-t"]);
    args.push(format!("{:.3}", duration.max(0.02)));
    push(&mut args, &["-an", "-vf"]);
    args.push(format!("fps={fps},scale={width}:{height}:flags=bilinear"));
    push(&mut args, &["-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
    args
}

/// FFmpeg arguments to extract a single RGBA preview frame at `time` seconds.
pub fn frame_extract_args(source: &Path, time: f64, width: u32, height: u32) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    push(&mut args, &["-hide_banner", "-loglevel", "error"]);
    args.push("-ss".into());
    args.push(format!("{:.3}", time.max(0.0)));
    args.push("-i".into());
    args.push(util::os_to_string(source.as_os_str()));
    push(&mut args, &["-frames:v", "1", "-an", "-vf"]);
    args.push(format!("scale={width}:{height}:flags=bilinear"));
    push(&mut args, &["-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
    args
}

/// Read exactly `size` bytes. Returns `Ok(None)` on a clean EOF before any
/// bytes are read, and an error for a truncated frame.
pub fn read_raw_frame(reader: &mut impl Read, size: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut buffer = vec![0u8; size];
    let mut filled = 0;
    while filled < size {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => {
                if filled == 0 {
                    return Ok(None);
                }
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "truncated video frame",
                ));
            }
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(Some(buffer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn ffmpeg_available() -> bool {
        util::command_exists("ffmpeg") && util::command_exists("ffprobe")
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("reelix-video-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_info(path: &str, w: u32, h: u32, duration: f64, has_audio: bool) -> VideoInfo {
        VideoInfo {
            path: PathBuf::from(path),
            width: w,
            height: h,
            duration,
            fps: 30.0,
            video_codec: "h264".into(),
            audio_codec: has_audio.then(|| "aac".to_string()),
            has_audio,
        }
    }

    fn generate_clip(path: &Path, source: &str, with_audio: bool, duration: f64) {
        let ffmpeg = util::find_in_path("ffmpeg").unwrap();
        let mut command = Command::new(ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"]);
        command.arg(format!("{source}=size=320x240:rate=30:duration={duration}"));
        if with_audio {
            command.args(["-f", "lavfi", "-i"]);
            command.arg(format!(
                "sine=frequency=440:sample_rate=48000:duration={duration}"
            ));
        }
        command.args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]);
        if with_audio {
            command.args(["-c:a", "aac", "-b:a", "128k", "-shortest"]);
        } else {
            command.arg("-an");
        }
        command.arg(path);
        let status = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "failed to generate synthetic clip: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    #[test]
    fn parses_fractions_and_ffprobe_json() {
        assert_eq!(parse_fraction("30/1"), Some(30.0));
        assert!((parse_fraction("30000/1001").unwrap() - 29.97).abs() < 0.01);
        assert_eq!(parse_fraction("0/0"), None);
        assert_eq!(parse_fraction("junk"), None);
        let json = r#"{
            "streams": [
                {"codec_type":"audio","codec_name":"aac"},
                {"codec_type":"video","codec_name":"h264","width":1280,"height":720,"avg_frame_rate":"60/1","duration":"3.5","disposition":{"attached_pic":0}}
            ],
            "format": {"duration":"3.60"}
        }"#;
        let info = parse_ffprobe_json(json, Path::new("/tmp/x.mp4")).unwrap();
        assert_eq!(info.width, 1280);
        assert_eq!(info.height, 720);
        assert_eq!(info.duration, 3.6);
        assert_eq!(info.fps, 60.0);
        assert!(info.has_audio);
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert!(parse_ffprobe_json("{}", Path::new("/tmp/x")).is_err());
    }

    #[test]
    fn aspect_presets_crop_centered() {
        let full = AspectPreset::Original.crop_for(1600, 900);
        assert!(full.is_full());
        let portrait = AspectPreset::Portrait9x16.crop_for(1600, 900);
        assert!((portrait.height - 1.0).abs() < 1e-5);
        assert!((portrait.width - 506.25 / 1600.0).abs() < 1e-4);
        assert!((portrait.x - (1.0 - portrait.width) / 2.0).abs() < 1e-5);
        let square = AspectPreset::Square.crop_for(1600, 900);
        assert!((square.width - 900.0 / 1600.0).abs() < 1e-4);
        assert_eq!(
            square.pixels(1600, 900),
            CropPixels {
                x: 350,
                y: 0,
                width: 900,
                height: 900
            }
        );
        let classic = AspectPreset::Classic4x3.crop_for(1600, 900);
        assert_eq!(
            classic.pixels(1600, 900),
            CropPixels {
                x: 200,
                y: 0,
                width: 1200,
                height: 900
            }
        );
        let landscape = AspectPreset::Landscape16x9.crop_for(1600, 900);
        assert!(landscape.is_full());
        // Portrait source cropped to 16:9 crops height.
        let from_portrait = AspectPreset::Landscape16x9.crop_for(900, 1600);
        assert!((from_portrait.width - 1.0).abs() < 1e-5);
        assert!(from_portrait.height < 0.4);
        // Even dimensions always result, even from odd sources.
        let px = NormalizedRect::full().pixels(641, 359);
        assert_eq!(px.width % 2, 0);
        assert_eq!(px.height % 2, 0);
    }

    #[test]
    fn project_edit_operations_are_validated() {
        let mut project = VideoProject::new(fake_info("/tmp/a.mp4", 1280, 720, 10.0, true));
        assert_eq!(project.total_duration(), 10.0);
        project.trim_clip(0, 1.0, 8.0).unwrap();
        assert_eq!(project.total_duration(), 7.0);
        assert!(project.trim_clip(0, 5.0, 5.01).is_err());
        assert!(
            project.trim_clip(0, -5.0, 2.0).is_ok(),
            "out-of-range times clamp into the source"
        );
        assert!(project.trim_clip(0, 1.0, 1.01).is_err());
        project.trim_clip(0, 0.0, 10.0).unwrap();

        let new_index = project.split_at(4.0).unwrap();
        assert_eq!(new_index, 1);
        assert_eq!(project.clips.len(), 2);
        assert_eq!(project.clips[0].end, 4.0);
        assert_eq!(project.clips[1].start, 4.0);
        assert_eq!(project.total_duration(), 10.0);
        assert!(project.split_at(0.01).is_err(), "too close to a clip edge");

        let mut second = Clip::full(fake_info("/tmp/b.mp4", 1920, 1080, 2.0, false));
        second.end = 2.0;
        project.add_clip(second);
        assert_eq!(project.clips.len(), 3);
        project.move_clip(2, 0).unwrap();
        assert_eq!(project.clips[0].info.path, PathBuf::from("/tmp/b.mp4"));
        project.move_clip(0, 2).unwrap();
        project.remove_clip(2).unwrap();
        assert_eq!(project.clips.len(), 2);
        assert!(project.validate().is_ok());

        let mut single = VideoProject::new(fake_info("/tmp/a.mp4", 640, 360, 3.0, false));
        assert!(single.remove_clip(0).is_err());
        assert!(single.move_clip(0, 3).is_err());
        single.set_aspect(AspectPreset::Portrait9x16).unwrap();
        assert_eq!(single.aspect, AspectPreset::Portrait9x16);
        let (w, h) = single.output_dimensions().unwrap();
        assert!(w < h && w % 2 == 0 && h % 2 == 0);
        single.set_custom_crop(NormalizedRect::new_clamped(0.1, 0.2, 0.5, 0.6));
        assert_eq!(single.aspect, AspectPreset::Custom);
        assert!(single.validate().is_ok());
        single.fps = 5;
        assert!(single.validate().is_err());
        single.fps = 30;
        single.volume = 3.0;
        assert!(single.validate().is_err());
    }

    #[test]
    fn locate_and_source_times_follow_trimmed_clips() {
        let mut project = VideoProject::new(fake_info("/tmp/a.mp4", 1280, 720, 10.0, true));
        project.trim_clip(0, 2.0, 5.0).unwrap(); // 3s
        let mut b = Clip::full(fake_info("/tmp/b.mp4", 1280, 720, 4.0, false));
        b.start = 1.0;
        b.end = 3.0; // 2s
        project.add_clip(b);
        assert_eq!(project.total_duration(), 5.0);
        assert_eq!(project.clip_timeline_start(0), 0.0);
        assert_eq!(project.clip_timeline_start(1), 3.0);
        assert_eq!(project.locate(1.5), (0, 1.5));
        assert_eq!(project.source_time_at(1.5), Some((0, 3.5, 1.5)));
        assert_eq!(project.locate(3.25), (1, 0.25));
        assert_eq!(project.source_time_at(3.25), Some((1, 1.25, 1.75)));
        assert_eq!(project.locate(99.0), (1, 2.0));
    }

    #[test]
    fn title_rendering_wraps_and_draws() {
        let lines = wrap_title_lines(
            "A fairly long reelix title that should wrap across lines",
            28.0,
            160.0,
        );
        assert!(lines.len() > 1);
        for line in &lines {
            assert!(
                render::measure_text(line, 28.0).0 <= 160.0 + 1.0,
                "line too wide: {line}"
            );
        }
        let image = render_title_image("Hello Reelix\nVideo Studio", 640, 360).unwrap();
        assert!(image.width() <= 640 && image.height() <= 360);
        assert!(image.width() > 120 && image.height() > 50);
        assert!(
            image.pixels().any(|p| p.0[3] > 200),
            "title pixels should be visible"
        );
        assert!(
            image.pixels().any(|p| p.0[3] == 0),
            "title background should be transparent"
        );
        assert!(render_title_image("   ", 640, 360).is_none());
        let png = encode_png(&image).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(
            title_overlay_xy(TitlePosition::Bottom, 640, 360, 200, 60),
            (220, 360 - 60 - TITLE_MARGIN)
        );
        assert_eq!(
            title_overlay_xy(TitlePosition::Center, 640, 360, 200, 60),
            (220, 150)
        );
        assert_eq!(
            title_overlay_xy(TitlePosition::Top, 640, 360, 200, 60),
            (220, TITLE_MARGIN)
        );
    }

    #[test]
    fn export_plan_contains_trim_concat_crop_title_and_audio_filters() {
        let dir = temp_dir("plan");
        let title = dir.join("title.png");
        fs::write(&title, b"fake").unwrap();
        let mut project = VideoProject::new(fake_info("/tmp/a clip.mp4", 320, 240, 5.0, true));
        project.trim_clip(0, 0.5, 2.0).unwrap();
        let mut b = Clip::full(fake_info("/tmp/b.mp4", 640, 360, 4.0, true));
        b.start = 1.0;
        b.end = 3.0;
        project.add_clip(b);
        project.set_aspect(AspectPreset::Square).unwrap(); // 240x240 on 320x240 source
        project.title = TitleOverlay {
            enabled: true,
            text: "Hello Reelix".into(),
            position: TitlePosition::Bottom,
        };
        project.volume = 0.8;
        project.quality = Quality::Compact;
        project.fps = 30;
        let output = dir.join("out.mp4");
        let plan = build_export_plan(&project, &output, "ffmpeg", Some(&title)).unwrap();
        assert_eq!((plan.width, plan.height), (240, 240));
        assert_eq!(plan.clip_count, 2);
        assert_eq!(plan.duration, 1.5 + 2.0);
        assert!(plan.has_audio);
        let args = &plan.args;
        assert!(args.windows(2).any(|w| w[0] == "-progress" && w[1] == "pipe:1"));
        // Input trims: first clip -ss 0.500 -t 1.500, second -ss 1.000 -t 2.000.
        let ss: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "-ss")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(ss, vec!["0.500", "1.000"]);
        let ts: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "-t")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(ts[0], "1.500");
        assert_eq!(ts[1], "2.000");
        assert_eq!(ts.last().copied(), Some("3.500"));
        assert!(args.iter().any(|a| a == "/tmp/a clip.mp4"));
        assert!(args.windows(2).any(|w| w[0] == "-loop" && w[1] == "1"));
        assert!(args.iter().any(|a| a.ends_with("title.png")));
        let filter = args
            .windows(2)
            .find(|w| w[0] == "-filter_complex")
            .map(|w| w[1].as_str())
            .unwrap();
        assert!(filter.contains("[0:v]setpts=PTS-STARTPTS,fps=30,crop=240:240:40:0,scale=240:240:force_original_aspect_ratio=decrease:flags=lanczos,pad=240:240:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,format=yuv420p[v0]"));
        // The project crop is normalized (0.75 × 1.0 at x=0.125): on the 640x360
        // clip that is a 480x360 crop at x=80, scaled and letterboxed into 240x240.
        assert!(filter.contains("[1:v]setpts=PTS-STARTPTS,fps=30,crop=480:360:80:0,scale=240:240:force_original_aspect_ratio=decrease:flags=lanczos,pad=240:240:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,format=yuv420p[v1]"));
        assert!(filter.contains("[0:a]asetpts=PTS-STARTPTS,aresample=48000:async=1,aformat=sample_fmts=fltp:channel_layouts=stereo[a0]"));
        assert!(filter.contains("[v0][a0][v1][a1]concat=n=2:v=1:a=1[vcat][acat]"));
        assert!(filter.contains("[vcat][2:v]overlay=x="));
        assert!(filter.contains("enable='between(t,0,3.500)'[vout]"));
        assert!(filter.contains("[acat]volume=0.800[aout]"));
        let maps: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "-map")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(maps, vec!["[vout]", "[aout]"]);
        assert!(args.windows(2).any(|w| w[0] == "-c:v" && w[1] == "libx264"));
        assert!(args.windows(2).any(|w| w[0] == "-crf" && w[1] == "26"));
        assert!(args.windows(2).any(|w| w[0] == "-c:a" && w[1] == "aac"));
        assert_eq!(args.last().unwrap(), output.to_str().unwrap());
        assert!(plan.command_line().contains("-filter_complex"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn muted_project_with_silent_clip_omits_audio_and_inserts_silence_when_mixed() {
        let dir = temp_dir("mute");
        let mut project = VideoProject::new(fake_info("/tmp/a.mp4", 640, 360, 3.0, true));
        project.mute = true;
        let plan = build_export_plan(&project, &dir.join("mute.mp4"), "ffmpeg", None).unwrap();
        assert!(!plan.has_audio);
        let filter = plan.args.windows(2).find(|w| w[0] == "-filter_complex").unwrap()[1].clone();
        assert!(!filter.contains(":a]"));
        assert!(filter.contains("[vout]") || filter.contains("[v0]"));
        assert!(plan.args.iter().any(|a| a == "-an"));
        assert!(!plan.args.iter().any(|a| a == "-c:a"));

        let mut mixed = VideoProject::new(fake_info("/tmp/a.mp4", 640, 360, 3.0, true));
        mixed.trim_clip(0, 0.0, 1.0).unwrap();
        mixed.add_clip(Clip::full(fake_info("/tmp/silent.mp4", 640, 360, 1.5, false)));
        let plan = build_export_plan(&mixed, &dir.join("mixed.mp4"), "ffmpeg", None).unwrap();
        assert!(plan.has_audio);
        let filter = plan.args.windows(2).find(|w| w[0] == "-filter_complex").unwrap()[1].clone();
        assert!(filter.contains("anullsrc=r=48000:cl=stereo,atrim=duration=1.500,asetpts=PTS-STARTPTS[a1]"));
        assert!(filter.contains("concat=n=2:v=1:a=1[vcat][acat]"));
        // Single-clip no-title/no-volume project maps v0 directly.
        let single = VideoProject::new(fake_info("/tmp/only.mp4", 640, 360, 2.0, false));
        let plan = build_export_plan(&single, &dir.join("single.mp4"), "ffmpeg", None).unwrap();
        let filter = plan.args.windows(2).find(|w| w[0] == "-filter_complex").unwrap()[1].clone();
        assert!(filter.ends_with("[v0]"));
        assert!(!filter.contains("concat"));
        let maps: Vec<&str> = plan
            .args
            .windows(2)
            .filter(|w| w[0] == "-map")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(maps, vec!["[v0]"]);
        assert!(plan.args.iter().any(|a| a == "-an"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_plan_rejects_invalid_projects_and_missing_title() {
        let dir = temp_dir("badplan");
        let mut project = VideoProject::new(fake_info("/tmp/a.mp4", 640, 360, 2.0, true));
        project.title = TitleOverlay {
            enabled: true,
            text: "Title".into(),
            position: TitlePosition::Top,
        };
        let err = build_export_plan(&project, &dir.join("x.mp4"), "ffmpeg", None).unwrap_err();
        assert!(err.contains("title image"));
        project.title.enabled = false;
        project.clips.clear();
        assert!(build_export_plan(&project, &dir.join("x.mp4"), "ffmpeg", None).is_err());
        project.add_clip(Clip::full(fake_info("/tmp/a.mp4", 640, 360, 2.0, true)));
        project.crop.width = 0.01;
        assert!(build_export_plan(&project, &dir.join("x.mp4"), "ffmpeg", None).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn player_command_builders_are_exact() {
        let args = stream_decode_args(Path::new("/tmp/clip.mp4"), 1.5, 2.0, 30, 1024, 576);
        assert!(args.windows(2).any(|w| w[0] == "-re" || w[0] == "-loglevel"));
        assert!(args.contains(&"-re".to_string()));
        assert!(args.windows(2).any(|w| w[0] == "-ss" && w[1] == "1.500"));
        assert!(args.windows(2).any(|w| w[0] == "-t" && w[1] == "2.000"));
        assert!(args.iter().any(|a| a == "fps=30,scale=1024:576:flags=bilinear"));
        assert_eq!(
            args[args.len() - 5..],
            ["-f", "rawvideo", "-pix_fmt", "rgba", "-"]
        );
        let extract = frame_extract_args(Path::new("/tmp/clip.mp4"), 3.25, 512, 288);
        assert!(extract.windows(2).any(|w| w[0] == "-ss" && w[1] == "3.250"));
        assert!(extract.windows(2).any(|w| w[0] == "-frames:v" && w[1] == "1"));
        assert!(extract.iter().any(|a| a == "scale=512:288:flags=bilinear"));
        assert_eq!(preview_dimensions(1600, 900), (1024, 576));
        assert_eq!(preview_dimensions(640, 480), (640, 480));
        let (w, h) = preview_dimensions(1080, 1920);
        assert!(w < h && h == 576 && w % 2 == 0 && h % 2 == 0);
        let mut cursor = std::io::Cursor::new(vec![1u8, 2, 3, 4]);
        assert_eq!(read_raw_frame(&mut cursor, 4).unwrap(), Some(vec![1, 2, 3, 4]));
        assert_eq!(
            read_raw_frame(&mut cursor, 4).unwrap(),
            None,
            "clean EOF before a frame"
        );
        let mut short = std::io::Cursor::new(vec![1u8, 2, 3]);
        assert!(
            read_raw_frame(&mut short, 4).is_err(),
            "partial frame is an error"
        );
        let mut extra = std::io::Cursor::new(vec![1u8, 2, 3, 4, 5, 6]);
        assert_eq!(read_raw_frame(&mut extra, 4).unwrap(), Some(vec![1, 2, 3, 4]));
        assert!(read_raw_frame(&mut extra, 4).is_err(), "truncated second frame");
    }

    #[test]
    fn real_probe_and_export_trim_concat_crop_title_audio() {
        if !ffmpeg_available() {
            return;
        }
        let dir = temp_dir("real");
        let clip_a = dir.join("a.mp4");
        let clip_b = dir.join("b.mp4");
        generate_clip(&clip_a, "testsrc2", true, 2.0);
        generate_clip(&clip_b, "smptebars", true, 1.6);

        let info_a = probe_video(&clip_a).unwrap();
        assert_eq!((info_a.width, info_a.height), (320, 240));
        assert!(info_a.has_audio);
        assert!(
            info_a.duration > 1.8 && info_a.duration < 2.3,
            "duration {}",
            info_a.duration
        );
        assert_eq!(info_a.video_codec, "h264");

        let mut project = VideoProject::new(info_a);
        project.trim_clip(0, 0.20, 1.20).unwrap(); // 1.0s
        let info_b = probe_video(&clip_b).unwrap();
        let mut second = Clip::full(info_b);
        second.end = 1.0; // 1.0s
        project.add_clip(second);
        project.set_aspect(AspectPreset::Square).unwrap();
        project.title = TitleOverlay {
            enabled: true,
            text: "Reelix Video Studio".into(),
            position: TitlePosition::Bottom,
        };
        project.volume = 0.85;
        project.quality = Quality::Compact;
        project.fps = 30;
        let output = dir.join("final.mp4");
        let result = export_blocking(&project, &output, "ffmpeg").unwrap();
        assert_eq!(result.output, output);
        assert!(result.size > 4_000, "export too small: {}", result.size);
        let info = probe_video(&output).unwrap();
        assert_eq!(
            (info.width, info.height),
            (240, 240),
            "output should be square 1:1 crop"
        );
        assert_eq!(info.video_codec, "h264");
        assert!(info.has_audio, "export should contain AAC audio");
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert!(
            info.duration > 1.7 && info.duration < 2.5,
            "duration {}",
            info.duration
        );
        // No export workspace left behind.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".reelix-edit-"))
            .collect();
        assert!(leftovers.is_empty(), "workspace not cleaned: {leftovers:?}");
        // A muted export produces no audio stream.
        let mut muted = project.clone();
        muted.mute = true;
        let muted_out = dir.join("muted.mp4");
        export_blocking(&muted, &muted_out, "ffmpeg").unwrap();
        let muted_info = probe_video(&muted_out).unwrap();
        assert!(!muted_info.has_audio);
        assert!(muted_info.duration > 1.7);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_cancel_stops_promptly() {
        if !ffmpeg_available() {
            return;
        }
        let dir = temp_dir("cancel");
        let clip = dir.join("long.mp4");
        // Low-res but 8s of video; cancel should not need to finish the encode.
        generate_clip(&clip, "testsrc2", false, 8.0);
        let info = probe_video(&clip).unwrap();
        let mut project = VideoProject::new(info);
        project.quality = Quality::Studio;
        let output = dir.join("cancelled.mp4");
        let mut session = ExportSession::start(&project, &output, "ffmpeg").unwrap();
        thread::sleep(Duration::from_millis(250));
        session.cancel();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let outcome = loop {
            if let Some(outcome) = session.poll() {
                break outcome;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "cancel did not finish in time"
            );
            thread::sleep(Duration::from_millis(40));
        };
        let err = outcome.unwrap_err();
        assert!(err.contains("cancelled"), "unexpected cancel error: {err}");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".reelix-edit-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "workspace not cleaned after cancel: {leftovers:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
