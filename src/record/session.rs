//! Recording controller: executes an [`FfmpegPlan`], tracks live stats, supports
//! pause/resume via lossless segment concatenation and finalizes gracefully.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::config::Container;
use crate::record::plan::{FfmpegPlan, RecordRequest};
use crate::util;

const STARTUP_GRACE: Duration = Duration::from_millis(300);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const SIGINT_TIMEOUT: Duration = Duration::from_secs(2);
const LOG_LIMIT: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecorderState {
    Recording,
    Paused,
    Finalizing,
    Finished,
    Failed,
}

impl RecorderState {
    pub fn label(self) -> &'static str {
        match self {
            RecorderState::Recording => "Recording",
            RecorderState::Paused => "Paused",
            RecorderState::Finalizing => "Finishing",
            RecorderState::Finished => "Saved",
            RecorderState::Failed => "Failed",
        }
    }

    /// True while the worker is still producing or assembling the file.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            RecorderState::Recording | RecorderState::Paused | RecorderState::Finalizing
        )
    }
}

/// Result of a completed recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingSummary {
    pub output: PathBuf,
    /// Active (un-paused) recording time.
    pub duration: Duration,
    pub size: u64,
    pub segments: usize,
}

/// Snapshot of live recording state, cheap to poll from the GUI.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordingStatus {
    pub state: RecorderState,
    pub elapsed: Duration,
    pub file_size: u64,
    pub output: PathBuf,
    pub segments: usize,
    pub error: Option<String>,
}

impl RecordingStatus {
    pub fn is_active(&self) -> bool {
        self.state.is_active()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Pause,
    Resume,
    Stop,
}

struct Shared {
    state: RecorderState,
    /// Start instant of the currently running segment.
    started: Option<Instant>,
    /// Sum of finished segments' active durations.
    completed: Duration,
    completed_bytes: u64,
    current_path: Option<PathBuf>,
    segments_completed: u32,
    output: PathBuf,
    error: Option<String>,
    summary: Option<RecordingSummary>,
}

impl Shared {
    fn elapsed(&self) -> Duration {
        self.completed + self.started.map(|s| s.elapsed()).unwrap_or_default()
    }

    fn status(&self) -> RecordingStatus {
        let current_bytes = self
            .current_path
            .as_ref()
            .and_then(|p| fs::metadata(p).ok())
            .map(|m| m.len())
            .unwrap_or(0);
        RecordingStatus {
            state: self.state,
            elapsed: self.elapsed(),
            file_size: self.completed_bytes + current_bytes,
            output: self.output.clone(),
            segments: (self.segments_completed + u32::from(self.started.is_some())).max(1) as usize,
            error: self.error.clone(),
        }
    }
}

struct ActiveSegment {
    child: Child,
    path: PathBuf,
    started: Instant,
}

struct FinishedSegment {
    path: PathBuf,
    duration: Duration,
    bytes: u64,
}

/// Live recording handle. Poll [`RecordingSession::status`] for progress, send
/// [`pause`](Self::pause)/[`resume`](Self::resume), and finish with
/// [`stop`](Self::stop) or [`wait`](Self::wait).
///
/// Dropping the handle stops and finalizes the recording in the background.
pub struct RecordingSession {
    shared: Arc<Mutex<Shared>>,
    control_tx: Sender<Control>,
    worker: Option<JoinHandle<()>>,
}

impl RecordingSession {
    /// Create the temporary parts directory, start FFmpeg for the first segment
    /// and fail fast with FFmpeg's error if it exits immediately.
    pub fn start(plan: FfmpegPlan, request: &RecordRequest) -> Result<Self, String> {
        let parent = plan
            .output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&parent)
            .map_err(|e| format!("cannot create recording folder {}: {e}", parent.display()))?;
        let parts_stem = format!(".reelix-parts-{}-{}", std::process::id(), util::file_stamp());
        let temp_dir = util::unique_path(&parent, &parts_stem, "tmp");
        fs::create_dir_all(&temp_dir)
            .map_err(|e| format!("cannot create temporary parts folder {}: {e}", temp_dir.display()))?;

