#!/usr/bin/env python3
"""Headful GUI smoke/debug helper for Reelix (developer tooling only).

Launches the GUI on an X11 display, waits for its window, captures screenshots
with ffmpeg x11grab and can drive basic clicks/keys through xdotool. Used for
debugging and generating README screenshots; it is not shipped in the binary.
"""

from __future__ import annotations

import argparse
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def which_or_die(name: str) -> str:
    path = shutil.which(name)
    if not path:
        raise SystemExit(f"error: required tool not found: {name}")
    return path


def find_window(title: str, timeout: float = 20.0) -> str | None:
    xdotool = shutil.which("xdotool")
    if not xdotool:
        return None
    deadline = time.time() + timeout
    while time.time() < deadline:
        out = subprocess.run(
            [xdotool, "search", "--onlyvisible", "--name", title],
            capture_output=True, text=True,
        )
        ids = [line.strip() for line in out.stdout.splitlines() if line.strip()]
        if ids:
            return ids[-1]
        time.sleep(0.25)
    return None


def grab(output: Path, display: str, window: str | None = None, full_screen: bool = False) -> None:
    """Grab the X11 desktop and (by default) crop to the Reelix window."""
    ffmpeg = which_or_die("ffmpeg")
    output.parent.mkdir(parents=True, exist_ok=True)
    full = output.with_name(output.stem + "-full.png")
    subprocess.run(
        [
            ffmpeg, "-v", "error", "-f", "x11grab", "-video_size", "1600x900",
            "-i", display, "-frames:v", "1", "-y", str(full),
        ],
        check=True,
    )
    if full_screen or not window or not shutil.which("xdotool"):
        full.replace(output)
        return
    info = subprocess.run(
        ["xdotool", "getwindowgeometry", "--shell", window],
        capture_output=True, text=True,
    ).stdout
    values = dict(line.split("=", 1) for line in info.splitlines() if "=" in line)
    try:
        x, y, w, h = (int(values[k]) for k in ("X", "Y", "WIDTH", "HEIGHT"))
    except (KeyError, ValueError):
        full.replace(output)
        return
    crop = subprocess.run(
        [ffmpeg, "-v", "error", "-i", str(full), "-vf", f"crop={w}:{h}:{x}:{y}", "-frames:v", "1", "-y", str(output)],
        capture_output=True,
    )
    if crop.returncode != 0:
        full.replace(output)
    else:
        full.unlink(missing_ok=True)


def activate(window: str) -> None:
    xdotool = shutil.which("xdotool")
    if not xdotool:
        return
    for args in (["windowmap", window], ["windowraise", window], ["windowactivate", "--sync", window]):
        subprocess.run([xdotool, *args], capture_output=True)
        time.sleep(0.15)


def main() -> int:
    parser = argparse.ArgumentParser(description="Launch and smoke-test the Reelix GUI")
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "release" / "reelix")
    parser.add_argument("--display", default=os.environ.get("DISPLAY", ":0.0"))
    parser.add_argument("--title", default="Reelix")
    parser.add_argument("--out-dir", type=Path, default=ROOT / "docs" / "screenshots")
    parser.add_argument("--name", default="gui-studio.png", help="output screenshot filename")
    parser.add_argument("--full-screen", action="store_true", help="keep the whole desktop instead of cropping to the window")
    parser.add_argument("--timeout", type=float, default=25.0)
    parser.add_argument("--keep-open", action="store_true", help="leave the GUI running")
    parser.add_argument("--capture-only", action="store_true", help="grab one screenshot and exit")
    args = parser.parse_args()

    if not args.binary.exists():
        print(f"error: binary not found: {args.binary}", file=sys.stderr)
        return 2
    if not os.environ.get("DISPLAY") and ":" in args.display:
        os.environ["DISPLAY"] = args.display

    env = os.environ.copy()
    log_path = args.out_dir / "gui-smoke.log"
    args.out_dir.mkdir(parents=True, exist_ok=True)
    log = log_path.open("w")
    proc = subprocess.Popen(
        [str(args.binary), "gui"], stdout=log, stderr=subprocess.STDOUT, env=env, start_new_session=True,
    )
    try:
        window = find_window(args.title, args.timeout)
        if not window:
            print(f"error: GUI window '{args.title}' not found within {args.timeout}s", file=sys.stderr)
            return 1
        print(f"window: {window}")
        activate(window)
        time.sleep(1.5)
        out = args.out_dir / args.name
        grab(out, args.display, window, args.full_screen)
        print(f"captured: {out}")
        if args.capture_only:
            return 0
        # Optional interaction hooks are intentionally environment-driven; see
        # docs/DEVELOPMENT.md for the full smoke workflow.
        if args.keep_open:
            print("GUI left running (--keep-open). Press Ctrl+C to terminate.")
            while proc.poll() is None:
                time.sleep(0.5)
        return 0
    finally:
        log.close()
        if not args.keep_open and proc.poll() is None:
            try:
                os.killpg(proc.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(proc.pid, signal.SIGKILL)


if __name__ == "__main__":
    raise SystemExit(main())
