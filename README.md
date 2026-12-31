# Reelix

**High-end screen recording, screenshot annotation and video editing studio for Linux — one native Rust binary, no daemons, no web stack, no runtime Python.**

Reelix gives you a polished desktop studio for recording your screen, capturing screenshots, annotating them, **and editing your recordings into finished videos** — plus a scriptable CLI and a diagnostics tool that tells you exactly what your system can do.

![Reelix Capture Studio](docs/screenshots/studio.png)

## Highlights

- **Capture Studio** — record the full desktop, one monitor, a drawn region or a picked window with countdown, live timer, system audio, microphone, webcam overlay, quality presets and pause/resume.
- **Video Studio** *(new)* — an embedded player and non-destructive editor for recordings: trim in/out, split, delete, reorder and add clips, crop with aspect presets, add a title overlay, mute or adjust volume, then export an MP4 with live progress and cancel.
- **Screenshot Editor** — box, ellipse, arrow, pen, highlighter, text labels with pill backgrounds, privacy pixelation, crop, undo/redo, zoom/pan, PNG/JPEG save and clipboard copy.
- **Frozen-screen picker** — drag a region with dimensions, live magnifier and thirds guides, or hover and click a window.
- **Capture Library** — thumbnails for screenshots and videos, filters, annotate/play in-app, show in folder and delete.
- **Doctor** — checks session, displays, FFmpeg devices/encoders/filters, audio sources, webcams, GPU encoding, output folders and desktop integration with actionable hints.
- **Scriptable CLI** — `record`, `screenshot`, `doctor`, `devices`, `gui`, `version`, `help`.
- **Native and self-contained** — egui/eframe UI, native X11 capture via `x11rb`, Rust software rasterizer for annotations/titles, FFmpeg for encoding. Python lives only in `scripts/` for build, packaging and debug verification.

## Screenshots

| Video Studio | Screenshot Editor |
| --- | --- |
| ![Video Studio](docs/screenshots/video-studio.png) | ![Screenshot Editor](docs/screenshots/editor.png) |

| Library | Doctor |
| --- | --- |
| ![Library](docs/screenshots/library.png) | ![Doctor](docs/screenshots/doctor.png) |

## Install

### Requirements

