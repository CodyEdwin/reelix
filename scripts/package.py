#!/usr/bin/env python3
"""Release packaging and local install helper for Reelix (build tooling only).

Creates a relocatable tarball with the release binary, license, docs, desktop
entry and icon, plus a SHA-256 checksum. Optionally installs into ~/.local.

Python is used only for build/debug/packaging tooling; all application code is
Rust and the installed program has no Python runtime dependency.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import stat
import sys
import tarfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP_ID = "io.github.codyedwin.Reelix"


def desktop_entry_text(exec_path: str) -> str:
    """Render the desktop entry with an absolute Exec path.

    Desktop launchers started from a panel session often inherit a PATH that
    does not include ~/.local/bin (the XFCE session on this machine does not),
    so an installed entry must name the installed binary explicitly.
    """
    template = (ROOT / "packaging" / f"{APP_ID}.desktop").read_text(encoding="utf-8")
    return template.replace("Exec=reelix ", f"Exec={exec_path} ")


def version() -> str:
    for line in (ROOT / "Cargo.toml").read_text(encoding="utf-8").splitlines():
        if line.strip().startswith("version") and "=" in line:
            return line.split("=", 1)[1].strip().strip('"')
    raise SystemExit("error: could not read version from Cargo.toml")


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def package(binary: Path, out_dir: Path, ver: str) -> Path:
    if not binary.exists():
        raise SystemExit(f"error: release binary not found: {binary}\nBuild it first: python3 scripts/build.py --release")
    out_dir.mkdir(parents=True, exist_ok=True)
    arch = os.uname().machine
    name = f"reelix-{ver}-{arch}-linux"
    archive = out_dir / f"{name}.tar.gz"
    stage = out_dir / name
    if stage.exists():
        shutil.rmtree(stage)
    (stage / "share" / "applications").mkdir(parents=True)
    (stage / "share" / "icons" / "hicolor" / "scalable" / "apps").mkdir(parents=True)
    (stage / "share" / "metainfo").mkdir(parents=True)
    (stage / "bin").mkdir(parents=True)

    shutil.copy2(binary, stage / "bin" / "reelix")
    (stage / "bin" / "reelix").chmod(0o755)
    for doc in ["README.md", "CHANGELOG.md", "LICENSE"]:
        shutil.copy2(ROOT / doc, stage / doc)
    shutil.copy2(ROOT / "packaging" / f"{APP_ID}.desktop", stage / "share" / "applications" / f"{APP_ID}.desktop")
    shutil.copy2(ROOT / "assets" / f"{APP_ID}.svg", stage / "share" / "icons" / "hicolor" / "scalable" / "apps" / f"{APP_ID}.svg")
    shutil.copy2(ROOT / "packaging" / f"{APP_ID}.metainfo.xml", stage / "share" / "metainfo" / f"{APP_ID}.metainfo.xml")
    (stage / "assets" / "fonts").mkdir(parents=True)
    shutil.copy2(ROOT / "assets" / "fonts" / "OFL-1.1.txt", stage / "assets" / "fonts" / "OFL-1.1.txt")
    install_note = """Reelix is a single native Rust binary.

Quick install (no root):
  ./install.sh

The script copies bin/reelix to ~/.local/bin and installs the desktop entry and
icon under ~/.local/share. Requirements: FFmpeg/ffprobe, an X11 desktop (or the
Wayland helpers described in README.md), and standard desktop utilities.
"""
    (stage / "INSTALL.txt").write_text(install_note, encoding="utf-8")
    install_sh = """#!/bin/sh
