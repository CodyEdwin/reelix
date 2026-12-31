//! Command-line interface for Reelix: dispatches GUI, recording, screenshots,
//! diagnostics, device listing and the hidden picker helper.

pub mod args;

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use args::{Command, RecordArgs, ScreenshotArgs, SourceArg, WebcamArg, help_for, parse_command};

use crate::config::{Config, Container, ScreenshotFormat};
use crate::doctor::build_report;
use crate::environment::{AudioKind, Environment, RecordingBackend};
use crate::geometry::Rect;
use crate::picker::{self, PickerMode};
use crate::record::{RecordRequest, RecordingSession, WebcamOverlay, build_plan};
use crate::screenshot;
use crate::util;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_signal(_signal: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    INTERRUPTED.store(false, Ordering::SeqCst);
    // SAFETY: `handle_signal` only performs an atomic store, which is
    // async-signal-safe. `signal` is called before spawning recording children.
    unsafe {
        let handler = handle_signal as *const () as libc::sighandler_t;
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGTERM, handler);
    }
}

/// Run the CLI. Returns the process exit code (0 success, 1 runtime failure,
/// 2 usage/cancel, 130 interrupted).
pub fn run(args: &[String]) -> Result<u8, String> {
    let command = parse_command(args)?;
    match command {
        Command::Version => {
            println!("reelix {}", crate::VERSION);
            Ok(0)
        }
        Command::Help(topic) => {
            let known = matches!(
                topic.as_deref().map(|t| t.to_ascii_lowercase()).as_deref(),
                None | Some(
                    "record"
                        | "rec"
                        | "screenshot"
                        | "shot"
                        | "capture"
                        | "doctor"
                        | "check"
                        | "devices"
                        | "list"
                        | "gui"
                        | "studio"
                )
            );
            print!("{}", help_for(topic.as_deref()));
            Ok(if known { 0 } else { 2 })
        }
        Command::Gui => {
            crate::gui::run_gui()?;
            Ok(0)
        }
        Command::Doctor { json, no_color } => cmd_doctor(json, no_color),
        Command::Devices => cmd_devices(),
        Command::Picker(rest) => picker::run_picker_helper(&rest),
        Command::Clipboard(path) => {
            screenshot::serve_clipboard_file(&path)?;
            Ok(0)
        }
        Command::Record(parsed) => {
            if parsed.help {
                print!("{}", args::RECORD_HELP);
                Ok(0)
            } else {
                cmd_record(parsed)
            }
        }
        Command::Screenshot(parsed) => {
            if parsed.help {
                print!("{}", args::SCREENSHOT_HELP);
                Ok(0)
            } else {
                cmd_screenshot(parsed)
            }
        }
    }
}

fn load_config() -> Config {
    let (config, warning) = Config::load_or_default();
    if let Some(warning) = warning {
        eprintln!("reelix: warning: {warning}");
    }
    config
}

fn cmd_doctor(json: bool, no_color: bool) -> Result<u8, String> {
    let config = load_config();
    let env = Environment::detect();
    let report = build_report(&env, &config);
    if json {
        println!("{}", report.to_json());
    } else {
        let color = !no_color && io::stdout().is_terminal();
        print!("{}", report.render_text(color));
    }
    Ok(if report.ok() { 0 } else { 1 })
}

