//! Hand-written CLI argument parsing (no external parser dependency).

use std::path::PathBuf;

use crate::config::{Container, Encoder, Quality, ScreenshotFormat, VideoCodec, WebcamPosition};
use crate::geometry::Rect;

/// What part of the desktop a command captures.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum SourceArg {
    #[default]
    Fullscreen,
    Monitor(String),
    Region(Rect),
    SelectRegion,
    SelectWindow,
}

impl SourceArg {
    fn label(&self) -> &'static str {
        match self {
            SourceArg::Fullscreen => "full screen",
            SourceArg::Monitor(_) => "monitor",
            SourceArg::Region(_) => "region",
            SourceArg::SelectRegion => "select region",
            SourceArg::SelectWindow => "select window",
        }
    }
}

fn set_source(current: &mut SourceArg, new: SourceArg) -> Result<(), String> {
    let replaceable = matches!(current, SourceArg::Fullscreen) || *current == new;
    if !replaceable {
        return Err(format!(
            "choose only one capture source (already set to {}; cannot also use {})",
            current.label(),
            new.label()
        ));
    }
    *current = new;
    Ok(())
}

fn split_flag(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((flag, value)) => (flag, Some(value)),
        None => (arg, None),
    }
}

fn take_value(
    args: &[String],
    index: &mut usize,
    flag: &str,
    inline: Option<&str>,
) -> Result<String, String> {
    if let Some(value) = inline {
        if value.is_empty() {
            return Err(format!("{flag} needs a non-empty value"));
        }
        return Ok(value.to_string());
    }
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn no_inline(flag: &str, inline: Option<&str>) -> Result<(), String> {
    if inline.is_some() {
        return Err(format!("{flag} does not take a value"));
    }
    Ok(())
}

fn parse_rect_arg(flag: &str, value: &str) -> Result<SourceArg, String> {
    if value.eq_ignore_ascii_case("select") {
        Ok(SourceArg::SelectRegion)
    } else {
        Rect::parse(value)
            .map(SourceArg::Region)
            .map_err(|e| format!("invalid {flag} value '{value}': {e}"))
    }
}

/// Webcam override on the command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebcamArg {
    Disable,
    Auto,
    Device(String),
}

/// Parsed options for `reelix record`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct RecordArgs {
    pub source: SourceArg,
    pub fps: Option<u32>,
    pub quality: Option<Quality>,
    pub container: Option<Container>,
    pub codec: Option<VideoCodec>,
    pub encoder: Option<Encoder>,
    pub duration_secs: Option<f64>,
    pub output: Option<String>,
    pub capture_cursor: Option<bool>,
    pub system_audio: Option<bool>,
    pub system_audio_source: Option<String>,
    pub microphone: Option<bool>,
    pub microphone_source: Option<String>,
    pub webcam: Option<WebcamArg>,
    pub webcam_position: Option<WebcamPosition>,
    pub webcam_width: Option<u32>,
    pub countdown_secs: Option<u8>,
    pub dry_run: bool,
    pub help: bool,
}

