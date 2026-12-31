//! End-to-end CLI tests against the real compiled binary.
//!
//! Display-dependent tests run on the active X11 desktop and skip cleanly on
//! headless CI runners (where cargo test is still exercised by unit tests).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_reelix")
}

fn test_root(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = env::temp_dir().join(format!("reelix-it-{tag}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_test_config(root: &Path) -> PathBuf {
    let config = root.join("config.toml");
    let videos = root.join("videos");
    let shots = root.join("shots");
    let body = format!(
        "output_dir = {:?}\nscreenshot_dir = {:?}\ncountdown_secs = 0\n",
        videos.to_string_lossy(),
        shots.to_string_lossy()
    );
    fs::write(&config, body).unwrap();
    config
}

fn run(config: &Path, args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .env("REELIX_CONFIG", config)
        .output()
        .expect("failed to run reelix binary")
}

fn assert_success(output: &Output, what: &str) {
    assert!(
        output.status.success(),
        "{what} failed with {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn x11_desktop_available() -> bool {
    if env::var_os("DISPLAY").is_none() {
        return false;
    }
    if env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland")) {
        return false;
    }
    // Confirm the X server actually answers.
    Command::new("xrandr")
        .arg("--current")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn version_and_help_are_available_without_a_display() {
    let root = test_root("help");
    let config = write_test_config(&root);
    let version = run(&config, &["--version"]);
    assert_success(&version, "--version");
    let text = String::from_utf8_lossy(&version.stdout);
    assert!(text.contains("reelix 1.0.0"), "version output: {text}");

    for topic in ["record", "screenshot", "doctor", "devices", "gui"] {
        let help = run(&config, &["help", topic]);
        assert_success(&help, "help topic");
        assert!(!help.stdout.is_empty());
    }
    let unknown = run(&config, &["help", "bogus"]);
    assert_eq!(unknown.status.code(), Some(2));
    let bad = run(&config, &["not-a-command"]);
    assert!(!bad.status.success());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn doctor_json_reports_checks() {
    let root = test_root("doctor");
    let config = write_test_config(&root);
    let output = run(&config, &["doctor", "--json"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "doctor --json was not valid JSON: {e}\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert_eq!(value["app"], "reelix");
    let checks = value["checks"].as_array().expect("checks array");
    assert!(
        checks.len() >= 8,
        "expected a thorough report, got {}",
        checks.len()
    );
    let names: Vec<&str> = checks.iter().filter_map(|c| c["name"].as_str()).collect();
    for required in [
        "Session",
        "Displays",
        "FFmpeg",
        "Encoders",
        "Recording",
        "Screenshots",
        "Audio",
        "Recording folder",
    ] {
        assert!(
            names.contains(&required),
            "doctor report missing {required}: {names:?}"
        );
    }
    if x11_desktop_available() && fs::metadata("/usr/bin/ffmpeg").is_ok() {
        assert_success(&output, "doctor --json on X11");
        let failed: Vec<_> = checks.iter().filter(|c| c["status"] == "fail").collect();
        assert!(failed.is_empty(), "unexpected failed checks: {failed:?}");
    }
    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[test]
fn real_x11_screenshot_full_region_and_jpeg() {
    if !x11_desktop_available() {
        eprintln!("skipping real X11 screenshot test: no reachable X11 desktop");
        return;
    }
    let root = test_root("shots");
    let config = write_test_config(&root);
    let png = root.join("region.png");
    let output = run(
        &config,
        &[
            "screenshot",
            "--region",
            "12,16,320,200",
            "--output",
            png.to_str().unwrap(),
            "--no-edit",
        ],
    );
    assert_success(&output, "region screenshot");
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(
        printed.trim() == png.to_string_lossy(),
        "stdout should be the saved path: {printed}"
    );
    assert_eq!(image::image_dimensions(&png).unwrap(), (320, 200));
    assert!(fs::metadata(&png).unwrap().len() > 1_000);
    // PNG magic bytes.
    assert_eq!(&fs::read(&png).unwrap()[..8], b"\x89PNG\r\n\x1a\n");

    let jpg = root.join("region.jpg");
    let output = run(
        &config,
        &[
            "screenshot",
            "--region",
            "12,16,320,200",
            "--output",
            jpg.to_str().unwrap(),
            "--no-edit",
        ],
    );
    assert_success(&output, "region jpeg screenshot");
    assert_eq!(image::image_dimensions(&jpg).unwrap(), (320, 200));
    assert_eq!(&fs::read(&jpg).unwrap()[..2], b"\xff\xd8");

    let full = root.join("full.png");
    let output = run(
        &config,
        &[
            "screenshot",
            "--fullscreen",
            "--output",
            full.to_str().unwrap(),
            "--no-edit",
        ],
    );
    assert_success(&output, "full screenshot");
    let (w, h) = image::image_dimensions(&full).unwrap();
    assert!(w >= 640 && h >= 480, "unexpected full screenshot size {w}x{h}");

    // Malformed region must fail with a helpful error, not capture garbage.
    let bad = run(
        &config,
        &[
            "screenshot",
            "--region",
            "0,0,99999,99999",
            "--output",
            full.to_str().unwrap(),
        ],
    );
    assert!(!bad.status.success());
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(
        stderr.contains("outside") || stderr.contains("desktop bounds"),
        "stderr: {stderr}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[test]
fn real_x11_recording_produces_valid_h264_mp4() {
    if !x11_desktop_available() || fs::metadata("/usr/bin/ffmpeg").is_err() {
        eprintln!("skipping real X11 recording test: no X11 desktop or ffmpeg");
        return;
    }
    let root = test_root("record");
    let config = write_test_config(&root);
    let clip = root.join("clip.mp4");
    let output = run(
        &config,
        &[
            "record",
            "--region",
            "0,0,320,200",
            "--duration",
            "1.2",
            "--fps",
            "30",
            "--quality",
            "compact",
            "--format",
            "mp4",
            "--no-system-audio",
            "--no-cursor",
            "--countdown",
            "0",
            "--output",
            clip.to_str().unwrap(),
        ],
    );
    assert_success(&output, "real X11 recording");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Saved:"), "stdout: {stdout}");
    let size = fs::metadata(&clip).unwrap().len();
    assert!(size > 2_000, "recording too small: {size} bytes");

    if let Ok(probe) = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height",
            "-of",
            "default=noprint_wrappers=1",
            clip.to_str().unwrap(),
        ])
        .output()
        && probe.status.success()
    {
        let text = String::from_utf8_lossy(&probe.stdout);
        assert!(text.contains("codec_name=h264"), "ffprobe: {text}");
        assert!(text.contains("width=320"), "ffprobe: {text}");
        assert!(text.contains("height=200"), "ffprobe: {text}");
    }
    let _ = fs::remove_dir_all(&root);
}
