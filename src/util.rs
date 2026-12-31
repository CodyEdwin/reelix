//! Small shared utilities: paths, timestamps, formatting, PATH lookup, colors.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Home directory from `$HOME` (falling back to the current directory).
pub fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// XDG base directory helper: uses `$name` when set and absolute, otherwise `$HOME/<fallback>`.
pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    if let Some(value) = env::var_os(var) {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return path;
        }
    }
    home_dir().join(fallback)
}

pub fn config_dir() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", ".config").join("reelix")
}

pub fn config_path() -> PathBuf {
    // REELIX_CONFIG lets tests and power users isolate configuration.
    if let Some(custom) = env::var_os("REELIX_CONFIG")
        && !custom.is_empty()
    {
        return PathBuf::from(custom);
    }
    config_dir().join("config.toml")
}

pub fn state_dir() -> PathBuf {
    xdg_dir("XDG_STATE_HOME", ".local/state").join("reelix")
}

pub fn cache_dir() -> PathBuf {
    xdg_dir("XDG_CACHE_HOME", ".cache").join("reelix")
}

/// Expand a leading `~` or `~/` to the user's home directory.
pub fn expand_tilde(input: &str) -> PathBuf {
    if input == "~" {
        return home_dir();
    }
    if let Some(rest) = input.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    PathBuf::from(input)
}

/// A broken-down local wall-clock timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl LocalTime {
    pub fn now() -> Self {
        Self::from_unix(unix_secs_now())
    }

    /// Convert Unix seconds to local time using libc's thread-safe `localtime_r`.
    pub fn from_unix(secs: i64) -> Self {
        // SAFETY: `localtime_r` writes into the provided, zero-initialized `tm`
        // and only reads the pointer to the local `time_t`. Both outlive the call.
        unsafe {
            let time = secs as libc::time_t;
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&time, &mut tm).is_null() {
                return Self::from_unix_utc(secs);
            }
            Self {
                year: tm.tm_year + 1900,
                month: (tm.tm_mon + 1) as u32,
                day: tm.tm_mday as u32,
                hour: tm.tm_hour as u32,
                minute: tm.tm_min as u32,
                second: tm.tm_sec as u32,
            }
        }
    }

    /// Deterministic UTC fallback (also used by tests).
    pub fn from_unix_utc(secs: i64) -> Self {
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        Self {
            year,
            month,
            day,
            hour: (rem / 3600) as u32,
            minute: ((rem % 3600) / 60) as u32,
            second: (rem % 60) as u32,
        }
    }

    /// `YYYYMMDD-HHMMSS`, used in default capture filenames (local time).
    pub fn compact(&self) -> String {
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// `YYYY-MM-DD`, used for dated folders and changelog-style stamps.
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `HH:MM:SS` wall-clock time.
    pub fn clock(&self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }
}

fn unix_secs_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01 → Y-M-D).
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year as i32, m as u32, d as u32)
}

/// Compact local timestamp for default filenames, e.g. `20261231-064501`.
pub fn file_stamp() -> String {
    LocalTime::now().compact()
}

/// Default output directory for recordings: `~/Videos/Reelix`.
pub fn default_recording_dir() -> PathBuf {
    home_dir().join("Videos").join("Reelix")
}

/// Default output directory for screenshots: `~/Pictures/Reelix`.
pub fn default_screenshot_dir() -> PathBuf {
    home_dir().join("Pictures").join("Reelix")
}

/// Format a duration as `MM:SS` (or `HH:MM:SS` after one hour).
pub fn human_duration(duration: Duration) -> String {
    human_clock(duration.as_secs_f64())
}

/// Format seconds as `MM:SS` (or `HH:MM:SS`), rounding down.
pub fn human_clock(seconds: f64) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.floor() as u64
    } else {
        0
    };
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Human-readable byte count using binary units.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Make a user-supplied label safe to use as a filename stem.
pub fn sanitize_filename(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.trim().chars() {
        let mapped = match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            c if c.is_control() => '_',
            c => c,
        };
        if !(mapped == '_' && out.ends_with('_')) {
            out.push(mapped);
        }
    }
    let trimmed = out
        .trim_matches(|c: char| c == '.' || c == '_' || c.is_whitespace())
        .to_string();
    let mut result: String = trimmed.chars().take(120).collect();
    if result.is_empty() {
        result = "capture".to_string();
    }
    result
}