/// Parse arguments following `record`.
pub fn parse_record_args(args: &[String]) -> Result<RecordArgs, String> {
    let mut parsed = RecordArgs::default();
    let mut i = 0usize;
    while i < args.len() {
        let (flag, inline) = split_flag(&args[i]);
        match flag {
            "-h" | "--help" => {
                parsed.help = true;
                return Ok(parsed);
            }
            "--fullscreen" => {
                no_inline(flag, inline)?;
                set_source(&mut parsed.source, SourceArg::Fullscreen)?;
            }
            "--monitor" => {
                let value = take_value(args, &mut i, flag, inline)?;
                set_source(&mut parsed.source, SourceArg::Monitor(value))?;
            }
            "--region" => {
                let value = take_value(args, &mut i, flag, inline)?;
                set_source(&mut parsed.source, parse_rect_arg(flag, &value)?)?;
            }
            "--select-region" => {
                no_inline(flag, inline)?;
                set_source(&mut parsed.source, SourceArg::SelectRegion)?;
            }
            "--window" | "--select-window" => {
                no_inline(flag, inline)?;
                set_source(&mut parsed.source, SourceArg::SelectWindow)?;
            }
            "--fps" => {
                let value = take_value(args, &mut i, flag, inline)?;
                let fps: u32 = value
                    .parse()
                    .map_err(|_| format!("invalid --fps '{value}' (expected 15–120)"))?;
                parsed.fps = Some(fps);
            }
            "--quality" | "-q" => {
                let value = take_value(args, &mut i, flag, inline)?;
                parsed.quality = Some(Quality::parse(&value)?);
            }
            "--format" | "--container" => {
                let value = take_value(args, &mut i, flag, inline)?;
                parsed.container = Some(Container::parse(&value)?);
            }
            "--codec" => {
                let value = take_value(args, &mut i, flag, inline)?;
                parsed.codec = Some(VideoCodec::parse(&value)?);
            }
            "--encoder" => {
                let value = take_value(args, &mut i, flag, inline)?;
                parsed.encoder = Some(Encoder::parse(&value)?);
            }
            "--duration" | "-d" => {
                let value = take_value(args, &mut i, flag, inline)?;
                let secs: f64 = value
                    .parse()
                    .map_err(|_| format!("invalid --duration '{value}'"))?;
                if !secs.is_finite() || secs <= 0.0 {
                    return Err("--duration must be a positive number of seconds".to_string());
                }
                parsed.duration_secs = Some(secs);
            }
            "--output" | "-o" => {
                let value = take_value(args, &mut i, flag, inline)?;
                parsed.output = Some(value);
            }
            "--no-cursor" => {
                no_inline(flag, inline)?;
                parsed.capture_cursor = Some(false);
            }
            "--cursor" => {
                no_inline(flag, inline)?;
                parsed.capture_cursor = Some(true);
            }
            "--system-audio" => {
                no_inline(flag, inline)?;
                parsed.system_audio = Some(true);
            }
            "--no-system-audio" => {
                no_inline(flag, inline)?;
                parsed.system_audio = Some(false);
            }
            "--system-audio-source" => {
                let value = take_value(args, &mut i, flag, inline)?;
                parsed.system_audio_source = Some(value);
                parsed.system_audio = Some(true);
            }
            "--mic" | "--microphone" => {
                no_inline(flag, inline)?;
                parsed.microphone = Some(true);
            }
            "--no-mic" | "--no-microphone" => {
                no_inline(flag, inline)?;
                parsed.microphone = Some(false);
            }
            "--mic-source" | "--microphone-source" => {
                let value = take_value(args, &mut i, flag, inline)?;
                parsed.microphone_source = Some(value);
                parsed.microphone = Some(true);
            }
            "--webcam" => {
                let value = take_value(args, &mut i, flag, inline)?;
                parsed.webcam = if value.eq_ignore_ascii_case("auto") {
                    Some(WebcamArg::Auto)
                } else {
                    Some(WebcamArg::Device(value))
                };
            }
            "--no-webcam" => {
                no_inline(flag, inline)?;
                parsed.webcam = Some(WebcamArg::Disable);
            }
            "--webcam-position" => {
                let value = take_value(args, &mut i, flag, inline)?;
                parsed.webcam_position = Some(WebcamPosition::parse(&value)?);
            }
            "--webcam-width" => {
                let value = take_value(args, &mut i, flag, inline)?;
                let width: u32 = value
                    .parse()
                    .map_err(|_| format!("invalid --webcam-width '{value}'"))?;
                parsed.webcam_width = Some(width);
            }
            "--countdown" => {
                let value = take_value(args, &mut i, flag, inline)?;
                let secs: u8 = value
                    .parse()
                    .map_err(|_| format!("invalid --countdown '{value}' (expected 0–10)"))?;
                parsed.countdown_secs = Some(secs);
            }
            "--dry-run" => {
                no_inline(flag, inline)?;
                parsed.dry_run = true;
            }
            other if other.starts_with('-') => {
                return Err(format!(
                    "unknown record option '{other}' (see `reelix help record`)"
                ));
            }
            other => {
                return Err(format!(
                    "unexpected positional argument '{other}' (see `reelix help record`)"
                ));
            }
        }
        i += 1;
    }
    Ok(parsed)
}

/// Parsed options for `reelix screenshot`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenshotArgs {
    pub source: SourceArg,
    pub output: Option<String>,
    pub format: Option<ScreenshotFormat>,
    pub delay_secs: f64,
    pub copy: bool,
    pub help: bool,
}

