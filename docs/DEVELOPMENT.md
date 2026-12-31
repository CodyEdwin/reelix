# Developing Reelix

Reelix is a native Rust project. Python appears only in `scripts/` and CI helper
commands for building, packaging and debugging; no runtime feature depends on it.

## Toolchain

- Rust stable (edition 2024, tested with 1.101; MSRV in `Cargo.toml` is 1.85).
- FFmpeg and ffprobe in `PATH` for recording, video probing/export and tests.
- X11 desktop for the real capture, picker and GUI smoke tests. Headless CI skips
  display-dependent tests cleanly while still running the unit tests and FFmpeg
  synthetic export tests.

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release --locked
```

Or with the build helper:

```bash
python3 scripts/build.py --release
python3 scripts/build.py --check --release
```

## Python helper scripts

| Script | Purpose |
| --- | --- |
| `scripts/build.py` | Cargo build wrapper: adds `~/.cargo/bin` to `PATH`, optionally runs fmt/clippy/tests, prints binary size and SHA-256. |
| `scripts/verify_artifacts.py` | Validates images (PNG/JPEG headers) and videos (`ffprobe` streams, codec, dimensions, duration, audio, fps). `--self-test` creates synthetic artifacts with FFmpeg and validates them. |
| `scripts/smoke_gui.py` | Headful X11 smoke helper: launches the GUI, waits for its window with `xdotool`, grabs the display with FFmpeg, writes a log. |
| `scripts/package.py` | Builds `dist/reelix-<version>-<arch>-linux.tar.gz` (+ `.sha256`) and can install into `~/.local`. |

Examples:

```bash
python3 scripts/verify_artifacts.py --self-test
python3 scripts/verify_artifacts.py --image /tmp/shot.png --expect 1600x900
python3 scripts/verify_artifacts.py --video /tmp/clip.mp4 --codec h264 --require-audio --min-duration 2.5
python3 scripts/smoke_gui.py --binary target/release/reelix --out-dir docs/screenshots
```

## Headful testing on a shared X11 desktop

When other windows may steal focus, activate the Reelix window before sending
input. `xdotool` uses **screen coordinates**, while egui uses window-local
coordinates; add the client origin from `xdotool getwindowgeometry --shell <id>`
to local coordinates. The window title is `Reelix — Capture Studio`.

Useful commands:

```bash
xdotool search --onlyvisible --name "Reelix" | tail -1
xdotool windowraise "$WID"; xdotool windowfocus "$WID"
xdotool getwindowgeometry --shell "$WID"
ffmpeg -v error -f x11grab -video_size 1600x900 -i :0.0 -frames:v 1 -y /tmp/desk.png
```

Use `mousedown`/`sleep`/`mouseup` rather than a single instant `click` when
driving custom-painted buttons from scripts: egui processes input per frame and
an instantaneous synthetic press+release can fall between frames.

### Isolating configuration during smoke tests

Set `REELIX_CONFIG=/tmp/reelix-smoke/config.toml` and point `output_dir` and
`screenshot_dir` at a temp folder. The GUI and CLI both honor this variable.

```toml
output_dir = "/tmp/reelix-smoke/videos"
screenshot_dir = "/tmp/reelix-smoke/shots"
countdown_secs = 2
fps = 30
quality = "high"
```

### Picker helper smoke

The region/window picker runs as `reelix __picker --mode region|window --output FILE`.
Exit code `0` means a geometry was written as `X,Y,W,H`; exit code `2` means the
user cancelled with Esc. The parent command (`reelix screenshot --select-region`,
`reelix record --select-region` or the GUI) launches the same executable.

### CLI smoke matrix

```bash
./target/release/reelix doctor --no-color
./target/release/reelix devices
./target/release/reelix screenshot --region 100,80,640,360 --output /tmp/reelix-smoke/region.png
./target/release/reelix screenshot --output /tmp/reelix-smoke/full.jpg
./target/release/reelix record --region 100,80,640,360 --duration 3 --fps 30 \
  --quality high --system-audio --no-cursor --countdown 0 --output /tmp/reelix-smoke/clip.mp4
python3 scripts/verify_artifacts.py --video /tmp/reelix-smoke/clip.mp4 --expect 640x360 \
  --codec h264 --require-audio --min-duration 2.5 --fps 30
```

## Video Studio debugging

- **Metadata**: `ffprobe -v error -print_format json -show_format -show_streams FILE`
  (the same command `video::probe_video` runs).
- **Preview frames**: `video::stream_decode_args` / `video::frame_extract_args`
  show the exact FFmpeg invocations. Preview frames are raw RGBA at up to
  1024×576; the GUI uploads them to an egui texture. Decoder threads are tagged
  with a generation counter so stale frames are discarded after seek/pause.
- **Export**: `video::build_export_plan` returns the exact FFmpeg arguments.
  Exports run with `-progress pipe:1`; progress is parsed from `out_time_us`.
  The temporary workspace (`.reelix-edit-*.tmp` beside the output) holds the
  rendered title PNG and is removed on success, cancel or failure.
- Common failure: a source clip was moved/deleted after being added, or trimmed
  beyond its source duration. The Export card shows FFmpeg's error and a toast.

## Continuous integration

`.github/workflows/ci.yml` is the GitHub Actions workflow (Ubuntu 24.04 + FFmpeg: fmt, clippy, tests, release build, CLI smoke). GitHub requires the `workflow` OAuth scope to create or update files under `.github/workflows/` with a git push; tokens without that scope can still add the file through the GitHub API or web UI, which is how the initial workflow was installed. If you edit the workflow with a scope-limited token, update it via the API/web UI or re-authenticate with `gh auth refresh -s workflow`.

## Test layout

- Unit tests live beside their modules: config, geometry, util, environment
  parsers, doctor, record plan/session, screenshot raw conversion and capture,
  picker geometry, editor rasterizer/document, CLI argument parsing, video core
  and export, and GUI helper logic.
- Real FFmpeg tests use synthetic `lavfi` sources and are skipped only when
  FFmpeg/ffprobe are unavailable.
- `tests/cli_integration.rs` runs the compiled binary: version/help, doctor JSON,
  real X11 full/region/JPEG screenshots and a real H.264 recording (display tests
  skip on headless machines).

## Architecture notes

- All colors for gradient/glow shapes are opaque `theme::mix` results. Egui
  premultiplies translucent colors in linear space, which makes low-alpha
  colored glows look far brighter than intended; opaque concentric fills render
  identically on every GL driver. Translucent preview strokes use the
  `translucent()` helper with premultiplied sRGB.
- Custom-painted layouts must use `allocate_ui_with_layout(..., Layout::top_down(...))`
  inside horizontal layouts; plain `allocate_ui` inherits the parent's layout.
- FFmpeg 9 no longer accepts `-thread_queue_size` for x11grab/pulse/v4l2 inputs;
  do not add it back.
- Recording pause/resume is implemented with multiple parts concatenated via
  the concat demuxer (`-c copy`), not by pausing the process.
- The embedded Adwaita Sans font (`assets/fonts/AdwaitaSans-Regular.ttf`, SIL OFL
  1.1) is used for exported text annotations and video titles so exports do not
  depend on system fonts.