fn cmd_devices() -> Result<u8, String> {
    let env = Environment::detect();
    let config = load_config();
    println!("Session");
    println!(
        "  {} · {} · display {}",
        env.session.session_type.label(),
        env.session.desktop,
        env.session.display_label()
    );
    println!("  recording backend: {}", env.recording_backend().label());
    println!("  screenshot backend: {}", env.screenshot_backend().label());
    println!();
    println!("Monitors");
    if env.monitors.is_empty() {
        println!("  (none detected)");
    }
    for monitor in &env.monitors {
        println!(
            "  {:<12} {}x{}+{}+{}",
            monitor.name, monitor.rect.width, monitor.rect.height, monitor.rect.x, monitor.rect.y
        );
    }
    println!("  virtual desktop: {}", env.virtual_bounds());
    println!();
    println!("Audio");
    if env.audio.sources.is_empty() {
        println!("  (no PulseAudio/PipeWire sources detected)");
    } else {
        println!(
            "  server: {}",
            env.audio.server_name.as_deref().unwrap_or("PulseAudio/PipeWire")
        );
        let selected_monitor = env.audio.select_monitor(config.system_audio_source.as_deref());
        let selected_mic = env.audio.select_microphone(config.microphone_source.as_deref());
        for source in &env.audio.sources {
            let mark = if selected_monitor.is_some_and(|m| m.name == source.name)
                || selected_mic.is_some_and(|m| m.name == source.name)
            {
                "*"
            } else {
                " "
            };
            println!(
                " {mark} [{}] {:<11} {}",
                source.kind.label(),
                source.name,
                source.friendly_name()
            );
        }
    }
    println!();
    println!("Webcams");
    if env.webcams.is_empty() {
        println!("  (no /dev/video* devices)");
    }
    for webcam in &env.webcams {
        println!("  {} · {}", webcam.device, webcam.name);
    }
    println!();
    println!("FFmpeg");
    match &env.ffmpeg.path {
        Some(path) => println!(
            "  {} · version {}",
            path.display(),
            env.ffmpeg.version.as_deref().unwrap_or("unknown")
        ),
        None => println!("  (not found in PATH)"),
    }
    println!(
        "  encoders (software): {}",
        list_or_none(&env.ffmpeg.software_encoders())
    );
    println!(
        "  encoders (hardware): {}",
        list_or_none(&env.ffmpeg.hardware_encoders())
    );
    println!(
        "  devices: {}",
        list_or_none(&env.ffmpeg.devices.iter().map(String::as_str).collect::<Vec<_>>())
    );
    println!();
    println!("GPU render nodes");
    if env.render_nodes.is_empty() {
        println!("  (none)");
    }
    for node in &env.render_nodes {
        println!("  {}", node.display());
    }
    Ok(0)
}

fn list_or_none(items: &[&str]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.join(", ")
    }
}