        let log = Arc::new(Mutex::new(String::new()));
        let first_path = segment_path(&temp_dir, 1, plan.container);
        let mut first = match spawn_segment(&plan, &first_path, &log) {
            Ok(segment) => segment,
            Err(err) => {
                let _ = fs::remove_dir_all(&temp_dir);
                return Err(err);
            }
        };

        // Catch immediate failures (bad device, missing display, unsupported encoder).
        thread::sleep(STARTUP_GRACE);
        match first.child.try_wait() {
            Ok(Some(status)) => {
                thread::sleep(Duration::from_millis(80));
                let detail = tail_log(&log);
                let _ = fs::remove_dir_all(&temp_dir);
                return Err(format!("FFmpeg exited immediately ({status}): {detail}"));
            }
            Ok(None) => {}
            Err(err) => {
                let _ = fs::remove_dir_all(&temp_dir);
                return Err(format!("cannot monitor FFmpeg process: {err}"));
            }
        }

        let shared = Arc::new(Mutex::new(Shared {
            state: RecorderState::Recording,
            started: Some(first.started),
            completed: Duration::ZERO,
            completed_bytes: 0,
            current_path: Some(first.path.clone()),
            segments_completed: 0,
            output: plan.output.clone(),
            error: None,
            summary: None,
        }));
        let (control_tx, control_rx) = mpsc::channel();
        let worker_shared = Arc::clone(&shared);
        let worker_log = Arc::clone(&log);
        let duration = request.duration;
        let worker = thread::Builder::new()
            .name("reelix-recorder".into())
            .spawn(move || {
                worker_loop(
                    plan,
                    duration,
                    temp_dir,
                    Some(first),
                    control_rx,
                    worker_shared,
                    worker_log,
                );
            })
            .map_err(|e| format!("cannot start recorder thread: {e}"))?;

        Ok(Self {
            shared,
            control_tx,
            worker: Some(worker),
        })
    }

    /// Latest progress snapshot.
    pub fn status(&self) -> RecordingStatus {
        lock(&self.shared).status()
    }

    /// Request a pause. The worker finishes the current segment, then holds.
    pub fn pause(&self) -> bool {
        self.control_tx.send(Control::Pause).is_ok()
    }

    /// Request resumption after a pause. A new segment is started.
    pub fn resume(&self) -> bool {
        self.control_tx.send(Control::Resume).is_ok()
    }

    /// Send Stop, wait for FFmpeg to finalize and for segment concatenation,
    /// then return the summary or FFmpeg's error.
    pub fn stop(mut self) -> Result<RecordingSummary, String> {
        self.finish_inner()
    }

    /// Wait for a duration-limited recording (or stop it if still running).
    pub fn wait(self) -> Result<RecordingSummary, String> {
        self.stop()
    }

    fn finish_inner(&mut self) -> Result<RecordingSummary, String> {
        let _ = self.control_tx.send(Control::Stop);
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            return Err("recorder thread panicked".to_string());
        }
        let shared = lock(&self.shared);
        if let Some(summary) = &shared.summary {
            return Ok(summary.clone());
        }
        Err(shared
            .error
            .clone()
            .unwrap_or_else(|| "recording ended without producing a file".to_string()))
    }
}