impl Default for ScreenshotArgs {
    fn default() -> Self {
        Self {
            source: SourceArg::Fullscreen,
            output: None,
            format: None,
            delay_secs: 0.0,
            copy: false,
            help: false,
        }
    }
}

/// Parse arguments following `screenshot`.
pub fn parse_screenshot_args(args: &[String]) -> Result<ScreenshotArgs, String> {
    let mut parsed = ScreenshotArgs::default();
    let mut i = 0usize;
    while i < args.len() {
        let (flag, inline) = split_flag(&args[i]);
        match flag {
            "-h" | "--help" => {
                parsed.help = true;
                return Ok(parsed);
            }
            "--fullscreen" => {
                no_inline(flag, inline)?;
                set_source(&mut parsed.source, SourceArg::Fullscreen)?;
            }
            "--monitor" => {
                let value = take_value(args, &mut i, flag, inline)?;
                set_source(&mut parsed.source, SourceArg::Monitor(value))?;
            }
            "--region" => {
                let value = take_value(args, &mut i, flag, inline)?;
                set_source(&mut parsed.source, parse_rect_arg(flag, &value)?)?;
            }
            "--select-region" => {
                no_inline(flag, inline)?;
                set_source(&mut parsed.source, SourceArg::SelectRegion)?;
            }
            "--window" | "--select-window" => {
                no_inline(flag, inline)?;
                set_source(&mut parsed.source, SourceArg::SelectWindow)?;
            }
            "--output" | "-o" => {
                parsed.output = Some(take_value(args, &mut i, flag, inline)?);
            }
            "--format" => {
                let value = take_value(args, &mut i, flag, inline)?;
                parsed.format = Some(ScreenshotFormat::parse(&value)?);
            }
            "--delay" => {
                let value = take_value(args, &mut i, flag, inline)?;
                let secs: f64 = value.parse().map_err(|_| format!("invalid --delay '{value}'"))?;
                if !secs.is_finite() || secs < 0.0 || secs > 60.0 {
                    return Err("--delay must be between 0 and 60 seconds".to_string());
                }
                parsed.delay_secs = secs;
            }
            "--copy" => {
                no_inline(flag, inline)?;
                parsed.copy = true;
            }
            "--no-edit" => {
                // Accepted for desktop-entry compatibility; the CLI never opens an editor.
                no_inline(flag, inline)?;
            }
            other if other.starts_with('-') => {
                return Err(format!(
                    "unknown screenshot option '{other}' (see `reelix help screenshot`)"
                ));
            }
            other => {
                return Err(format!(
                    "unexpected positional argument '{other}' (use --output PATH; see `reelix help screenshot`)"
                ));
            }
        }
        i += 1;
    }
    Ok(parsed)
}

/// Top-level commands.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Gui,
    Record(RecordArgs),
    Screenshot(ScreenshotArgs),
    Doctor { json: bool, no_color: bool },
    Devices,
    Picker(Vec<String>),
    Clipboard(PathBuf),
    Version,
    Help(Option<String>),
}

/// Parse the full command line (without argv[0]).
pub fn parse_command(args: &[String]) -> Result<Command, String> {
    let Some(first) = args.first().map(String::as_str) else {
        return Ok(Command::Gui);
    };
    match first {
        "gui" | "studio" => {
            if args.iter().skip(1).any(|a| a == "-h" || a == "--help") {
                return Ok(Command::Help(Some("gui".to_string())));
            }
            if let Some(extra) = args.get(1) {
                return Err(format!("unknown gui argument '{extra}'"));
            }
            Ok(Command::Gui)
        }
        "record" | "rec" => Ok(Command::Record(parse_record_args(&args[1..])?)),
        "screenshot" | "shot" | "capture" => Ok(Command::Screenshot(parse_screenshot_args(&args[1..])?)),
        "doctor" | "check" => {
            let mut json = false;
            let mut no_color = false;
            for arg in &args[1..] {
                match arg.as_str() {
                    "--json" => json = true,
                    "--no-color" => no_color = true,
                    "-h" | "--help" => return Ok(Command::Help(Some("doctor".to_string()))),
                    other => return Err(format!("unknown doctor option '{other}'")),
                }
            }
            Ok(Command::Doctor { json, no_color })
        }
        "devices" | "list" => {
            if args.iter().skip(1).any(|a| a == "-h" || a == "--help") {
                return Ok(Command::Help(Some("devices".to_string())));
            }
            if let Some(extra) = args.get(1) {
                return Err(format!("unknown devices argument '{extra}'"));
            }
            Ok(Command::Devices)
        }
        "__picker" => Ok(Command::Picker(args[1..].to_vec())),
        "__clipboard" => {
            let path = args
                .get(1)
                .ok_or_else(|| "__clipboard needs a PNG file path".to_string())?;
            Ok(Command::Clipboard(PathBuf::from(path)))
        }
        "version" | "--version" | "-V" => Ok(Command::Version),
        "help" | "--help" | "-h" => Ok(Command::Help(args.get(1).cloned())),
        other if other.starts_with('-') => Err(format!("unknown option '{other}' (try `reelix help`)")),
        other => Err(format!("unknown command '{other}' (try `reelix help`)")),
    }
}

