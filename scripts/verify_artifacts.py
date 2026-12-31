#!/usr/bin/env python3
"""Verify Reelix capture artifacts using ffprobe and PNG/JPEG header parsing.

This is a developer/debug verification helper, not part of the runtime.
It only uses the Python standard library plus the system ffprobe binary.
"""

from __future__ import annotations

import argparse
import json
import shutil
import struct
import subprocess
import sys
from pathlib import Path


def png_size(path: Path) -> tuple[int, int]:
    with path.open("rb") as fh:
        head = fh.read(24)
    if len(head) < 24 or head[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG file")
    width, height = struct.unpack(">II", head[16:24])
    return width, height


def jpeg_size(path: Path) -> tuple[int, int]:
    data = path.read_bytes()
    if data[:2] != b"\xff\xd8":
        raise ValueError("not a JPEG file")
    i = 2
    while i + 9 < len(data):
        if data[i] != 0xFF:
            i += 1
            continue
        marker = data[i + 1]
        if marker in (0xC0, 0xC1, 0xC2, 0xC3, 0xC5, 0xC6, 0xC7, 0xC9, 0xCA, 0xCB, 0xCD, 0xCE, 0xCF):
            height, width = struct.unpack(">HH", data[i + 5 : i + 9])
            return width, height
        if marker in (0xD8, 0xD9) or 0xD0 <= marker <= 0xD7:
            i += 2
            continue
        seg_len = struct.unpack(">H", data[i + 2 : i + 4])[0]
        i += 2 + seg_len
    raise ValueError("JPEG dimensions not found")


def image_size(path: Path) -> tuple[int, int]:
    suffix = path.suffix.lower()
    if suffix == ".png":
        return png_size(path)
    if suffix in (".jpg", ".jpeg"):
        return jpeg_size(path)
    raise ValueError(f"unsupported image type: {path.suffix}")


def ffprobe(path: Path) -> dict:
    ffprobe = shutil.which("ffprobe")
    if not ffprobe:
        raise RuntimeError("ffprobe not found in PATH")
    proc = subprocess.run(
        [ffprobe, "-v", "error", "-print_format", "json", "-show_format", "-show_streams", str(path)],
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"ffprobe failed: {proc.stderr.strip()}")
    return json.loads(proc.stdout or "{}")


def verify_image(path: Path, expected: tuple[int, int] | None, min_bytes: int) -> list[str]:
    errors: list[str] = []
    if not path.exists():
        return [f"missing image: {path}"]
    if path.stat().st_size < min_bytes:
        errors.append(f"image too small ({path.stat().st_size} bytes < {min_bytes})")
    try:
        width, height = image_size(path)
        print(f"image: {path.name}: {width}x{height}, {path.stat().st_size} bytes")
        if expected:
            if (width, height) != expected:
                errors.append(f"expected {expected[0]}x{expected[1]}, got {width}x{height}")
        if width <= 0 or height <= 0:
            errors.append("image has zero dimension")
    except Exception as exc:  # noqa: BLE001 - report cleanly to CLI
        errors.append(str(exc))
    return errors


def verify_video(
    path: Path,
    *,
    require_video_codec: str | None,
    require_audio: bool,
    min_duration: float,
    allow_audio: bool,
    fps: float | None,
    expected: tuple[int, int] | None,
) -> list[str]:
    errors: list[str] = []
    if not path.exists():
        return [f"missing video: {path}"]
    if path.stat().st_size < 1024:
        errors.append(f"video too small ({path.stat().st_size} bytes)")
    try:
        info = ffprobe(path)
    except Exception as exc:  # noqa: BLE001
        return errors + [str(exc)]
    streams = info.get("streams", [])
    video = [s for s in streams if s.get("codec_type") == "video"]
    audio = [s for s in streams if s.get("codec_type") == "audio"]
    if not video:
        errors.append("no video stream")
        return errors
    v = video[0]
    width, height = int(v.get("width", 0)), int(v.get("height", 0))
    codec = v.get("codec_name", "?")
    fmt = info.get("format", {})
    duration = float(fmt.get("duration", 0) or 0)
    size = int(fmt.get("size", path.stat().st_size) or path.stat().st_size)
    print(
        f"video: {path.name}: codec={codec} {width}x{height} fps={v.get('avg_frame_rate')} "
        f"duration={duration:.2f}s audio={[a.get('codec_name') for a in audio]} "
        f"format={fmt.get('format_name')} size={size} bytes"
    )
    if expected and (width, height) != expected:
        errors.append(f"expected {expected[0]}x{expected[1]}, got {width}x{height}")
    if require_video_codec and codec != require_video_codec:
        errors.append(f"expected video codec {require_video_codec}, got {codec}")
    if require_audio and not audio:
        errors.append("expected an audio stream, none found")
    if not allow_audio and audio:
        errors.append(f"unexpected audio stream(s): {[a.get('codec_name') for a in audio]}")
    if duration + 1e-3 < min_duration:
        errors.append(f"duration {duration:.2f}s < required {min_duration:.2f}s")
    if fps is not None and duration > 0:
        try:
            num, den = (int(x) for x in str(v.get("avg_frame_rate", "0/1")).split("/"))
            actual = num / den if den else 0.0
            if abs(actual - fps) > max(2.0, fps * 0.25):
                errors.append(f"frame rate {actual:.2f} differs from requested {fps}")
        except (ValueError, ZeroDivisionError):
            pass
    return errors


def self_test() -> int:
    """Generate tiny artifacts with ffmpeg in a temp dir and validate them."""
    import tempfile

    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        print("error: ffmpeg not found", file=sys.stderr)
        return 2
    failures: list[str] = []
    with tempfile.TemporaryDirectory(prefix="reelix-verify-") as tmp:
        tmpdir = Path(tmp)
        png = tmpdir / "test.png"
        jpg = tmpdir / "test.jpg"
        mp4 = tmpdir / "test.mp4"
        subprocess.run(
            [ffmpeg, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x200:rate=30", "-frames:v", "1", "-y", str(png)],
            check=True,
        )
        subprocess.run(
            [ffmpeg, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x200:rate=30", "-frames:v", "1", "-y", str(jpg)],
            check=True,
        )
        subprocess.run(
            [
                ffmpeg, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x200:rate=30",
                "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "1.2",
                "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-y", str(mp4),
            ],
            check=True,
        )
        failures += verify_image(png, (320, 200), 500)
        failures += verify_image(jpg, (320, 200), 500)
        failures += verify_video(
            mp4, require_video_codec="h264", require_audio=True, min_duration=1.0,
            allow_audio=True, fps=30.0, expected=(320, 200),
        )
    if failures:
        print("SELF-TEST FAILED:", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("self-test: PASS")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify Reelix screenshot and video artifacts")
    parser.add_argument("--image", type=Path, help="image artifact to validate")
    parser.add_argument("--video", type=Path, help="video artifact to validate")
    parser.add_argument("--expect", help="expected WxH, e.g. 1600x900")
    parser.add_argument("--codec", help="required video codec name (e.g. h264, vp9)")
    parser.add_argument("--require-audio", action="store_true")
    parser.add_argument("--no-audio", action="store_true", help="fail if audio is present")
    parser.add_argument("--min-duration", type=float, default=0.0)
    parser.add_argument("--fps", type=float)
    parser.add_argument("--min-bytes", type=int, default=100)
    parser.add_argument("--self-test", action="store_true", help="generate and verify synthetic artifacts")
    args = parser.parse_args()

    if args.self_test:
        return self_test()
    if not args.image and not args.video:
        parser.print_help()
        return 2
    expected = None
    if args.expect:
        try:
            w, h = args.expect.lower().split("x")
            expected = (int(w), int(h))
        except ValueError:
            parser.error("--expect must look like 1600x900")
    failures: list[str] = []
    if args.image:
        failures += verify_image(args.image, expected, args.min_bytes)
    if args.video:
        failures += verify_video(
            args.video,
            require_video_codec=args.codec,
            require_audio=args.require_audio,
            min_duration=args.min_duration,
            allow_audio=not args.no_audio,
            fps=args.fps,
            expected=expected,
        )
    if failures:
        print("FAILED:", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