impl Drop for RecordingSession {
    fn drop(&mut self) {
        if self.worker.is_some() {
            let _ = self.control_tx.send(Control::Stop);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn append_log(log: &Arc<Mutex<String>>, chunk: &str) {
    let mut text = lock(log);
    text.push_str(chunk);
    if text.len() > LOG_LIMIT {
        let mut cut = text.len() - LOG_LIMIT;
        while cut < text.len() && !text.is_char_boundary(cut) {
            cut += 1;
        }
        text.drain(..cut);
    }
}

fn tail_log(log: &Arc<Mutex<String>>) -> String {
    let text = lock(log);
    let collapsed: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let joined = collapsed.join(" · ");
    if joined.is_empty() {
        "no FFmpeg output".to_string()
    } else {
        util::truncate_chars(&joined, 400)
    }
}

fn segment_path(temp_dir: &Path, index: u32, container: Container) -> PathBuf {
    temp_dir.join(format!("part-{index:04}.{}", container.extension()))
}

fn spawn_segment(plan: &FfmpegPlan, path: &Path, log: &Arc<Mutex<String>>) -> Result<ActiveSegment, String> {
    let segment_plan = plan.for_output(path.to_path_buf());
    let started = Instant::now();
    let mut child = Command::new(&segment_plan.program)
        .args(&segment_plan.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to start FFmpeg ({}): {e}", segment_plan.program))?;
    if let Some(mut stderr) = child.stderr.take() {
        let log = Arc::clone(log);
        let _ = thread::Builder::new()
            .name("reelix-ffmpeg-log".into())
            .spawn(move || {
                let mut buffer = [0u8; 4096];
                loop {
                    match stderr.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => append_log(&log, &String::from_utf8_lossy(&buffer[..n])),
                    }
                }
            });
    }
    Ok(ActiveSegment {
        child,
        path: path.to_path_buf(),
        started,
    })
}

/// Ask FFmpeg to quit via its stdin `q` command (which finalizes the container),
/// escalating to SIGINT and finally SIGKILL.
fn request_quit(child: &mut Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"q\n");
        let _ = stdin.flush();
    }
    if wait_for_exit(child, STOP_TIMEOUT) {
        return;
    }
    // SAFETY: `child.id()` is a live process owned by this Child handle; kill(2)
    // has no memory-safety preconditions. SIGINT lets FFmpeg finalize the file.
    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGINT);
    }
    if wait_for_exit(child, SIGINT_TIMEOUT) {
        return;
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(40)),
            _ => return false,
        }
    }
}

fn finalize_segment(mut segment: ActiveSegment) -> FinishedSegment {
    let duration = segment.started.elapsed();
    request_quit(&mut segment.child);
    let bytes = fs::metadata(&segment.path).map(|m| m.len()).unwrap_or(0);
    FinishedSegment {
        path: segment.path,
        duration,
        bytes,
    }
}