/// Resolve the output file and effective container for `record`.
///
/// - No `--output`: timestamped file in `default_dir`.
/// - Existing directory or trailing slash: timestamped file inside it.
/// - Extension `.mp4/.mkv/.webm`: selects the container when `--format` was not given.
/// - Explicit `--format` conflicting with a recognized extension is an error.
pub fn resolve_recording_output(
    output_arg: Option<&str>,
    default_dir: &Path,
    config_container: Container,
    explicit_container: Option<Container>,
) -> Result<(PathBuf, Container), String> {
    let stamp = util::file_stamp();
    let stem = format!("reelix-{stamp}");
    let Some(raw) = output_arg else {
        fs::create_dir_all(default_dir)
            .map_err(|e| format!("cannot create recording folder {}: {e}", default_dir.display()))?;
        let path = util::unique_path(default_dir, &stem, config_container.extension());
        return Ok((path, config_container));
    };
    let wants_dir = raw.ends_with('/') || raw == "~";
    let mut path = util::expand_tilde(raw);
    if wants_dir || path.is_dir() {
        fs::create_dir_all(&path)
            .map_err(|e| format!("cannot create recording folder {}: {e}", path.display()))?;
        let container = explicit_container.unwrap_or(config_container);
        let file = util::unique_path(&path, &stem, container.extension());
        return Ok((file, container));
    }
    if path.file_name().is_none() {
        return Err(format!("invalid output path '{raw}'"));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let container = match (ext.as_deref(), explicit_container) {
        (None, Some(explicit)) => {
            path.set_extension(explicit.extension());
            explicit
        }
        (None, None) => {
            path.set_extension(config_container.extension());
            config_container
        }
        (Some(ext), Some(explicit)) => {
            let from_ext = Container::parse(ext)
                .map_err(|_| format!("unsupported output extension '.{ext}' (use .mp4, .mkv or .webm)"))?;
            if from_ext != explicit {
                return Err(format!(
                    "output extension '.{ext}' conflicts with --format {} — use .{} or drop --format",
                    explicit.label().to_ascii_lowercase(),
                    explicit.extension()
                ));
            }
            explicit
        }
        (Some(ext), None) => Container::parse(ext)
            .map_err(|_| format!("unsupported output extension '.{ext}' (use .mp4, .mkv or .webm)"))?,
    };
    Ok((path, container))
}

/// Resolve the output file and format for `screenshot`.
pub fn resolve_screenshot_output(
    output_arg: Option<&str>,
    explicit_format: Option<ScreenshotFormat>,
    default_dir: &Path,
    config_format: ScreenshotFormat,
) -> Result<(PathBuf, ScreenshotFormat), String> {
    let stamp = util::file_stamp();
    let stem = format!("reelix-{stamp}");
    let Some(raw) = output_arg else {
        fs::create_dir_all(default_dir)
            .map_err(|e| format!("cannot create screenshot folder {}: {e}", default_dir.display()))?;
        let format = explicit_format.unwrap_or(config_format);
        let path = util::unique_path(default_dir, &stem, format.extension());
        return Ok((path, format));
    };
    let wants_dir = raw.ends_with('/') || raw == "~";
    let mut path = util::expand_tilde(raw);
    if wants_dir || path.is_dir() {
        fs::create_dir_all(&path)
            .map_err(|e| format!("cannot create screenshot folder {}: {e}", path.display()))?;
        let format = explicit_format.unwrap_or(config_format);
        let file = util::unique_path(&path, &stem, format.extension());
        return Ok((file, format));
    }
    if path.file_name().is_none() {
        return Err(format!("invalid output path '{raw}'"));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let format = match (ext.as_deref(), explicit_format) {
        (None, Some(explicit)) => {
            path.set_extension(explicit.extension());
            explicit
        }
        (None, None) => {
            path.set_extension(config_format.extension());
            config_format
        }
        (Some(ext), Some(explicit)) => {
            let from_ext = ScreenshotFormat::parse(ext)
                .map_err(|_| format!("unsupported image extension '.{ext}' (use .png, .jpg or .jpeg)"))?;
            if from_ext != explicit {
                return Err(format!(
                    "output extension '.{ext}' conflicts with --format {} — use .{} or drop --format",
                    explicit.label().to_ascii_lowercase(),
                    explicit.extension()
                ));
            }
            explicit
        }
        (Some(ext), None) => ScreenshotFormat::parse(ext)
            .map_err(|_| format!("unsupported image extension '.{ext}' (use .png, .jpg or .jpeg)"))?,
    };
    Ok((path, format))
}

/// Validate that a requested capture region lies inside the desktop bounds.
pub fn validate_region(region: Rect, bounds: Rect) -> Result<Rect, String> {
    if region.is_empty() {
        return Err("capture region has zero width or height".to_string());
    }
    if region.x < bounds.x
        || region.y < bounds.y
        || region.right() > bounds.right()
        || region.bottom() > bounds.bottom()
    {
        return Err(format!(
            "region {region} lies outside the desktop bounds {bounds} (x {}..{}, y {}..{})",
            bounds.x,
            bounds.right(),
            bounds.y,
            bounds.bottom()
        ));
    }
    Ok(region)
}

fn resolve_source(env: &Environment, source: &SourceArg) -> Result<Rect, String> {
    let bounds = env.virtual_bounds();
    match source {
        SourceArg::Fullscreen => Ok(bounds),
        SourceArg::Monitor(name) => env.monitor_named(name).map(|m| m.rect).ok_or_else(|| {
            let available: Vec<&str> = env.monitors.iter().map(|m| m.name.as_str()).collect();
            if available.is_empty() {
                format!("monitor '{name}' not found (no monitors detected)")
            } else {
                format!("monitor '{name}' not found (available: {})", available.join(", "))
            }
        }),
        SourceArg::Region(rect) => validate_region(*rect, bounds),
        SourceArg::SelectRegion => {
            let selected = picker::select(env, PickerMode::Region)?;
            match selected {
                Some(rect) => validate_region(rect, bounds),
                None => Err("selection cancelled".to_string()),
            }
        }
        SourceArg::SelectWindow => {
            let selected = picker::select(env, PickerMode::Window)?;
            match selected {
                Some(rect) => validate_region(rect, bounds),
                None => Err("selection cancelled".to_string()),
            }
        }
    }
}

fn cmd_record(parsed: RecordArgs) -> Result<u8, String> {
    let config = load_config();
    let env = Environment::detect();

    match env.recording_backend() {
        RecordingBackend::X11Ffmpeg => {}
        RecordingBackend::WaylandWfRecorder if env.helpers.has("wf-recorder") => {
            return record_wayland_wf_recorder(&parsed, &env, &config);
        }
        RecordingBackend::WaylandGpuScreenRecorder => {
            return Err(
                "Wayland recording through gpu-screen-recorder is not automated yet. Install wf-recorder (wlroots) or run `gpu-screen-recorder -w screen -f 60 -o out.mp4` directly; see README → Wayland."
                    .to_string(),
            );
        }
        backend => {
            return Err(format!(
                "recording is not available ({}) — run `reelix doctor` for diagnostics and hints",
                backend.label()
            ));
        }
    }

    let display = env
        .session
        .display
        .clone()
        .ok_or_else(|| "DISPLAY is not set — X11 recording needs a display".to_string())?;
    let region = resolve_source(&env, &parsed.source)?;

    let fps = parsed.fps.unwrap_or(config.fps);
    if !(15..=120).contains(&fps) {
        return Err(format!("--fps must be between 15 and 120, got {fps}"));
    }
    let quality = parsed.quality.unwrap_or(config.quality);
    let default_dir = Config::resolved_dir(&config.output_dir);
    let (output, container) = resolve_recording_output(
        parsed.output.as_deref(),
        &default_dir,
        config.container,
        parsed.container,
    )?;
    let video_codec = parsed.codec.unwrap_or(config.video_codec);
    let encoder = parsed.encoder.unwrap_or(config.encoder);

    // Audio source resolution.
    let want_system = parsed.system_audio.unwrap_or(config.record_system_audio);
    let system_source = if want_system {
        let configured = parsed
            .system_audio_source
            .clone()
            .or_else(|| config.system_audio_source.clone());
        resolve_audio_source(
            &env,
            AudioKind::Monitor,
            configured.as_deref(),
            parsed.system_audio_source.is_some(),
            "system audio",
        )?
    } else {
        None
    };
    let want_mic = parsed.microphone.unwrap_or(config.record_microphone);
    let mic_source = if want_mic {
        let configured = parsed
            .microphone_source
            .clone()
            .or_else(|| config.microphone_source.clone());
        resolve_audio_source(
            &env,
            AudioKind::Microphone,
            configured.as_deref(),
            parsed.microphone_source.is_some(),
            "microphone",
        )?
    } else {
        None
    };

    // Webcam overlay resolution.
    let (webcam_enabled, configured_device) = match &parsed.webcam {
        Some(WebcamArg::Disable) => (false, None),
        Some(WebcamArg::Auto) => (true, None),
        Some(WebcamArg::Device(device)) => (true, Some(device.clone())),
        None => (config.webcam_enabled, config.webcam_device.clone()),
    };
    let webcam = if webcam_enabled {
        let device = configured_device
            .or_else(|| env.webcams.first().map(|w| w.device.clone()))
            .ok_or_else(|| "webcam overlay requested, but no /dev/video* device was found".to_string())?;
        Some(WebcamOverlay::new(
            device,
            parsed.webcam_position.unwrap_or(config.webcam_position),
            parsed.webcam_width.unwrap_or(config.webcam_width),
        ))
    } else {
        None
    };

    let mut request = RecordRequest::new(output.clone(), display, region);
    request.fps = fps;
    request.quality = quality;
    request.container = container;
    request.video_codec = video_codec;
    request.encoder = encoder;
    request.capture_cursor = parsed.capture_cursor.unwrap_or(config.capture_cursor);
    request.system_audio = system_source;
    request.microphone = mic_source;
    request.webcam = webcam;
    request.duration = parsed.duration_secs.map(Duration::from_secs_f64);
    if let Some(node) = env.render_nodes.first() {
        request.vaapi_device = node.clone();
    }

    let plan = build_plan(&request, &env.ffmpeg.program()).map_err(|e| e.to_string())?;
    if parsed.dry_run {
        println!("{}", plan.command_line());
        return Ok(0);
    }

    install_signal_handlers();
    let countdown = parsed.countdown_secs.unwrap_or(config.countdown_secs).min(10);
    if countdown > 0 {
        for remaining in (1..=countdown).rev() {
            if INTERRUPTED.load(Ordering::SeqCst) {
                eprintln!("\nCancelled.");
                return Ok(130);
            }
            eprintln!("Recording starts in {remaining}…  (Ctrl+C to cancel)");
            sleep_interruptible(Duration::from_secs(1));
        }
        if INTERRUPTED.load(Ordering::SeqCst) {
            eprintln!("\nCancelled.");
            return Ok(130);
        }
    }

    eprintln!(
        "● Recording {} · {} fps · {} · {} → {}",
        region,
        fps,
        quality.label(),
        plan.resolved_codec.label(),
        output.display()
    );
    if let Some(cam) = &request.webcam {
        eprintln!("  webcam: {} ({})", cam.device, cam.position.label());
    }
    if request.system_audio.is_some() || request.microphone.is_some() {
        eprintln!(
            "  audio: desktop={} · mic={}",
            request.system_audio.as_deref().unwrap_or("off"),
            request.microphone.as_deref().unwrap_or("off")
        );
    }

    let session = RecordingSession::start(plan, &request).map_err(|e| format!("recording failed: {e}"))?;
    let stderr_tty = io::stderr().is_terminal();
    let mut last_progress = Instant::now() - Duration::from_secs(2);
    let result = loop {
        let status = session.status();
        if INTERRUPTED.load(Ordering::SeqCst) {
            if stderr_tty {
                eprint!("\r\x1b[2K");
            }
            eprintln!("Stopping recording and finalizing…");
            break session.stop();
        }
        if !status.state.is_active() {
            break session.wait();
        }
        if stderr_tty && last_progress.elapsed() >= Duration::from_millis(900) {
            eprint!(
                "\r● {}  {}  {}  {} segment(s)   ",
                status.state.label(),
                util::human_clock(status.elapsed.as_secs_f64()),
                util::human_bytes(status.file_size),
                status.segments
            );
            let _ = io::stderr().flush();
            last_progress = Instant::now();
        }
        thread::sleep(Duration::from_millis(70));
    };
    if stderr_tty {
        eprint!("\r\x1b[2K");
        let _ = io::stderr().flush();
    }
    match result {
        Ok(summary) => {
            println!(
                "Saved: {} ({}, {}, {} segment(s))",
                summary.output.display(),
                util::human_duration(summary.duration),
                util::human_bytes(summary.size),
                summary.segments
            );
            Ok(0)
        }
        Err(err) => {
            eprintln!("reelix: recording failed: {err}");
            Ok(1)
        }
    }
}

fn sleep_interruptible(duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline && !INTERRUPTED.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(50));
    }
}