- Linux with X11 (recommended and fully featured), or Wayland with helper tools (see [Wayland](#wayland-support)).
- **FFmpeg** and **ffprobe** in `PATH` (recording, video export, video metadata). Built with `libx264`, `aac`, `libvpx-vp9`, `libopus`, `pulse` and `v4l2` for the full feature set. Arch: `sudo pacman -S ffmpeg`.
- A C linker and the usual X11/OpenGL development packages to build from source. On Arch: `base-devel pkg-config libx11 libxcb libxkbcommon wayland libgl`. On Debian/Ubuntu: `build-essential pkg-config libx11-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libgl1-mesa-dev libegl1-mesa-dev`.
- `xdg-open` (usually from `xdg-utils`) for "Show in folder".
- Optional: PulseAudio/PipeWire (`pactl`) for desktop audio and microphones; a V4L2 webcam; VA-API render node for hardware H.264/HEVC encoding; `wf-recorder`, `grim`, `slurp`, `gnome-screenshot`, `spectacle` on Wayland.

### From source

```bash
git clone https://github.com/CodyEdwin/reelix.git
cd reelix
cargo build --release --locked
./target/release/reelix doctor
./target/release/reelix gui
```

Or use the Python build helper (developer tooling only):

```bash
python3 scripts/build.py --release          # cargo build --release --locked + binary summary
python3 scripts/build.py --check            # fmt + clippy + tests, then build
```

### Install for your user

```bash
# Build, install into ~/.local and create a release tarball in dist/
python3 scripts/package.py --release --install
```

or manually copy the binary, desktop entry and icon:

```bash
install -Dm755 target/release/reelix ~/.local/bin/reelix
install -Dm644 packaging/io.github.codyedwin.Reelix.desktop ~/.local/share/applications/io.github.codyedwin.Reelix.desktop
install -Dm644 assets/io.github.codyedwin.Reelix.svg ~/.local/share/icons/hicolor/scalable/apps/io.github.codyedwin.Reelix.svg
```

The installer rewrites the installed desktop entry to use an absolute `Exec`
path (`~/.local/bin/reelix`), so the application-menu launcher and desktop
shortcuts still work when a session's `PATH` does not include `~/.local/bin`.
Then launch **Reelix** from your application menu or run `reelix gui`.

## Quick start

```bash
reelix doctor                         # check the capture environment
reelix gui                            # open the desktop studio
reelix record --duration 15 --system-audio
reelix record --select-region --fps 60 --quality high --format mp4
reelix screenshot --select-region --copy
reelix screenshot --output ~/Pictures/note.jpg --no-edit
```

Default outputs: recordings go to `~/Videos/Reelix`, screenshots to `~/Pictures/Reelix`. Both are configurable in **Settings**.

## Capture Studio

![Capture Studio](docs/screenshots/studio.png)

- **Source**: Display (all monitors or a chosen monitor when several exist), Region, or Window. Choosing Region/Window opens the picker overlay; pressing Start/Take screenshot before picking also opens it and continues automatically.
- **Record**: countdown (0–10 s, default 3 s), live timer, file size and segment count. **Pause** finalizes the current FFmpeg segment; **Resume** starts a new one; **Stop** concatenates segments losslessly with FFmpeg's concat demuxer. Output is finalized even if the app closes while recording.
- **Screenshot**: captures immediately in the background, saves, optionally copies to clipboard, and opens the Editor when *Open editor after capture* is enabled.
- **Recording setup** quick controls: quality (Compact/Balanced/High/Studio/Lossless), frame rate (24/30/60/120), format (MP4/MKV/WebM). Changes are saved automatically.
- **Audio & camera** toggles: desktop audio monitor, microphone, webcam overlay. Device choices, codec, encoder and positions live in Settings.
- **Recent captures** opens screenshots in the Editor and recordings in the **Video Studio**.

### Recording details

| Setting | Options |
| --- | --- |
| Containers | MP4 (H.264/HEVC + AAC), MKV (H.264/HEVC + AAC), WebM (VP9 + Opus) |
| Codecs | Auto (H.264 for MP4/MKV, VP9 for WebM), H.264, HEVC (H.265), VP9 |
| Encoders | Auto/Software (`libx264`, `libx265`, `libvpx-vp9`) or Hardware VA-API (`h264_vaapi`, `hevc_vaapi`; MP4/MKV, up to Studio quality) |
| Quality presets | Compact (CRF 26), Balanced (22), High (18), Studio (14), Lossless (CRF 0; software only) |
| Audio | Desktop audio via the default sink monitor, microphone via the default source; both mixed with `amix`; AAC 192 kbps or Opus 160 kbps |
| Webcam | V4L2 `/dev/video*`, 160–960 px wide (even), bottom-right / bottom-left / top-right / top-left with a 24 px margin |

> FFmpeg 9+ no longer accepts `-thread_queue_size` on these inputs; Reelix's plan builder omits it.

## Video Studio

![Video Studio](docs/screenshots/video-studio.png)

Open any recording with **Library → Play** or **Studio → Recent captures**, or go to **Video** in the sidebar and pick a recording. The Video Studio is also where recordings made in Reelix land.

### Player

- Embedded FFmpeg-backed player: frames are decoded to RGBA on a background thread at up to 1024×576, 30 fps preview and uploaded to an egui texture. The GUI never blocks on decoding.
- **Play/Pause** with the transport button or `Space`; click the preview to toggle playback; **Skip back** returns to 00:00.0; **Skip forward** jumps near the end.
- Click or drag the **timeline** to scrub. Scrubbing extracts single frames in the background (throttled) so dragging stays responsive.
- Playback follows the **edited** timeline: it starts at each clip's in point, jumps at clip boundaries, skips deleted ranges and follows reordered/added clips. When it reaches the end it stops.
- Preview audio is muted; exported audio is mixed from the sources (preview playback is visual).

### Editing

| Action | How |
| --- | --- |
| Trim | Drag the playhead, then **Set in** / **Set out**; or use the In/Out sliders in the *Selected clip* card. |
| Split | Place the playhead inside a clip and press **Split** (or the button in the clip toolbar). |
| Delete | Select a clip on the timeline and press **Delete** (the last clip is kept). |
| Reorder | **Move left** / **Move right** on the selected clip. |
| Add clips | Click a recording chip in **Add clip** under the timeline. Clips may come from different files; each is trimmed independently. |
| Crop / aspect | Pick **Original**, **16:9**, **9:16**, **1:1** or **4:3**, or press **Custom crop on preview** and drag on the full-frame preview. Crops are stored normalized and converted to even pixel sizes per source clip. |
| Title | Enable **Show title**, type one or more lines and choose Top/Center/Bottom. The title is rendered with the embedded font as a transparent PNG and overlaid by FFmpeg. |
| Audio | **Keep source audio** toggles the soundtrack; **Volume** goes from 0% to 200%. Clips without audio are padded with silence so the mix stays in sync. |
| Export | Choose quality, 24/30/60 fps and press **Export MP4**. A progress bar shows the timeline fraction written; **Cancel export** stops FFmpeg and cleans up the workspace. |

Exports are **MP4 (H.264 + AAC)** written to the configured recordings folder as `reelix-YYYYMMDD-HHMMSS-edit.mp4`. After export, use **Show in folder** or open the result from the Library. The export filtergraph trims each input (`-ss/-t`), normalizes crop → scale → pad → `setsar`, concatenates (`concat` filter with matching audio, or video-only when muted/silent), overlays the title PNG, applies `volume`, and encodes with libx264 + AAC.

**Current limits:** one title overlay for the whole video; no transitions, filters or speed ramps yet; preview is muted and capped at 30 fps; an export and opening another project are mutually exclusive while FFmpeg is running. These are natural follow-ups rather than hidden behavior.

## Screenshot Editor

![Screenshot Editor](docs/screenshots/editor.png)

Capture a screenshot, then annotate it non-destructively. The canvas shows a rendered preview from the same Rust rasterizer used for export, so what you see is what gets saved.

| Tool | Shortcut | Notes |
| --- | --- | --- |
| Box | `R` | Outlined rectangle |
| Ellipse | `E` | Outlined ellipse |
| Arrow | `A` | Shaft with arrowhead |
| Pen | `P` | Anti-aliased freehand stroke |
| Marker | `H` | Translucent highlighter |
| Text | `T` | Click, type, press Enter or **Add text**; drawn with a dark readability pill |
| Pixelate | `X` | Mosaic privacy redaction (applied before vectors) |
| Crop | `C` | Drag a crop area, then **Apply crop**; non-destructive and resettable |

Other controls: color swatches and stroke width, text size, `Ctrl+Z` / `Ctrl+Shift+Z` (or `Ctrl+Y`) undo/redo, zoom buttons and mouse-wheel zoom at the cursor, `Space`+drag or middle-drag to pan, `F` fit, `1` 100%, `Ctrl+S` save, `Ctrl+Shift+S` save as, `Ctrl+C` copy to clipboard, `Esc` cancel the active drag/text/crop draft. Saving supports PNG and JPEG (quality from Settings). Saving as JPEG/PNG follows the file extension; the Save dialog validates unsupported extensions.

## Library

![Library](docs/screenshots/library.png)

- Scans the configured recordings and screenshots folders, newest first, with lazy thumbnails (video frames extracted via FFmpeg).
- Filters: All captures / Screenshots / Recordings.
- **Annotate** opens screenshots in the Editor; **Play** opens recordings in the Video Studio; **Folder** reveals the file; the trash icon asks for confirmation before deleting.
- **Refresh** rescans the folders; folder shortcuts open the recordings or screenshots directory with `xdg-open`.

## Settings

![Settings](docs/screenshots/settings.png)

Settings edits a validated draft of `~/.config/reelix/config.toml` (set `REELIX_CONFIG` to use a different file). Save writes atomically; Revert discards the draft; Reset to defaults fills the draft for review. Invalid values are clamped or normalized (for example VAAPI + WebM becomes Auto, HEVC + WebM becomes Auto, non-hex annotation colors fall back to the default).

| Key | Default | Meaning |
| --- | --- | --- |
| `output_dir` | `~/Videos/Reelix` | Recording and video export folder |
| `screenshot_dir` | `~/Pictures/Reelix` | Screenshot folder |
| `fps` | `60` | Recording frame rate (15–120) |
| `quality` | `high` | `compact`, `balanced`, `high`, `studio`, `lossless` |
| `container` | `mp4` | `mp4`, `mkv`, `webm` |
| `video_codec` | `auto` | `auto`, `h264`, `hevc`, `vp9` |
| `encoder` | `auto` | `auto`, `software`, `vaapi` |
| `capture_cursor` | `true` | Draw pointer in recordings |
| `record_system_audio` | `true` | Mix desktop audio |
| `system_audio_source` | auto | PulseAudio/PipeWire monitor source name |
| `record_microphone` | `false` | Mix microphone |
| `microphone_source` | auto | PulseAudio/PipeWire microphone source name |
| `webcam_enabled` | `false` | Webcam overlay |
| `webcam_device` | auto | V4L2 device path |
| `webcam_position` | `bottom-right` | `bottom-right`, `bottom-left`, `top-right`, `top-left` |
| `webcam_width` | `360` | Overlay width (160–960, even) |
| `countdown_secs` | `3` | Recording countdown (0–10) |
| `screenshot_format` | `png` | `png` or `jpeg` |
| `jpeg_quality` | `92` | JPEG export quality (40–100) |
| `copy_screenshot_to_clipboard` | `true` | Copy GUI captures to clipboard |
| `auto_open_editor` | `true` | Open the Editor after a GUI screenshot |
| `annotation_color` | `#FF6B57` | Default annotation color |
| `annotation_width` | `4.0` | Default stroke width (1–24) |

## Command line

```text
reelix [gui]                 Launch the desktop studio (default)
reelix record [OPTIONS]      Record the screen, a monitor, region or window
reelix screenshot [OPTIONS]  Capture a screenshot (PNG/JPEG)
reelix doctor [--json]       Check session, display, FFmpeg, encoders, audio, webcam
reelix devices               List monitors, audio sources, webcams and encoders
reelix version               Print the version
reelix help [COMMAND]        Show help
```

### `reelix record`

```bash
reelix record --duration 10 --system-audio
reelix record --monitor DVI-I-1 --fps 30 --quality balanced --format mkv
reelix record --select-region --mic --webcam /dev/video0 --countdown 0
reelix record --region 100,100,1280,720 --no-cursor --output ~/Videos/demo.mp4
reelix record --region 0,0,640,360 --duration 2 --dry-run   # print the FFmpeg command
```

Sources: `--fullscreen` (default), `--monitor NAME`, `--region X,Y,W,H`, `--region select` / `--select-region`, `--select-window` / `--window`.
Video: `--fps`, `--quality`, `--format`, `--codec`, `--encoder`, `--no-cursor`, `--duration`, `--countdown`.
Audio/camera: `--system-audio`, `--no-system-audio`, `--system-audio-source`, `--mic`, `--no-mic`, `--mic-source`, `--webcam DEVICE|auto`, `--no-webcam`, `--webcam-position`, `--webcam-width`.
Output/debug: `--output PATH`, `--dry-run`.

- Output extension selects the container when `--format` is not given (`.webm` implies VP9; `.mp4`/`.mkv` default to H.264). Conflicting `--format`/extension pairs are rejected.
- The saved path and summary are printed to stdout after completion. `Ctrl+C` stops cleanly: FFmpeg receives `q`, segments are concatenated, and the file is finalized (exit code 130).
- CLI recordings default to the configured countdown; pass `--countdown 0` for instant starts in scripts.
- `--dry-run` resolves the source/audio/webcam/output but prints the FFmpeg command instead of recording.

### `reelix screenshot`

```bash
reelix screenshot
reelix screenshot --select-region --copy
reelix screenshot --window --output ~/Pictures/note.png
reelix screenshot --region 0,0,800,600 --format jpeg
reelix screenshot --fullscreen --delay 3
```

The saved file path is printed to **stdout**; diagnostics go to stderr. The extension chooses PNG/JPEG when `--format` is omitted. `--copy` spawns a tiny background `reelix __clipboard` helper that serves the image on the X11 clipboard until another application copies something else (then exits). `--no-edit` is accepted for desktop-entry compatibility; the CLI never opens the Editor.

### `reelix doctor` and `reelix devices`

`doctor` prints a colored, sectioned report (or JSON with `--json`) covering Session, Displays, FFmpeg, Encoders, Recording, Screenshots, Picker overlay, Audio, Webcam, GPU encoding, Recording folder, Screenshot folder and Desktop integration. It exits `1` if a critical check fails and prints hints for every failure. `devices` lists monitors, audio sources with the currently selected desktop/microphone source marked `*`, webcams, FFmpeg encoders/devices and render nodes.

## Wayland support

X11 is the fully featured path. Wayland support uses installed helper tools and reports what is missing in `doctor`:

| Feature | Wayland behavior |
| --- | --- |
| Screenshots | `grim` (wlroots), `gnome-screenshot` (GNOME) or `spectacle` (KDE); PNG/JPEG, editor and clipboard still work. |
| Region/window picker | `slurp` for wlroots regions when installed; otherwise pass explicit `--region X,Y,W,H`. The frozen-screen overlay is X11-only. |
| CLI recording | `wf-recorder` backend for wlroots (`reelix record`): fullscreen or explicit region, FPS, system audio, H.264/HEVC/VP9 codecs, duration. No pause/resume, webcam overlay or interactive region picker. `gpu-screen-recorder` is detected and reported but not automated yet. |
| Studio recording | Requires X11 + FFmpeg x11grab. The Studio shows a clear notice on Wayland instead of failing silently. |
| Video Studio | Works on Wayland: it only needs FFmpeg/ffprobe and the GUI. |

## Architecture

```text
src/
  main.rs                 thin entry point -> cli::run
  lib.rs                  module wiring and VERSION
  cli/                    hand-written argument parser (args.rs) + commands (mod.rs)
  config.rs               TOML config, enums (Quality, Container, VideoCodec, Encoder, ...), sanitize
  environment.rs          session, xrandr monitors, FFmpeg caps, pactl sources, webcams, render nodes, helpers
  doctor.rs               diagnostics model, text/JSON rendering
  geometry.rs             Rect math, XRandR geometry parsing, topmost hit testing
  util.rs                 paths, timestamps, sizes, hex colors, PATH lookup
  icon.rs                 procedural RGBA app icon
  screenshot/mod.rs       x11rb GetImage -> RGBA, crop, PNG/JPEG save, clipboard, Wayland helpers
  record/plan.rs          FFmpeg recording argument builder (x11grab/pulse/v4l2/VAAPI)
  record/session.rs       live recording controller, pause/resume segments, concat, stats
  picker.rs               frozen-screen region/window overlay helper + window enumeration
  editor/mod.rs           non-destructive screenshot document, history, render orchestration
  editor/render.rs        anti-aliased rasterizer, embedded-font text, pixelation
  video/mod.rs            ffprobe metadata, clip project, crops, title PNG, export plan/session, player args
  gui/
    app.rs                app shell, navigation, job/picker/recording orchestration, overlays, toasts
    theme.rs              palette, fonts, egui visuals, gradient backdrop
    widgets.rs            custom buttons, toggles, chips, pills, vector icons, logo
    studio.rs             Capture Studio page
    video.rs              Video Studio page (player, timeline, inspector, exporter)
    editor.rs             Screenshot Editor page
    library.rs            Library page + thumbnails
    settings.rs           Settings page with validated draft
    doctor.rs             Doctor page
assets/
  io.github.codyedwin.Reelix.svg   app icon
  fonts/AdwaitaSans-Regular.ttf    embedded annotation/title font (SIL OFL 1.1, see assets/fonts/OFL-1.1.txt)
scripts/                  Python build/debug/packaging helpers ONLY (not shipped in the binary)
packaging/                desktop entry + AppStream metainfo
tests/cli_integration.rs  end-to-end CLI tests against the compiled binary
```

### Python scope

Python is used **only** for developer tooling in `scripts/` and CI helper commands:

- `scripts/build.py` — cargo build wrapper with PATH setup, optional lint/test gate, artifact size and SHA-256.
- `scripts/verify_artifacts.py` — validates images/videos with PNG/JPEG header parsing and `ffprobe`; `--self-test` generates synthetic artifacts with FFmpeg.
- `scripts/smoke_gui.py` — headful GUI smoke helper for X11 desktops (launch, wait for window, screenshot).
- `scripts/package.py` — release tarball and optional `~/.local` install.

No runtime, capture, editing, video, GUI or configuration logic is written in Python. The release binary is pure Rust plus the system FFmpeg/ffprobe binaries.

### Data flow

- **Recording**: `RecordRequest` → `build_plan` → `FfmpegPlan` (pure, unit-tested) → `RecordingSession` spawns FFmpeg, reads stdin `q` for graceful finalization, escalates to SIGINT/SIGKILL only if needed, concatenates multiple pause/resume parts with `concat` demuxer `-c copy`, and atomically moves the result into place.
- **Screenshot**: `capture` reads the X11 root window with `GetImage`, converts pixels using the root visual's channel masks, crops, saves via temp-file + rename, optionally copies with `arboard`.
- **Screenshot editing**: `EditorDocument` stores annotations/crop + bounded undo/redo. `render()` applies pixelation first, then vector annotations, producing an RGBA image used for the preview texture, exports and clipboard.
- **Video editing**: `VideoProject` stores clips (`VideoInfo` + in/out) and project settings. `ExportSession` prepares a workspace, writes the title PNG, builds the filtergraph, spawns FFmpeg with `-progress pipe:1`, parses `out_time_us` for progress, supports cancel, and removes the workspace on completion/cancel/failure. The player streams raw RGBA frames from FFmpeg (`-re`) or extracts single frames on demand; a generation counter invalidates stale decoders on seek/pause/clip changes.

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release --locked
python3 scripts/verify_artifacts.py --self-test
python3 scripts/package.py --release
```

See [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for debugging workflows, headful smoke testing on a shared X11 desktop, and release verification.

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| `FFmpeg was not found in PATH` | Install FFmpeg and restart Reelix from a shell/desktop session that has it in `PATH`. |
| Recording fails immediately | Run `reelix doctor`; check the display, `x11grab` device, chosen audio/webcam device. Try `reelix record --dry-run ...` and run the printed FFmpeg command to see detailed errors. |
| No desktop audio | Ensure PipeWire/PulseAudio is running and `pactl list short sources` shows a `.monitor` source. Select it in Settings or pass `--system-audio-source`. |
| Webcam overlay fails | Verify the `/dev/video*` device is a capture device (not a metadata-only node) and readable by your user. Try the path explicitly; 640×480 MJPG/YUYV cameras are the most compatible. |
| VAAPI export fails | Hardware encoding needs a working render node (`/dev/dri/renderD128`) and a driver supporting H.264/HEVC VAAPI. Switch encoder to Auto/Software. Lossless requires software encoding. |
| Wayland: no recording | Install `wf-recorder` (wlroots) and use the CLI, or run an X11 session for the full Studio. See [Wayland support](#wayland-support). |
| Picker overlay appears behind windows | It requests always-on-top; some window managers ignore this. Use explicit `--region X,Y,W,H` or make the compositor honor the request. |
| Video preview is black | FFmpeg/ffprobe must be installed; check the app log (`RUST_BACKTRACE=1 reelix gui` from a terminal). Preview is muted by design. |
| Export fails | The error is shown in the Export card and as a toast. Common causes: output folder not writable, a source recording was moved/deleted, or a clip was trimmed beyond its source. Re-add the clip or check the Doctor. |
| Clipboard copy does nothing from CLI | `--copy` launches a background `reelix __clipboard` helper that owns the selection until replaced. Check that the process can reach `DISPLAY` and that a clipboard manager is not clearing the selection; the GUI Copy button is an alternative. |
| Settings look wrong after editing TOML | Invalid values are clamped/normalized; run `reelix doctor` and reopen Settings. Delete `~/.config/reelix/config.toml` to reset. |

## Verification and CI

The GitHub Actions workflow lives at [`.github/workflows/ci.yml`](.github/workflows/ci.yml). It runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --all-targets` (headless-safe; display tests skip cleanly), `cargo build --release --locked`, and a CLI smoke check on Ubuntu 24.04 with FFmpeg installed. (GitHub OAuth tokens without the `workflow` scope cannot push changes to `.github/workflows/*`; the workflow was added through the GitHub API.) Local verification on the current X11 desktop exercises real screen capture, recording with system audio, the picker overlay, GUI capture/editor flows and Video Studio playback/export; artifacts are validated with `scripts/verify_artifacts.py` and `ffprobe`.

## Credits and license

- Reelix is released under the **MIT License** (see [LICENSE](LICENSE)).
- The embedded annotation/title font is **Adwaita Sans** (`assets/fonts/AdwaitaSans-Regular.ttf`), licensed under the **SIL Open Font License 1.1**; the license text is in `assets/fonts/OFL-1.1.txt`.
- Built with [egui/eframe](https://github.com/emilk/egui), [image](https://github.com/image-rs/image), [x11rb](https://github.com/psychon/x11rb), [arboard](https://github.com/1Password/arboard), [ab_glyph](https://github.com/alexheretic/ab-glyph), [serde](https://serde.rs) and [toml](https://toml.io). FFmpeg is used as an external runtime dependency and is not bundled.
- Created by [CodyEdwin](https://github.com/CodyEdwin).
