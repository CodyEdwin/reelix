#!/usr/bin/env python3
"""Build helper for Reelix.

Python is used ONLY for developer build and debug tooling; all shipped
application code is Rust. This script wraps cargo with the right PATH, optional
lint/test gates, artifact hashing and a concise build summary.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def cargo_env() -> dict[str, str]:
    env = os.environ.copy()
    cargo_bin = Path.home() / ".cargo" / "bin"
    if cargo_bin.is_dir():
        env["PATH"] = f"{cargo_bin}{os.pathsep}{env.get('PATH', '')}"
    env.setdefault("CARGO_TERM_COLOR", "always")
    return env


def run(cmd: list[str], *, env: dict[str, str] | None = None, cwd: Path = ROOT) -> None:
    printable = " ".join(cmd)
    print(f"\n$ {printable}", flush=True)
    started = time.monotonic()
    result = subprocess.run(cmd, cwd=cwd, env=env)
    elapsed = time.monotonic() - started
    if result.returncode != 0:
        raise SystemExit(f"command failed ({result.returncode}) after {elapsed:.1f}s: {printable}")
    print(f"  ok ({elapsed:.1f}s)", flush=True)


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def main() -> int:
    parser = argparse.ArgumentParser(description="Build Reelix")
    parser.add_argument("--release", action="store_true", help="build with --release (default)")
    parser.add_argument("--debug", action="store_true", help="build the debug profile instead")
    parser.add_argument("--no-locked", action="store_true", help="do not pass --locked to cargo")
    parser.add_argument("--check", action="store_true", help="run fmt, clippy and tests first")
    parser.add_argument("--jobs", "-j", type=int, default=None, help="cargo build parallelism")
    parser.add_argument("--quiet", "-q", action="store_true", help="pass --quiet to cargo build")
    args = parser.parse_args()

    if not shutil.which("cargo", path=cargo_env().get("PATH")):
        print("error: cargo not found (install Rust or add ~/.cargo/bin to PATH)", file=sys.stderr)
        return 2

    env = cargo_env()
    profile = "debug" if args.debug else "release"
    release = profile == "release"

    if args.check:
        run(["cargo", "fmt", "--check"], env=env)
        run(["cargo", "clippy", "--all-targets", "--", "-D", "warnings"], env=env)
        run(["cargo", "test", "--all-targets"], env=env)

    cmd = ["cargo", "build"]
    if release:
        cmd.append("--release")
    if not args.no_locked and (ROOT / "Cargo.lock").exists():
        cmd.append("--locked")
    if args.jobs:
        cmd += ["--jobs", str(args.jobs)]
    if args.quiet:
        cmd.append("--quiet")
    run(cmd, env=env)

    binary = ROOT / "target" / profile / "reelix"
    if not binary.exists():
        print(f"error: expected binary missing: {binary}", file=sys.stderr)
        return 1
    size_mb = binary.stat().st_size / (1024 * 1024)
    print(f"\nBuilt {binary} ({size_mb:.1f} MiB)")
    print(f"sha256 {sha256(binary)}")
    print("Next: python3 scripts/verify_artifacts.py --self-test")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