fn accept_finished(
    finished: FinishedSegment,
    segments: &mut Vec<PathBuf>,
    completed: &mut Duration,
    completed_bytes: &mut u64,
    segments_completed: &mut u32,
) {
    if finished.path.exists() && finished.bytes > 0 {
        *completed += finished.duration;
        *completed_bytes += finished.bytes;
        segments.push(finished.path);
        *segments_completed += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    plan: FfmpegPlan,
    duration_limit: Option<Duration>,
    temp_dir: PathBuf,
    mut current: Option<ActiveSegment>,
    control_rx: Receiver<Control>,
    shared: Arc<Mutex<Shared>>,
    log: Arc<Mutex<String>>,
) {
    let mut completed = Duration::ZERO;
    let mut completed_bytes = 0u64;
    let mut segments: Vec<PathBuf> = Vec::new();
    let mut segments_completed = 0u32;

    loop {
        // Publish live segment details.
        if let Some(segment) = &current {
            let mut state = lock(&shared);
            state.started = Some(segment.started);
            state.current_path = Some(segment.path.clone());
            state.completed = completed;
            state.completed_bytes = completed_bytes;
            state.segments_completed = segments_completed;
        }

        // Auto-stop after the active duration limit, or finalize if FFmpeg exited by itself.
        if let Some(segment) = &mut current {
            let active = completed + segment.started.elapsed();
            let limit_hit = duration_limit.is_some_and(|limit| active >= limit);
            let natural_status = match segment.child.try_wait() {
                Ok(Some(status)) => Some(status),
                _ => None,
            };
            let natural = natural_status.is_some();
            if limit_hit || natural {
                let finished = finalize_segment(current.take().expect("current segment exists"));
                accept_finished(
                    finished,
                    &mut segments,
                    &mut completed,
                    &mut completed_bytes,
                    &mut segments_completed,
                );
                if let Some(status) = natural_status
                    && !status.success()
                {
                    fail_recording(
                        &shared,
                        &log,
                        completed,
                        format!("FFmpeg exited unexpectedly ({status})"),
                    );
                    return;
                }
                finish_recording(
                    &plan,
                    &segments,
                    completed,
                    &temp_dir,
                    &shared,
                    &log,
                    segments_completed,
                );
                return;
            }
        }

        let timeout = if current.is_some() {
            Duration::from_millis(80)
        } else {
            Duration::from_millis(40)
        };
        match control_rx.recv_timeout(timeout) {
            Ok(Control::Stop) => {
                if let Some(segment) = current.take() {
                    let finished = finalize_segment(segment);
                    accept_finished(
                        finished,
                        &mut segments,
                        &mut completed,
                        &mut completed_bytes,
                        &mut segments_completed,
                    );
                }
                finish_recording(
                    &plan,
                    &segments,
                    completed,
                    &temp_dir,
                    &shared,
                    &log,
                    segments_completed,
                );
                return;
            }
            Ok(Control::Pause) => {
                if let Some(segment) = current.take() {
                    let finished = finalize_segment(segment);
                    accept_finished(
                        finished,
                        &mut segments,
                        &mut completed,
                        &mut completed_bytes,
                        &mut segments_completed,
                    );
                    {
                        let mut state = lock(&shared);
                        state.started = None;
                        state.current_path = None;
                        state.completed = completed;
                        state.completed_bytes = completed_bytes;
                        state.segments_completed = segments_completed;
                        state.state = RecorderState::Paused;
                    }
                    if duration_limit.is_some_and(|limit| completed >= limit) {
                        finish_recording(
                            &plan,
                            &segments,
                            completed,
                            &temp_dir,
                            &shared,
                            &log,
                            segments_completed,
                        );
                        return;
                    }
                }
            }
            Ok(Control::Resume) => {
                if current.is_none() {
                    let next = segments_completed + 1;
                    let path = segment_path(&temp_dir, next, plan.container);
                    match spawn_segment(&plan, &path, &log) {
                        Ok(segment) => {
                            let started = segment.started;
                            let path = segment.path.clone();
                            {
                                let mut state = lock(&shared);
                                state.state = RecorderState::Recording;
                                state.started = Some(started);
                                state.current_path = Some(path);
                                state.completed = completed;
                                state.completed_bytes = completed_bytes;
                                state.segments_completed = segments_completed;
                            }
                            current = Some(segment);
                        }
                        Err(err) => {
                            fail_recording(
                                &shared,
                                &log,
                                completed,
                                format!("cannot resume recording: {err}"),
                            );
                            return;
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                // Handle owner vanished without calling stop: finalize like Stop.
                if let Some(segment) = current.take() {
                    let finished = finalize_segment(segment);
                    accept_finished(
                        finished,
                        &mut segments,
                        &mut completed,
                        &mut completed_bytes,
                        &mut segments_completed,
                    );
                }
                finish_recording(
                    &plan,
                    &segments,
                    completed,
                    &temp_dir,
                    &shared,
                    &log,
                    segments_completed,
                );
                return;
            }
        }
    }
}

fn fail_recording(shared: &Arc<Mutex<Shared>>, log: &Arc<Mutex<String>>, elapsed: Duration, prefix: String) {
    let detail = tail_log(log);
    let message = if detail == "no FFmpeg output" {
        prefix
    } else {
        format!("{prefix}: {detail}")
    };
    let mut state = lock(shared);
    state.state = RecorderState::Failed;
    state.started = None;
    state.current_path = None;
    state.completed = elapsed;
    state.error = Some(message);
    state.summary = None;
}

#[allow(clippy::too_many_arguments)]
fn finish_recording(
    plan: &FfmpegPlan,
    segments: &[PathBuf],
    elapsed: Duration,
    temp_dir: &Path,
    shared: &Arc<Mutex<Shared>>,
    log: &Arc<Mutex<String>>,
    segments_completed: u32,
) {
    {
        let mut state = lock(shared);
        state.state = RecorderState::Finalizing;
        state.started = None;
        state.current_path = None;
        state.completed = elapsed;
        state.completed_bytes = 0;
        state.segments_completed = segments_completed;
    }
    match assemble_segments(&plan.program, segments, &plan.output, plan.container, temp_dir) {
        Ok(size) => {
            let _ = fs::remove_dir_all(temp_dir);
            let summary = RecordingSummary {
                output: plan.output.clone(),
                duration: elapsed,
                size,
                segments: segments.len(),
            };
            let mut state = lock(shared);
            state.state = RecorderState::Finished;
            state.completed = elapsed;
            state.completed_bytes = size;
            state.summary = Some(summary);
            state.error = None;
        }
        Err(err) => {
            let mut state = lock(shared);
            state.state = RecorderState::Failed;
            state.error = Some(err);
            state.summary = None;
            drop(state);
            let _ = log;
        }
    }
}

/// Join one or more segments into `output`. A single segment is moved/copied;
/// multiple segments are concatenated losslessly with FFmpeg's concat demuxer.
pub fn assemble_segments(
    ffmpeg_program: &str,
    segments: &[PathBuf],
    output: &Path,
    container: Container,
    temp_dir: &Path,
) -> Result<u64, String> {
    match segments {
        [] => Err("no recording segments were produced".to_string()),
        [single] => {
            move_file(single, output)?;
            fs::metadata(output)
                .map(|m| m.len())
                .map_err(|e| format!("cannot inspect {}: {e}", output.display()))
        }
        many => {
            let list_path = temp_dir.join("concat.txt");
            let mut list = String::new();
            for segment in many {
                let absolute = fs::canonicalize(segment).unwrap_or_else(|_| segment.clone());
                list.push_str("file '");
                list.push_str(&concat_escape(&util::os_to_string(absolute.as_os_str())));
                list.push_str("'\n");
            }
            fs::write(&list_path, list)
                .map_err(|e| format!("cannot write concat list {}: {e}", list_path.display()))?;
            let result = concat_segments(ffmpeg_program, &list_path, output, container);
            if result.is_ok() {
                // Keep only the final file: remove parts on success.
                for segment in many {
                    let _ = fs::remove_file(segment);
                }
            }
            result?;
            fs::metadata(output)
                .map(|m| m.len())
                .map_err(|e| format!("cannot inspect {}: {e}", output.display()))
        }
    }
}

/// Run the lossless concat demuxer to join segments into the output file.
pub fn concat_segments(
    ffmpeg_program: &str,
    list_path: &Path,
    output: &Path,
    container: Container,
) -> Result<(), String> {
    let mut command = Command::new(ffmpeg_program);
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
        ])
        .arg(list_path)
        .args(["-c", "copy"]);
    if container == Container::Mp4 {
        command.args(["-movflags", "+faststart"]);
    }
    command
        .arg(output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let result = command
        .output()
        .map_err(|e| format!("cannot start FFmpeg for concat: {e}"))?;
    if result.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&result.stderr);
        let detail: Vec<&str> = detail.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        Err(format!(
            "could not join recording segments: {}",
            util::truncate_chars(&detail.join(" · "), 400)
        ))
    }
}

/// Escape a path for single-quoted use inside an FFmpeg concat list.
pub fn concat_escape(path: &str) -> String {
    path.replace('\'', "'\\''")
}

fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Cross-device or unusual filesystem: fall back to copy + remove.
    fs::copy(from, to).map_err(|e| format!("cannot save recording to {}: {e}", to.display()))?;
    let _ = fs::remove_file(from);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Container;
    use crate::geometry::Rect;
    use crate::record::plan::{RecordRequest, ResolvedCodec};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn ffmpeg_available() -> bool {
        util::command_exists("ffmpeg")
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("reelix-session-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A synthetic lavfi recording plan so session control can be tested without X11.
    fn synthetic_plan(output: &Path) -> FfmpegPlan {
        let args = vec![
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-y".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            "testsrc2=size=320x200:rate=30".into(),
            "-c:v".into(),
            "libx264".into(),
            "-preset".into(),
            "ultrafast".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            util::os_to_string(output.as_os_str()),
        ];
        FfmpegPlan {
            program: "ffmpeg".into(),
            args,
            output: output.to_path_buf(),
            container: Container::Mp4,
            resolved_codec: ResolvedCodec::H264,
            uses_vaapi: false,
        }
    }

    fn synthetic_request(output: &Path, duration: Option<Duration>) -> RecordRequest {
        let mut request = RecordRequest::new(output.to_path_buf(), ":0", Rect::new(0, 0, 320, 200));
        request.duration = duration;
        request
    }

    #[test]
    fn concat_escape_handles_quotes() {
        assert_eq!(concat_escape("/tmp/a b.mp4"), "/tmp/a b.mp4");
        assert_eq!(concat_escape("/tmp/it's.mp4"), "/tmp/it'\\''s.mp4");
    }

    #[test]
    fn assemble_single_segment_moves_file() {
        let dir = temp_dir("assemble-one");
        let parts = dir.join("parts");
        fs::create_dir_all(&parts).unwrap();
        let seg = parts.join("part-0001.mp4");
        fs::write(&seg, b"fake-video-bytes").unwrap();
        let output = dir.join("final.mp4");
        let size = assemble_segments(
            "ffmpeg",
            std::slice::from_ref(&seg),
            &output,
            Container::Mp4,
            &parts,
        )
        .unwrap();
        assert_eq!(size, 16);
        assert!(output.exists());
        assert!(!seg.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn assemble_with_no_segments_errors() {
        let dir = temp_dir("assemble-none");
        let err = assemble_segments("ffmpeg", &[], &dir.join("x.mp4"), Container::Mp4, &dir).unwrap_err();
        assert!(err.contains("no recording segments"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_reports_spawn_failure_cleanly() {
        let dir = temp_dir("bad-program");
        let output = dir.join("out.mp4");
        let mut plan = synthetic_plan(&output);
        plan.program = "/nonexistent/reelix-ffmpeg".into();
        let err = RecordingSession::start(plan, &synthetic_request(&output, None))
            .err()
            .unwrap();
        assert!(err.contains("failed to start FFmpeg"), "{err}");
        // No leftover parts directory.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".reelix-parts"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn immediate_ffmpeg_failure_is_surfaced_with_error_output() {
        if !ffmpeg_available() {
            return;
        }
        let dir = temp_dir("immediate-fail");
        let output = dir.join("out.mp4");
        let mut plan = synthetic_plan(&output);
        // Replace the lavfi graph with a nonexistent filter so FFmpeg exits immediately.
        let input_idx = plan.args.iter().position(|a| a == "-i").unwrap();
        plan.args[input_idx + 1] = "reelix_no_such_filter=1".into();
        // Depending on scheduling, FFmpeg may exit during the startup grace period
        // (surfaced by start) or just after it (surfaced by wait).
        match RecordingSession::start(plan, &synthetic_request(&output, None)) {
            Err(err) => assert!(err.contains("FFmpeg exited immediately"), "{err}"),
            Ok(session) => {
                let err = session.wait().unwrap_err();
                assert!(
                    err.contains("exited unexpectedly") || err.contains("no recording segments"),
                    "unexpected error: {err}"
                );
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duration_limited_recording_finishes_automatically() {
        if !ffmpeg_available() {
            return;
        }
        let dir = temp_dir("duration");
        let output = dir.join("auto.mp4");
        let plan = synthetic_plan(&output);
        let request = synthetic_request(&output, Some(Duration::from_millis(900)));
        let session = RecordingSession::start(plan, &request).unwrap();
        // Let the duration limit fire on its own instead of sending Stop immediately.
        let deadline = Instant::now() + Duration::from_secs(8);
        while session.status().state.is_active() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(40));
        }
        assert!(
            !session.status().state.is_active(),
            "duration limit did not stop the session"
        );
        let summary = session.wait().unwrap();
        assert_eq!(summary.output, output);
        assert_eq!(summary.segments, 1);
        assert!(
            summary.duration >= Duration::from_millis(900),
            "{:?}",
            summary.duration
        );
        assert!(
            summary.duration < Duration::from_secs(8),
            "{:?}",
            summary.duration
        );
        assert!(summary.size > 2_000, "size {}", summary.size);
        assert!(output.exists());
        assert!(fs::metadata(&output).unwrap().len() > 2_000);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pause_resume_produces_two_segments_and_concatenated_output() {
        if !ffmpeg_available() {
            return;
        }
        let dir = temp_dir("pause-resume");
        let output = dir.join("paused.mp4");
        let plan = synthetic_plan(&output);
        let request = synthetic_request(&output, None);
        let session = RecordingSession::start(plan, &request).unwrap();
        thread::sleep(Duration::from_millis(700));
        assert!(session.pause());
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let status = session.status();
            if status.state == RecorderState::Paused {
                break;
            }
            assert!(Instant::now() < deadline, "never paused: {status:?}");
            thread::sleep(Duration::from_millis(40));
        }
        let paused_elapsed = session.status().elapsed;
        // Time spent paused must not advance the active elapsed time.
        thread::sleep(Duration::from_millis(450));
        let still_paused = session.status();
        assert_eq!(still_paused.state, RecorderState::Paused);
        assert!(
            still_paused.elapsed >= paused_elapsed
                && still_paused.elapsed < paused_elapsed + Duration::from_millis(150),
            "paused elapsed moved: {paused_elapsed:?} -> {:?}",
            still_paused.elapsed
        );
        assert_eq!(still_paused.segments, 1);

        assert!(session.resume());
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let status = session.status();
            if status.state == RecorderState::Recording && status.segments == 2 {
                break;
            }
            assert!(Instant::now() < deadline, "never resumed: {status:?}");
            thread::sleep(Duration::from_millis(40));
        }
        thread::sleep(Duration::from_millis(700));
        let summary = session.stop().unwrap();
        assert_eq!(summary.segments, 2, "pause/resume must produce two segments");
        assert!(summary.size > 4_000, "size {}", summary.size);
        assert!(output.exists());
        assert!(summary.duration >= paused_elapsed + Duration::from_millis(650));
        // Parts directory is cleaned up.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".reelix-parts"))
            .collect();
        assert!(leftovers.is_empty(), "parts not cleaned: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stopping_a_paused_recording_keeps_the_first_segment() {
        if !ffmpeg_available() {
            return;
        }
        let dir = temp_dir("stop-paused");
        let output = dir.join("one.mp4");
        let plan = synthetic_plan(&output);
        let request = synthetic_request(&output, None);
        let session = RecordingSession::start(plan, &request).unwrap();
        thread::sleep(Duration::from_millis(600));
        assert!(session.pause());
        let deadline = Instant::now() + Duration::from_secs(6);
        while session.status().state != RecorderState::Paused {
            assert!(Instant::now() < deadline, "never paused");
            thread::sleep(Duration::from_millis(40));
        }
        let summary = session.stop().unwrap();
        assert_eq!(summary.segments, 1);
        assert!(summary.size > 1_000);
        assert!(output.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