set -eu
HERE="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
mkdir -p "$PREFIX/bin" "$PREFIX/share/applications" "$PREFIX/share/icons/hicolor/scalable/apps"
install -m 755 "$HERE/bin/reelix" "$PREFIX/bin/reelix"
install -m 644 "$HERE/share/applications/io.github.codyedwin.Reelix.desktop" "$PREFIX/share/applications/io.github.codyedwin.Reelix.desktop"
# Point the installed entry at the real binary path (sessions often do not put
# ~/.local/bin on PATH for panel launchers).
sed -i "s|^Exec=reelix |Exec=$PREFIX/bin/reelix |" "$PREFIX/share/applications/io.github.codyedwin.Reelix.desktop"
install -m 644 "$HERE/share/icons/hicolor/scalable/apps/io.github.codyedwin.Reelix.svg" "$PREFIX/share/icons/hicolor/scalable/apps/io.github.codyedwin.Reelix.svg"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$PREFIX/share/applications" >/dev/null 2>&1 || true
fi
echo "Installed Reelix to $PREFIX/bin/reelix"
echo "Run: reelix gui   (or ensure $PREFIX/bin is on your PATH)"
"""
    install_path = stage / "install.sh"
    install_path.write_text(install_sh, encoding="utf-8")
    install_path.chmod(install_path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

    with tarfile.open(archive, "w:gz") as tar:
        tar.add(stage, arcname=name)
    shutil.rmtree(stage)
    checksum = out_dir / f"{archive.name}.sha256"
    checksum.write_text(f"{sha256(archive)}  {archive.name}\n", encoding="utf-8")
    print(f"archive: {archive} ({archive.stat().st_size / (1024 * 1024):.1f} MiB)")
    print(f"sha256:  {sha256(archive)}")
    return archive


def install_local(binary: Path, prefix: Path) -> None:
    if not binary.exists():
        raise SystemExit(f"error: release binary not found: {binary}")
    bin_dir = prefix / "bin"
    apps = prefix / "share" / "applications"
    icons = prefix / "share" / "icons" / "hicolor" / "scalable" / "apps"
    metainfo = prefix / "share" / "metainfo"
    for directory in [bin_dir, apps, icons, metainfo]:
        directory.mkdir(parents=True, exist_ok=True)
    target = bin_dir / "reelix"
    shutil.copy2(binary, target)
    target.chmod(0o755)
    (apps / f"{APP_ID}.desktop").write_text(
        desktop_entry_text(str(bin_dir / "reelix")), encoding="utf-8"
    )
    shutil.copy2(ROOT / "assets" / f"{APP_ID}.svg", icons / f"{APP_ID}.svg")
    shutil.copy2(ROOT / "packaging" / f"{APP_ID}.metainfo.xml", metainfo / f"{APP_ID}.metainfo.xml")
    if shutil.which("update-desktop-database"):
        os.system(f"update-desktop-database {shlex_quote(str(apps))} >/dev/null 2>&1 || true")
    if shutil.which("gtk-update-icon-cache"):
        os.system(f"gtk-update-icon-cache -q -t -f {shlex_quote(str(prefix / 'share' / 'icons' / 'hicolor'))} >/dev/null 2>&1 || true")
    print(f"installed: {target}")
    print(f"desktop entry: {apps / (APP_ID + '.desktop')}")
    print(f"icon: {icons / (APP_ID + '.svg')}")


def shlex_quote(value: str) -> str:
    import shlex

    return shlex.quote(value)


def main() -> int:
    parser = argparse.ArgumentParser(description="Package or install Reelix")
    parser.add_argument("--binary", type=Path, default=ROOT / "target" / "release" / "reelix")
    parser.add_argument("--release", action="store_true", help="use the release binary (default; accepted for symmetry with build.py)")
    parser.add_argument("--out-dir", type=Path, default=ROOT / "dist")
    parser.add_argument("--install", action="store_true", help="install into --prefix (default ~/.local)")
    parser.add_argument("--prefix", type=Path, default=Path.home() / ".local")
    parser.add_argument("--skip-archive", action="store_true", help="with --install, do not build a tarball")
    args = parser.parse_args()

    ver = version()
    if args.install:
        install_local(args.binary, args.prefix)
        if args.skip_archive:
            return 0
    archive = package(args.binary, args.out_dir, ver)
    print(f"Packaged Reelix {ver}: {archive}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