/// Resolve a PulseAudio/PipeWire source of the requested kind. An explicit
/// missing source is an error; an absent optional device prints a note.
fn resolve_audio_source(
    env: &Environment,
    kind: AudioKind,
    configured: Option<&str>,
    explicit: bool,
    label: &str,
) -> Result<Option<String>, String> {
    if let Some(name) = configured {
        if let Some(source) = env
            .audio
            .sources
            .iter()
            .find(|s| s.name == name && s.kind == kind)
        {
            return Ok(Some(source.name.clone()));
        }
        // A configured override that disappeared (e.g. unplugged USB mic) is not fatal
        // unless it was explicitly requested on this command line.
        if explicit {
            return Err(format!(
                "{label} source '{name}' was not found — run `reelix devices` to list sources"
            ));
        }
    }
    let fallback = match kind {
        AudioKind::Monitor => env.audio.select_monitor(None),
        AudioKind::Microphone => env.audio.select_microphone(None),
        AudioKind::Other => None,
    };
    match fallback {
        Some(source) => Ok(Some(source.name.clone())),
        None => {
            if explicit {
                return Err(format!(
                    "no {label} source is available — run `reelix devices` to inspect audio devices"
                ));
            }
            eprintln!("reelix: note: no {label} source available; continuing without it");
            Ok(None)
        }
    }
}