pub const TOP_HELP: &str = "\
Reelix — high-end screen recorder & screenshot studio for Linux

USAGE:
  reelix [gui]                 Launch the desktop studio (default)
  reelix record [OPTIONS]      Record the screen, a monitor, region or window
  reelix screenshot [OPTIONS]  Capture a screenshot (PNG/JPEG)
  reelix doctor [--json]       Check session, display, FFmpeg, encoders, audio, webcam
  reelix devices               List detected monitors, audio sources, webcams and encoders
  reelix version               Print the version
  reelix help [COMMAND]        Show this help or help for a command

QUICK START:
  reelix doctor
  reelix record --duration 10 --system-audio
  reelix record --select-region --fps 60 --quality high
  reelix screenshot --select-region --copy
  reelix gui

Run `reelix help record` or `reelix help screenshot` for every option.
";

pub const RECORD_HELP: &str = "\
reelix record — record the screen with FFmpeg on X11 (Wayland helper notes in README)

USAGE:
  reelix record [OPTIONS]

CAPTURE SOURCE (default: full screen / all monitors):
  --fullscreen                 Capture the whole desktop
  --monitor NAME               Capture one xrandr output (see `reelix devices`)
  --region X,Y,W,H             Capture an explicit region in virtual-screen pixels
  --region select              Drag-select a region with the picker overlay
  --select-region              Alias for --region select
  --select-window              Click a window with the picker overlay
  --window                     Alias for --select-window

VIDEO:
  --fps N                      Frame rate, 15–120 (config default: 60)
  --quality PRESET             compact | balanced | high | studio | lossless (default: high)
  --format FORMAT              mp4 | mkv | webm (default: mp4)
  --codec CODEC                auto | h264 | hevc | vp9 (auto: H.264 for MP4/MKV, VP9 for WebM)
  --encoder ENCODER            auto | software | vaapi (VAAPI supports H.264/HEVC in MP4/MKV)
  --no-cursor                  Hide the mouse pointer
  --duration SECONDS           Stop automatically after N seconds of active recording
  --countdown SECONDS          Wait 0–10 seconds before starting (config default: 3)

AUDIO & CAMERA:
  --system-audio               Mix desktop audio (PulseAudio/PipeWire monitor)
  --no-system-audio            Record without desktop audio
  --system-audio-source NAME   Pick a specific monitor source (see `reelix devices`)
  --mic                        Mix a microphone (auto-selects the default input)
  --no-mic                     Record without a microphone
  --mic-source NAME            Pick a specific microphone source
  --webcam DEVICE|auto         Overlay a V4L2 webcam (e.g. /dev/video0) in the corner
  --no-webcam                  Disable the webcam overlay
  --webcam-position CORNER     bottom-right | bottom-left | top-right | top-left
  --webcam-width PIXELS        Overlay width, 160–960 (rounded to even; default: 360)

OUTPUT & DEBUG:
  --output PATH, -o PATH       Output file or existing directory
  --dry-run                    Print the FFmpeg command and exit without recording
  -h, --help                   Show this help

EXAMPLES:
  reelix record --duration 10 --system-audio
  reelix record --monitor DVI-I-1 --fps 30 --quality balanced --format mkv
  reelix record --select-region --mic --webcam /dev/video0 --countdown 0
  reelix record --region 100,100,1280,720 --no-cursor --output ~/Videos/demo.mp4