/// Return `dir/stem.ext`, or `dir/stem-2.ext`, `dir/stem-3.ext`, … so an
/// existing file is never overwritten.
pub fn unique_path(dir: &Path, stem: &str, extension: &str) -> PathBuf {
    let stem = sanitize_filename(stem);
    let ext = extension.trim_start_matches('.');
    let candidate = |name: &str| {
        let filename = if ext.is_empty() {
            name.to_string()
        } else {
            format!("{name}.{ext}")
        };
        dir.join(filename)
    };
    let first = candidate(&stem);
    if !first.exists() {
        return first;
    }
    for index in 2..10_000u32 {
        let next = candidate(&format!("{stem}-{index}"));
        if !next.exists() {
            return next;
        }
    }
    candidate(&format!("{stem}-{}", unix_secs_now()))
}

/// Search `$PATH` for an executable file.
pub fn find_in_path(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let path = PathBuf::from(name);
        return is_executable(&path).then_some(path);
    }
    let paths = env::var_os("PATH")?;
    env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|path| is_executable(path))
}

fn is_executable(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(meta) => meta.is_file() && meta.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

pub fn command_exists(name: &str) -> bool {
    find_in_path(name).is_some()
}

/// Run a command and return trimmed stdout, or `None` when the binary is
/// missing, exits non-zero or prints invalid UTF-8.
pub fn run_stdout(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Create `path` (and parents) if needed and check that it is a writable directory.
pub fn ensure_writable_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    let meta = fs::metadata(path).map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
    if !meta.is_dir() {
        return Err(format!("{} is not a directory", path.display()));
    }
    let probe = path.join(format!(".reelix-write-test-{}", std::process::id()));
    fs::write(&probe, b"ok").map_err(|e| format!("{} is not writable: {e}", path.display()))?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

/// Create `dir` if needed and return a timestamped, collision-free capture path
/// (`reelix-YYYYMMDD-HHMMSS.ext`).
pub fn default_capture_path(dir: &Path, extension: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot create output folder {}: {e}", dir.display()))?;
    Ok(unique_path(dir, &format!("reelix-{}", file_stamp()), extension))
}

/// Unique temporary path under the system temp directory.
pub fn temp_path(prefix: &str, extension: &str) -> PathBuf {
    let dir = env::temp_dir().join("reelix");
    let _ = fs::create_dir_all(&dir);
    unique_path(
        &dir,
        &format!("{prefix}-{}-{}", std::process::id(), file_stamp()),
        extension,
    )
}

/// Parse `#RRGGBB` or `#RGB` into RGB bytes.
pub fn parse_hex_rgb(input: &str) -> Option<[u8; 3]> {
    let hex = input.trim().trim_start_matches('#');
    match hex.len() {
        3 => {
            let mut out = [0u8; 3];
            for (i, ch) in hex.chars().enumerate() {
                let value = ch.to_digit(16)? as u8;
                out[i] = value * 17;
            }
            Some(out)
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some([r, g, b])
        }
        _ => None,
    }
}

/// Format RGB bytes as uppercase `#RRGGBB`.
pub fn hex_rgb(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

/// Best-effort launch of a path (file or folder) with the desktop's `xdg-open`.
pub fn open_with_desktop(path: &Path) -> Result<(), String> {
    let opener = find_in_path("xdg-open").ok_or_else(|| "xdg-open is not installed".to_string())?;
    Command::new(opener)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not open {}: {e}", path.display()))
}

/// Open the folder containing `path` (or `path` itself when it is a directory).
pub fn reveal_in_file_manager(path: &Path) -> Result<(), String> {
    let target = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| path.to_path_buf())
    };
    open_with_desktop(&target)
}

/// Truncate a string to `max_chars`, appending an ellipsis when shortened.
pub fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let mut out: String = input.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Convert an `OsStr` to a lossy display string.
pub fn os_to_string(value: &OsStr) -> String {
    value.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_from_days_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        let leap = civil_from_days(19_782); // 2024-02-29
        assert_eq!(leap, (2024, 2, 29));
    }

    #[test]
    fn utc_fallback_formats_fields() {
        // 2026-12-31 01:00:00 UTC = 20818 days after the epoch + 1 hour.
        let t = LocalTime::from_unix_utc(20_818 * 86_400 + 3_600);
        assert_eq!(t.date(), "2026-12-31");
        assert_eq!(t.clock(), "01:00:00");
        assert_eq!(t.compact(), "20261231-010000");
        let before_midnight = LocalTime::from_unix_utc(20_818 * 86_400 - 77);
        assert_eq!(before_midnight.date(), "2026-12-30");
        assert_eq!(before_midnight.clock(), "23:58:43");
        let midnight = LocalTime::from_unix_utc(0);
        assert_eq!(midnight.compact(), "19700101-000000");
        assert_eq!(midnight.date(), "1970-01-01");
        assert_eq!(midnight.clock(), "00:00:00");
    }

    #[test]
    fn local_time_now_is_sane() {
        let now = LocalTime::now();
        assert!(now.year >= 2024);
        assert!((1..=12).contains(&now.month));
        assert!((1..=31).contains(&now.day));
        assert!(now.hour < 24 && now.minute < 60 && now.second < 60);
        assert_eq!(now.compact().len(), 15);
    }

    #[test]
    fn human_formats() {
        assert_eq!(human_clock(0.0), "00:00");
        assert_eq!(human_clock(59.9), "00:59");
        assert_eq!(human_clock(61.0), "01:01");
        assert_eq!(human_clock(3661.0), "01:01:01");
        assert_eq!(human_clock(f64::NAN), "00:00");
        assert_eq!(human_duration(Duration::from_secs(125)), "02:05");
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(1024 * 1024 * 150), "150 MiB");
        assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    #[test]
    fn filename_sanitizing() {
        assert_eq!(sanitize_filename("My demo / final: v2?"), "My demo _ final_ v2");
        assert_eq!(sanitize_filename("a/b\\c:d*e?f\"g<h>i|j"), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(sanitize_filename("  ...  "), "capture");
        assert_eq!(sanitize_filename("a\nb\tc"), "a_b_c");
        assert_eq!(sanitize_filename(""), "capture");
        assert!(sanitize_filename(&"x".repeat(500)).chars().count() <= 120);
    }

    #[test]
    fn unique_path_avoids_overwrites() {
        let dir = env::temp_dir().join(format!("reelix-util-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let first = unique_path(&dir, "capture", "png");
        assert_eq!(first, dir.join("capture.png"));
        fs::write(&first, b"x").unwrap();
        let second = unique_path(&dir, "capture", "png");
        assert_eq!(second, dir.join("capture-2.png"));
        fs::write(&second, b"x").unwrap();
        assert_eq!(unique_path(&dir, "capture", ".png"), dir.join("capture-3.png"));
        assert_eq!(unique_path(&dir, "notes", ""), dir.join("notes"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hex_colors_round_trip_and_parse_short_form() {
        assert_eq!(parse_hex_rgb("#ff6b57"), Some([255, 107, 87]));
        assert_eq!(parse_hex_rgb("FF6B57"), Some([255, 107, 87]));
        assert_eq!(parse_hex_rgb("#f60"), Some([255, 102, 0]));
        assert_eq!(parse_hex_rgb("#12"), None);
        assert_eq!(parse_hex_rgb("#zzzzzz"), None);
        assert_eq!(hex_rgb([255, 107, 87]), "#FF6B57");
    }

    #[test]
    fn tilde_expansion() {
        let expanded = expand_tilde("~/Videos/x");
        assert_eq!(expanded, home_dir().join("Videos/x"));
        assert_eq!(expand_tilde("/tmp/x"), PathBuf::from("/tmp/x"));
        assert_eq!(expand_tilde("~"), home_dir());
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        assert_eq!(truncate_chars("hello", 10), "hello");
        assert_eq!(truncate_chars("hello world", 6), "hello…");
        assert_eq!(truncate_chars("héllo wörld", 6), "héllo…");
        assert_eq!(truncate_chars("abc", 1), "…");
    }

    #[test]
    fn path_lookup_finds_coreutils() {
        assert!(find_in_path("sh").is_some());
        assert!(find_in_path("definitely-not-a-real-binary-reelix").is_none());
        assert!(is_executable(Path::new("/bin/sh")) || is_executable(Path::new("/usr/bin/sh")));
    }
}