fn cmd_screenshot(parsed: ScreenshotArgs) -> Result<u8, String> {
    let config = load_config();
    let env = Environment::detect();
    let region = match &parsed.source {
        SourceArg::Fullscreen => None,
        other => Some(resolve_source(&env, other)?),
    };
    if parsed.delay_secs > 0.0 {
        eprintln!("Capturing in {:.1}s…", parsed.delay_secs);
        thread::sleep(Duration::from_secs_f64(parsed.delay_secs));
    }
    let default_dir = Config::resolved_dir(&config.screenshot_dir);
    let (path, format) = resolve_screenshot_output(
        parsed.output.as_deref(),
        parsed.format,
        &default_dir,
        config.screenshot_format,
    )?;
    let capture = screenshot::capture(&env, region)?;
    screenshot::save_image(&capture.image, &path, format, config.jpeg_quality)?;
    eprintln!(
        "Captured {}×{} {} with {}",
        capture.image.width(),
        capture.image.height(),
        format.label(),
        capture.backend.label()
    );
    if parsed.copy {
        match screenshot::copy_to_clipboard_daemon(&capture.image) {
            Ok(()) => eprintln!("Copied to clipboard (background helper will serve it until replaced)"),
            Err(err) => eprintln!("reelix: warning: {err}"),
        }
    }
    // Machine-readable output: the saved path alone on stdout.
    println!("{}", path.display());
    Ok(0)
}