Press Ctrl+C to stop a recording cleanly; the MP4/MKV/WebM is finalized before exit.
";

pub const SCREENSHOT_HELP: &str = "\
reelix screenshot — capture a pixel-accurate screenshot

USAGE:
  reelix screenshot [OPTIONS]

CAPTURE SOURCE (default: full screen):
  --fullscreen                 Capture the whole screen
  --monitor NAME               Capture one xrandr output
  --region X,Y,W,H             Capture an explicit screen region
  --region select              Drag-select a region with the frozen-screen picker
  --select-region              Alias for --region select
  --select-window              Click a window with the picker
  --window                     Alias for --select-window

OUTPUT:
  --output PATH, -o PATH       File path or existing directory
                               (extension .png/.jpg/.jpeg selects the format)
  --format png|jpeg            Output format when the path has no extension
  --delay SECONDS              Wait before capturing (0–60)
  --copy                       Copy the screenshot to the clipboard
  --no-edit                    Accepted for desktop-entry compatibility (CLI never opens the editor)
  -h, --help                   Show this help

The saved file path is printed to stdout; diagnostics go to stderr.

EXAMPLES:
  reelix screenshot
  reelix screenshot --select-region --copy
  reelix screenshot --window --output ~/Pictures/note.png
  reelix screenshot --region 0,0,800,600 --format jpeg
";

