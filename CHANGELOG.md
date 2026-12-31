# Changelog

All notable changes to Reelix are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Fixed

- Packaging: the installed desktop entry now uses an absolute `Exec` path
  (`<prefix>/bin/reelix`), so launchers from the applications menu work in
  sessions whose `PATH` does not include `~/.local/bin`; the duplicate
  `Graphics` category was removed from the entry and its desktop actions.

## [1.0.0] — 2026-12-31

### Added

- Native Rust desktop studio (egui/eframe) with Studio, Video Studio, Editor, Library, Settings and Doctor pages.
- Screen recording on X11 through FFmpeg: full screen, monitor, region or window, 24–120 FPS,
  H.264/HEVC/VP9 with MP4/MKV/WebM output, quality presets and optional VAAPI encoding.
- System audio (PulseAudio/PipeWire monitor), microphone, audio mixing and webcam overlay.
- Countdown, live timer/size readout and pause/resume using segments concatenated losslessly.
- **Video Studio**: embedded FFmpeg-backed player (play/pause, scrubbing, clip-aware playback),
  non-destructive multi-clip timeline (trim in/out, split, delete, reorder, add clips), aspect
  presets and custom crop, title overlay rendered with the embedded font, mute/volume, quality/FPS
  selection and H.264/AAC MP4 export with live progress and cancel.
- Native X11 screenshot capture via x11rb; PNG/JPEG export and clipboard copy (CLI `--copy`
  launches a small background clipboard helper from the same binary).
- Frozen-screen region and window picker overlay with magnifier, size badge and thirds guides.
- Screenshot editor: rectangle, ellipse, arrow, pen, highlighter, text, pixelate/blur, crop,
  undo/redo, zoom/pan, save/save-as and copy.
- Scriptable CLI: `gui`, `record`, `screenshot`, `doctor`, `devices`, `version`, `help`.
- Doctor with text/JSON output and actionable hints; Library with lazy video thumbnails.
- MIT license, CI workflow, desktop entry, AppStream metadata, Python build/package/debug scripts
  and embedded Adwaita Sans (SIL OFL 1.1) for annotation/title rendering.

[Unreleased]: https://github.com/CodyEdwin/reelix/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/CodyEdwin/reelix/releases/tag/v1.0.0