/// Minimal experimental Wayland recording through `wf-recorder` (wlroots).
/// Pause/resume, webcam overlays and encoder matrices are X11-FFmpeg features.
fn record_wayland_wf_recorder(parsed: &RecordArgs, env: &Environment, config: &Config) -> Result<u8, String> {
    let wf = env
        .helpers
        .path("wf-recorder")
        .ok_or_else(|| "wf-recorder is not installed".to_string())?;
    let default_dir = Config::resolved_dir(&config.output_dir);
    let (output, container) = resolve_recording_output(
        parsed.output.as_deref(),
        &default_dir,
        config.container,
        parsed.container,
    )?;
    let fps = parsed.fps.unwrap_or(config.fps);
    if !(15..=120).contains(&fps) {
        return Err(format!("--fps must be between 15 and 120, got {fps}"));
    }
    if parsed.webcam.is_some() || config.webcam_enabled {
        return Err("webcam overlays are not supported by the wf-recorder Wayland backend — use X11 or disable the webcam".to_string());
    }
    let mut command = std::process::Command::new(wf);
    command.arg("-f").arg(&output).arg("-r").arg(fps.to_string());
    if let SourceArg::Region(rect) = &parsed.source {
        let bounds = env.virtual_bounds();
        let rect = validate_region(*rect, bounds)?;
        command
            .arg("-g")
            .arg(format!("{}x{}+{}+{}", rect.width, rect.height, rect.x, rect.y));
    }
    if let SourceArg::SelectRegion = &parsed.source {
        return Err("wf-recorder accepts an explicit --region X,Y,W,H (or --fullscreen); install slurp for interactive selection".to_string());
    }
    let want_system = parsed.system_audio.unwrap_or(config.record_system_audio);
    if want_system {
        let source = resolve_audio_source(env, AudioKind::Monitor, None, false, "system audio")?;
        if let Some(source) = source {
            command.arg("-a").arg(source);
        }
    }
    let codec = match (parsed.codec.unwrap_or(config.video_codec), container) {
        (crate::config::VideoCodec::Auto, Container::Webm)
        | (crate::config::VideoCodec::Vp9, Container::Webm) => "libvpx-vp9",
        (crate::config::VideoCodec::Auto, _) | (crate::config::VideoCodec::H264, _) => "libx264",
        (crate::config::VideoCodec::Hevc, _) => "libx265",
        (crate::config::VideoCodec::Vp9, _) => return Err("VP9 requires --format webm".to_string()),
    };
    let quality = parsed.quality.unwrap_or(config.quality);
    let preset = quality.x264_preset();
    let crf = quality.crf();
    command
        .arg("-c")
        .arg(codec)
        .arg("-p")
        .arg(format!("preset={preset}"))
        .arg("-p")
        .arg(format!("crf={crf}"));
    if let Some(duration) = parsed.duration_secs {
        command.arg("-d").arg(format!("{duration}"));
    }
    if parsed.dry_run {
        println!("{:?}", command);
        return Ok(0);
    }
    eprintln!(
        "● Recording with wf-recorder · {} fps · {} → {}",
        fps,
        quality.label(),
        output.display()
    );
    let status = command
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("cannot start wf-recorder: {e}"))?;
    if status.success() {
        println!("Saved: {}", output.display());
        Ok(0)
    } else {
        Err(format!("wf-recorder exited with {status}"))
    }
}