pub fn help_for(topic: Option<&str>) -> String {
    match topic.map(|t| t.to_ascii_lowercase()).as_deref() {
        Some("record") | Some("rec") => RECORD_HELP.to_string(),
        Some("screenshot") | Some("shot") | Some("capture") => SCREENSHOT_HELP.to_string(),
        Some("doctor") | Some("check") => "reelix doctor [--json] [--no-color]\n\nChecks the session, displays, FFmpeg devices/encoders/filters, audio, webcam, GPU, output folders and desktop integration. Exits non-zero if a critical check fails.\n".to_string(),
        Some("devices") | Some("list") => "reelix devices\n\nLists monitors, PulseAudio/PipeWire sources, V4L2 webcams, FFmpeg encoders and selected backends.\n".to_string(),
        Some("gui") | Some("studio") => "reelix gui\n\nLaunches the Reelix desktop studio (Studio, Editor, Library, Settings, Doctor).\n".to_string(),
        Some(other) => format!("No help topic '{other}'. Run `reelix help`.\n"),
        None => TOP_HELP.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn empty_command_line_launches_gui() {
        assert_eq!(parse_command(&[]).unwrap(), Command::Gui);
        assert_eq!(parse_command(&args(&["gui"])).unwrap(), Command::Gui);
        assert!(parse_command(&args(&["gui", "--bogus"])).is_err());
    }

    #[test]
    fn version_help_and_unknown_commands() {
        assert_eq!(parse_command(&args(&["--version"])).unwrap(), Command::Version);
        assert_eq!(parse_command(&args(&["-V"])).unwrap(), Command::Version);
        assert_eq!(parse_command(&args(&["help"])).unwrap(), Command::Help(None));
        assert_eq!(
            parse_command(&args(&["help", "record"])).unwrap(),
            Command::Help(Some("record".into()))
        );
        assert!(
            parse_command(&args(&["frobnicate"]))
                .unwrap_err()
                .contains("unknown command")
        );
        assert!(
            parse_command(&args(&["--wat"]))
                .unwrap_err()
                .contains("unknown option")
        );
        assert!(
            parse_command(&args(&["doctor", "--json"])).unwrap()
                == Command::Doctor {
                    json: true,
                    no_color: false
                }
        );
        assert!(parse_command(&args(&["doctor", "--nope"])).is_err());
        assert_eq!(parse_command(&args(&["devices"])).unwrap(), Command::Devices);
        assert!(matches!(
            parse_command(&args(&["__picker", "--mode", "region"])).unwrap(),
            Command::Picker(_)
        ));
    }

    #[test]
    fn record_defaults_have_no_overrides() {
        let parsed = parse_record_args(&[]).unwrap();
        assert_eq!(parsed, RecordArgs::default());
        assert_eq!(parsed.source, SourceArg::Fullscreen);
        assert!(!parsed.help && !parsed.dry_run);
        assert_eq!(parsed.system_audio, None);
    }

    #[test]
    fn record_full_option_set_parses() {
        let parsed = parse_record_args(&args(&[
            "--region",
            "10,20,1280,720",
            "--fps=30",
            "--quality",
            "studio",
            "--format",
            "mkv",
            "--codec",
            "hevc",
            "--encoder",
            "vaapi",
            "--duration",
            "12.5",
            "--output",
            "/tmp/out.mkv",
            "--no-cursor",
            "--system-audio",
            "--system-audio-source",
            "sink.monitor",
            "--mic",
            "--mic-source",
            "alsa_input.mic",
            "--webcam",
            "/dev/video0",
            "--webcam-position",
            "top-left",
            "--webcam-width",
            "480",
            "--countdown",
            "0",
            "--dry-run",
        ]))
        .unwrap();
        assert_eq!(parsed.source, SourceArg::Region(Rect::new(10, 20, 1280, 720)));
        assert_eq!(parsed.fps, Some(30));
        assert_eq!(parsed.quality, Some(Quality::Studio));
        assert_eq!(parsed.container, Some(Container::Mkv));
        assert_eq!(parsed.codec, Some(VideoCodec::Hevc));
        assert_eq!(parsed.encoder, Some(Encoder::Vaapi));
        assert_eq!(parsed.duration_secs, Some(12.5));
        assert_eq!(parsed.output.as_deref(), Some("/tmp/out.mkv"));
        assert_eq!(parsed.capture_cursor, Some(false));
        assert_eq!(parsed.system_audio, Some(true));
        assert_eq!(parsed.system_audio_source.as_deref(), Some("sink.monitor"));
        assert_eq!(parsed.microphone, Some(true));
        assert_eq!(parsed.microphone_source.as_deref(), Some("alsa_input.mic"));
        assert_eq!(parsed.webcam, Some(WebcamArg::Device("/dev/video0".into())));
        assert_eq!(parsed.webcam_position, Some(WebcamPosition::TopLeft));
        assert_eq!(parsed.webcam_width, Some(480));
        assert_eq!(parsed.countdown_secs, Some(0));
        assert!(parsed.dry_run);
    }

    #[test]
    fn record_source_aliases_and_conflicts() {
        assert_eq!(
            parse_record_args(&args(&["--region", "select"])).unwrap().source,
            SourceArg::SelectRegion
        );
        assert_eq!(
            parse_record_args(&args(&["--select-region"])).unwrap().source,
            SourceArg::SelectRegion
        );
        assert_eq!(
            parse_record_args(&args(&["--select-window"])).unwrap().source,
            SourceArg::SelectWindow
        );
        assert_eq!(
            parse_record_args(&args(&["--window"])).unwrap().source,
            SourceArg::SelectWindow
        );
        assert_eq!(
            parse_record_args(&args(&["--monitor", "HDMI-1"])).unwrap().source,
            SourceArg::Monitor("HDMI-1".into())
        );
        // Repeating the same source is fine; mixing distinct sources is an error.
        assert!(parse_record_args(&args(&["--region", "select", "--select-region"])).is_ok());
        assert!(parse_record_args(&args(&["--monitor", "A", "--region", "0,0,10,10"])).is_err());
        assert!(parse_record_args(&args(&["--select-window", "--fullscreen"])).is_err());
    }

    #[test]
    fn record_audio_webcam_toggles() {
        let parsed = parse_record_args(&args(&["--system-audio", "--no-mic"])).unwrap();
        assert_eq!(parsed.system_audio, Some(true));
        assert_eq!(parsed.microphone, Some(false));
        let parsed = parse_record_args(&args(&["--mic-source", "mic1"])).unwrap();
        assert_eq!(parsed.microphone, Some(true));
        assert_eq!(parsed.microphone_source.as_deref(), Some("mic1"));
        let parsed = parse_record_args(&args(&["--webcam", "auto"])).unwrap();
        assert_eq!(parsed.webcam, Some(WebcamArg::Auto));
        let parsed = parse_record_args(&args(&["--no-webcam"])).unwrap();
        assert_eq!(parsed.webcam, Some(WebcamArg::Disable));
        let parsed = parse_record_args(&args(&["--cursor", "--no-system-audio"])).unwrap();
        assert_eq!(parsed.capture_cursor, Some(true));
        assert_eq!(parsed.system_audio, Some(false));
    }

    #[test]
    fn record_invalid_values_are_rejected() {
        for bad in [
            vec!["--fps", "abc"],
            vec!["--fps"],
            vec!["--quality", "ultra"],
            vec!["--format", "avi"],
            vec!["--codec", "mpeg2"],
            vec!["--encoder", "magic"],
            vec!["--duration", "0"],
            vec!["--duration", "-3"],
            vec!["--duration", "NaN"],
            vec!["--countdown", "300"],
            vec!["--webcam-position", "center"],
            vec!["--webcam-width", "wide"],
            vec!["--region", "junk"],
            vec!["--region", "1,2,3"],
            vec!["--unknown"],
            vec!["positional"],
            vec!["--fullscreen=yes"],
            vec!["--dry-run=1"],
            vec!["--quality="],
        ] {
            assert!(parse_record_args(&args(&bad)).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn record_help_short_circuits() {
        let parsed = parse_record_args(&args(&["--fps", "30", "--help", "--bogus"])).unwrap();
        assert!(parsed.help);
    }

    #[test]
    fn screenshot_full_option_set_parses() {
        let parsed = parse_screenshot_args(&args(&[
            "--select-region",
            "--output",
            "/tmp/shot.jpg",
            "--format",
            "jpeg",
            "--delay",
            "1.5",
            "--copy",
            "--no-edit",
        ]))
        .unwrap();
        assert_eq!(parsed.source, SourceArg::SelectRegion);
        assert_eq!(parsed.output.as_deref(), Some("/tmp/shot.jpg"));
        assert_eq!(parsed.format, Some(ScreenshotFormat::Jpeg));
        assert_eq!(parsed.delay_secs, 1.5);
        assert!(parsed.copy);
        assert!(!parsed.help);
        assert_eq!(parse_screenshot_args(&[]).unwrap(), ScreenshotArgs::default());
    }

    #[test]
    fn screenshot_sources_and_errors() {
        assert_eq!(
            parse_screenshot_args(&args(&["--window"])).unwrap().source,
            SourceArg::SelectWindow
        );
        assert_eq!(
            parse_screenshot_args(&args(&["--region", "5,6,70,80"]))
                .unwrap()
                .source,
            SourceArg::Region(Rect::new(5, 6, 70, 80))
        );
        assert_eq!(
            parse_screenshot_args(&args(&["--monitor", "DP-1"]))
                .unwrap()
                .source,
            SourceArg::Monitor("DP-1".into())
        );
        assert!(parse_screenshot_args(&args(&["--delay", "-1"])).is_err());
        assert!(parse_screenshot_args(&args(&["--delay", "61"])).is_err());
        assert!(parse_screenshot_args(&args(&["--window", "--region", "0,0,10,10"])).is_err());
        assert!(parse_screenshot_args(&args(&["--format", "bmp"])).is_err());
        assert!(parse_screenshot_args(&args(&["stray"])).is_err());
        assert!(parse_screenshot_args(&args(&["--wat"])).is_err());
        assert!(parse_screenshot_args(&args(&["--copy-hold-ms", "250"])).is_err());
    }

    #[test]
    fn help_texts_cover_commands_and_options() {
        assert!(TOP_HELP.contains("reelix record") && TOP_HELP.contains("reelix doctor"));
        for option in [
            "--region",
            "--monitor",
            "--quality",
            "--encoder",
            "--mic",
            "--webcam",
            "--dry-run",
            "--duration",
        ] {
            assert!(RECORD_HELP.contains(option), "record help missing {option}");
        }
        for option in ["--select-window", "--format", "--copy", "--delay", "--no-edit"] {
            assert!(
                SCREENSHOT_HELP.contains(option),
                "screenshot help missing {option}"
            );
        }
        assert!(help_for(Some("record")).contains("CAPTURE SOURCE"));
        assert!(help_for(Some("screenshot")).contains("reelix screenshot"));
        assert!(help_for(Some("doctor")).contains("doctor"));
        assert!(help_for(Some("nonsense")).contains("No help topic"));
        assert_eq!(help_for(None), TOP_HELP);
    }
}