/// Path display helper for tests: ensure trailing-slash directories are handled.
pub fn looks_like_directory(raw: &str) -> bool {
    raw.ends_with('/') || Path::new(raw).is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("reelix-cli-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn recording_output_defaults_to_timestamped_file() {
        let dir = temp_dir("rec-default");
        let (path, container) = resolve_recording_output(None, &dir, Container::Mp4, None).unwrap();
        assert_eq!(container, Container::Mp4);
        assert_eq!(path.parent().unwrap(), dir);
        assert!(path.file_name().unwrap().to_string_lossy().starts_with("reelix-"));
        assert_eq!(path.extension().unwrap(), "mp4");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recording_output_infers_container_from_extension() {
        let dir = temp_dir("rec-ext");
        let (path, container) = resolve_recording_output(
            Some(dir.join("demo.webm").to_str().unwrap()),
            &dir,
            Container::Mp4,
            None,
        )
        .unwrap();
        assert_eq!(container, Container::Webm);
        assert_eq!(path.file_name().unwrap(), "demo.webm");

        let (path, container) = resolve_recording_output(
            Some(dir.join("demo").to_str().unwrap()),
            &dir,
            Container::Mkv,
            None,
        )
        .unwrap();
        assert_eq!(container, Container::Mkv);
        assert_eq!(path.file_name().unwrap(), "demo.mkv");

        let (path, container) = resolve_recording_output(
            Some(dir.join("clip").to_str().unwrap()),
            &dir,
            Container::Mp4,
            Some(Container::Webm),
        )
        .unwrap();
        assert_eq!(container, Container::Webm);
        assert_eq!(path.file_name().unwrap(), "clip.webm");
    }

    #[test]
    fn recording_output_rejects_conflicts_and_bad_extensions() {
        let dir = temp_dir("rec-bad");
        let err = resolve_recording_output(
            Some(dir.join("clip.mp4").to_str().unwrap()),
            &dir,
            Container::Mp4,
            Some(Container::Mkv),
        )
        .unwrap_err();
        assert!(err.contains("conflicts"), "{err}");
        let err = resolve_recording_output(
            Some(dir.join("clip.avi").to_str().unwrap()),
            &dir,
            Container::Mp4,
            None,
        )
        .unwrap_err();
        assert!(err.contains("unsupported output extension"), "{err}");
        let err = resolve_recording_output(
            Some(dir.join("clip.avi").to_str().unwrap()),
            &dir,
            Container::Mp4,
            Some(Container::Mp4),
        )
        .unwrap_err();
        assert!(err.contains("unsupported output extension"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recording_output_into_existing_or_trailing_slash_directory() {
        let dir = temp_dir("rec-dir");
        let sub = dir.join("takes");
        fs::create_dir_all(&sub).unwrap();
        let (path, container) =
            resolve_recording_output(Some(sub.to_str().unwrap()), &dir, Container::Mp4, None).unwrap();
        assert_eq!(container, Container::Mp4);
        assert_eq!(path.parent().unwrap(), sub);
        let new_dir = dir.join("new-takes");
        let raw = format!("{}/", new_dir.display());
        let (path, container) = resolve_recording_output(Some(&raw), &dir, Container::Mkv, None).unwrap();
        assert_eq!(container, Container::Mkv);
        assert!(new_dir.is_dir());
        assert_eq!(path.parent().unwrap(), new_dir);
        assert_eq!(path.extension().unwrap(), "mkv");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn screenshot_output_defaults_and_extensions() {
        let dir = temp_dir("shot-out");
        let (path, format) = resolve_screenshot_output(None, None, &dir, ScreenshotFormat::Png).unwrap();
        assert_eq!(format, ScreenshotFormat::Png);
        assert_eq!(path.extension().unwrap(), "png");
        assert!(path.starts_with(&dir));
        let backup = dir.join("backup");
        let backup_arg = format!("{}/", backup.display());
        let (path, format) =
            resolve_screenshot_output(Some(&backup_arg), None, &dir, ScreenshotFormat::Jpeg).unwrap();
        assert_eq!(format, ScreenshotFormat::Jpeg);
        assert_eq!(path.extension().unwrap(), "jpg");
        assert_eq!(path.parent().unwrap(), backup);

        let jpg = dir.join("note.JPG");
        let (path, format) =
            resolve_screenshot_output(Some(jpg.to_str().unwrap()), None, &dir, ScreenshotFormat::Png)
                .unwrap();
        assert_eq!(format, ScreenshotFormat::Jpeg);
        assert_eq!(path, jpg);

        let plain = dir.join("plain");
        let (path, format) =
            resolve_screenshot_output(Some(plain.to_str().unwrap()), None, &dir, ScreenshotFormat::Png)
                .unwrap();
        assert_eq!(format, ScreenshotFormat::Png);
        assert_eq!(path.file_name().unwrap(), "plain.png");

        let err = resolve_screenshot_output(
            Some(dir.join("x.bmp").to_str().unwrap()),
            None,
            &dir,
            ScreenshotFormat::Png,
        )
        .unwrap_err();
        assert!(err.contains("unsupported image extension"), "{err}");
        let err = resolve_screenshot_output(
            Some(dir.join("x.jpg").to_str().unwrap()),
            Some(ScreenshotFormat::Png),
            &dir,
            ScreenshotFormat::Png,
        )
        .unwrap_err();
        assert!(err.contains("conflicts"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn region_validation() {
        let bounds = Rect::new(0, 0, 1600, 900);
        assert_eq!(
            validate_region(Rect::new(10, 10, 100, 100), bounds).unwrap(),
            Rect::new(10, 10, 100, 100)
        );
        assert_eq!(
            validate_region(Rect::new(0, 0, 1600, 900), bounds).unwrap(),
            bounds
        );
        assert!(validate_region(Rect::new(1500, 0, 200, 100), bounds).is_err());
        assert!(validate_region(Rect::new(-1, 0, 100, 100), bounds).is_err());
        assert!(validate_region(Rect::new(0, 0, 0, 100), bounds).is_err());
    }

    #[test]
    fn cli_errors_for_unknown_command() {
        let err = run(&["does-not-exist".to_string()]).unwrap_err();
        assert!(err.contains("unknown command"));
    }

    #[test]
    fn cli_help_and_version_exit_success() {
        assert_eq!(run(&["--version".to_string()]).unwrap(), 0);
        assert_eq!(run(&["help".to_string()]).unwrap(), 0);
        assert_eq!(run(&["help".to_string(), "record".to_string()]).unwrap(), 0);
        assert_eq!(run(&["help".to_string(), "bogus".to_string()]).unwrap(), 2);
        assert_eq!(run(&["record".to_string(), "--help".to_string()]).unwrap(), 0);
        assert_eq!(run(&["screenshot".to_string(), "--help".to_string()]).unwrap(), 0);
        assert_eq!(run(&["gui".to_string(), "--help".to_string()]).unwrap(), 0);
    }

    #[test]
    fn directory_helper() {
        assert!(looks_like_directory("/tmp/"));
        assert!(!looks_like_directory("/definitely/not/here/reelix"));
    }
}
