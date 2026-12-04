#!/usr/bin/env python3
"""Build Linux release packages for Photon Image Suite.

Supported formats:
  - deb       (.deb via nfpm, or native dpkg-deb fallback)
  - rpm       (.rpm via nfpm)
  - arch      (Arch Linux .pkg.tar.zst via nfpm, or native tar --zstd fallback)
  - appimage  (.AppImage via appimagetool --appimage-extract-and-run)
  - flatpak   (.flatpak single-file bundle via flatpak-builder + flatpak build-bundle)
  - tarball   (portable .tar.gz archive)
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

BINARIES = [
    "photon-image-viewer",
    "photon-image-manager",
    "photon-image-editor",
    "photon-image-viewerctl",
    "photon-image-managerctl",
    "photon-image-editorctl",
    "photon-mcp",
]

DESKTOP_TEMPLATES = [
    "io.github.tienv2i.Photon.ImageViewer",
    "io.github.tienv2i.Photon.ImageManager",
    "io.github.tienv2i.Photon.ImageEditor",
]

IMAGE_MIME_TYPES = (
    "image/png;image/jpeg;image/webp;image/gif;image/bmp;image/tiff;"
    "image/avif;image/heic;image/heif;image/jxl;image/svg+xml;"
    "image/x-tga;image/x-exr;image/vnd.adobe.photoshop;image/openraster;"
)

# Non-core shared libraries that may not exist in Freedesktop Flatpak runtime or minimal distros
BUNDLED_SO_PREFIXES = (
    "libheif.so",
    "libturbojpeg.so",
    "libde265.so",
    "libdav1d.so",
    "libaom.so",
    "libx265.so",
)


def read_workspace_version() -> str:
    cargo_toml = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    in_pkg = False
    for line in cargo_toml.splitlines():
        s = line.strip()
        if s == "[workspace.package]":
            in_pkg = True
            continue
        if in_pkg and s.startswith("["):
            break
        if in_pkg:
            m = re.match(r'^version\s*=\s*"([^"]+)"', s)
            if m:
                return m.group(1)
    raise RuntimeError("Could not read [workspace.package] version from Cargo.toml")


def split_semver(version: str) -> tuple[str, str, str]:
    """Return (base_version, release, prerelease) compatible with deb/rpm/arch."""
    v = version.lstrip("v")
    if "-" in v:
        base, pre = v.split("-", 1)
        return base, "1", pre
    return v, "1", ""


def render_desktop(template_path: Path, bindir: str) -> str:
    text = template_path.read_text(encoding="utf-8")
    return text.replace("@BINDIR@", bindir).replace("@MIMETYPES@", IMAGE_MIME_TYPES)


def run(cmd: list[str], *, cwd: Path | None = None, env: dict[str, str] | None = None) -> None:
    print(f"+ {' '.join(cmd)}", flush=True)
    subprocess.run(cmd, cwd=cwd, env=env, check=True)


def collect_extra_shared_libs(bin_path: Path) -> list[Path]:
    """Inspect `ldd` output and return paths of optional codec libs to bundle in AppImage/Flatpak."""
    if shutil.which("ldd") is None:
        return []
    res = subprocess.run(
        ["ldd", str(bin_path)],
        capture_output=True,
        text=True,
        check=False,
    )
    libs: list[Path] = []
    seen: set[str] = set()
    for line in res.stdout.splitlines():
        m = re.search(r"(\S+\.so\S*)\s+=>\s+(\S+)\s+\(", line)
        if not m:
            continue
        soname, target = m.group(1), m.group(2)
        if not any(soname.startswith(p) for p in BUNDLED_SO_PREFIXES):
            continue
        p = Path(target)
        if p.exists() and soname not in seen:
            seen.add(soname)
            libs.append(p)
    return libs


def stage_unix_tree(bin_dir: Path, stage_root: Path, bindir_in_desktop: str) -> None:
    if stage_root.exists():
        shutil.rmtree(stage_root)
    usr_bin = stage_root / "usr" / "bin"
    usr_apps = stage_root / "usr" / "share" / "applications"
    usr_icons = stage_root / "usr" / "share" / "icons" / "hicolor" / "scalable" / "apps"
    usr_meta = stage_root / "usr" / "share" / "metainfo"
    usr_lic = stage_root / "usr" / "share" / "licenses" / "photon-image-suite"
    for d in (usr_bin, usr_apps, usr_icons, usr_meta, usr_lic):
        d.mkdir(parents=True, exist_ok=True)

    for b in BINARIES:
        src = bin_dir / b
        if not src.exists():
            raise FileNotFoundError(f"Missing release binary: {src}")
        dst = usr_bin / b
        shutil.copy2(src, dst)
        dst.chmod(0o755)

    pkg_linux = ROOT / "packaging" / "linux"
    for stem in DESKTOP_TEMPLATES:
        tpl = pkg_linux / f"{stem}.desktop.in"
        (usr_apps / f"{stem}.desktop").write_text(
            render_desktop(tpl, bindir_in_desktop), encoding="utf-8"
        )
        shutil.copy2(pkg_linux / f"{stem}.svg", usr_icons / f"{stem}.svg")

    shutil.copy2(
        pkg_linux / "io.github.tienv2i.Photon.metainfo.xml",
        usr_meta / "io.github.tienv2i.Photon.metainfo.xml",
    )
    license_src = ROOT / "LICENSE"
    if license_src.exists():
        shutil.copy2(license_src, usr_lic / "LICENSE")
    else:
        (usr_lic / "LICENSE").write_text("Apache-2.0\n", encoding="utf-8")


def build_with_nfpm(fmt: str, version: str, out_dir: Path) -> Path:
    base_ver, rel, pre = split_semver(version)
    env = os.environ.copy()
    env["PHOTON_VERSION"] = base_ver
    env["PHOTON_RELEASE"] = rel
    env["PHOTON_PRERELEASE"] = pre

    if fmt == "deb":
        target = out_dir / f"photon-image-suite_{version}_amd64.deb"
        packager = "deb"
    elif fmt == "rpm":
        rpm_ver = f"{base_ver}-{rel}.{pre.replace('-', '.')}" if pre else f"{base_ver}-{rel}"
        target = out_dir / f"photon-image-suite-{rpm_ver}.x86_64.rpm"
        packager = "rpm"
    elif fmt == "arch":
        arch_ver = version.replace("-", ".")
        target = out_dir / f"photon-image-suite-{arch_ver}-1-x86_64.pkg.tar.zst"
        packager = "archlinux"
    else:
        raise ValueError(f"Unsupported nfpm format: {fmt}")

    run(
        [
            "nfpm",
            "package",
            "--config",
            str(ROOT / "packaging" / "linux" / "nfpm.yaml"),
            "--packager",
            packager,
            "--target",
            str(target),
        ],
        cwd=ROOT,
        env=env,
    )
    return target


def build_deb_native(stage_root: Path, version: str, out_dir: Path) -> Path:
    deb_root = out_dir / "_deb_build"
    if deb_root.exists():
        shutil.rmtree(deb_root)
    shutil.copytree(stage_root / "usr", deb_root / "usr")
    debian_dir = deb_root / "DEBIAN"
    debian_dir.mkdir(parents=True, exist_ok=True)
    # Debian versions use `~` for pre-release sorting (e.g. 1.0.0~beta.1-1)
    deb_ver = version.replace("-", "~") + "-1"
    control = f"""Package: photon-image-suite
Version: {deb_ver}
Section: graphics
Priority: optional
Architecture: amd64
Maintainer: Photon Image Suite Contributors <noreply@github.com>
Depends: libgtk-3-0 | libgtk-3-0t64, libxkbcommon0, libgl1, libheif1, libturbojpeg0 | libturbojpeg
Recommends: poppler-utils
Homepage: https://github.com/tienv2i/photon
Description: Fast native Linux Image Viewer, Manager, and layered Image Editor
 Photon Image Suite includes photon-image-viewer, photon-image-manager,
 photon-image-editor, lightweight CLI controllers (*ctl), and photon-mcp.
"""
    (debian_dir / "control").write_text(control, encoding="utf-8")
    target = out_dir / f"photon-image-suite_{version}_amd64.deb"
    run(["dpkg-deb", "--root-owner-group", "--build", str(deb_root), str(target)])
    shutil.rmtree(deb_root)
    return target


def build_arch_native(stage_root: Path, version: str, out_dir: Path) -> Path:
    arch_root = out_dir / "_arch_build"
    if arch_root.exists():
        shutil.rmtree(arch_root)
    shutil.copytree(stage_root / "usr", arch_root / "usr")
    total_size = sum(p.stat().st_size for p in arch_root.rglob("*") if p.is_file())
    pkgver = version.replace("-", ".") + "-1"
    pkginfo = f"""pkgname = photon-image-suite
pkgbase = photon-image-suite
pkgver = {pkgver}
pkgdesc = Fast native Linux Image Viewer, Manager, and layered Image Editor
url = https://github.com/tienv2i/photon
builddate = {int(time.time())}
packager = Photon Image Suite CI <noreply@github.com>
size = {total_size}
arch = x86_64
license = Apache-2.0
depend = gtk3
depend = libxkbcommon
depend = libglvnd
depend = libheif
depend = libjpeg-turbo
optdepend = poppler: PDF rendering support
"""
    (arch_root / ".PKGINFO").write_text(pkginfo, encoding="utf-8")
    target = out_dir / f"photon-image-suite-{version.replace('-', '.')}-1-x86_64.pkg.tar.zst"
    run(
        [
            "tar",
            "--zstd",
            "-cf",
            str(target),
            "-C",
            str(arch_root),
            ".PKGINFO",
            "usr",
        ]
    )
    shutil.rmtree(arch_root)
    return target


def build_tarball(stage_root: Path, version: str, out_dir: Path) -> Path:
    target = out_dir / f"photon-image-suite-{version}-linux-x86_64.tar.gz"
    top = f"photon-image-suite-{version}"
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / top
        shutil.copytree(stage_root / "usr", root)
        run(["tar", "-czf", str(target), "-C", tmp, top])
    return target


def build_appimage(bin_dir: Path, stage_root: Path, version: str, out_dir: Path) -> Path:
    appdir = out_dir / "PhotonImageSuite.AppDir"
    if appdir.exists():
        shutil.rmtree(appdir)
    shutil.copytree(stage_root / "usr", appdir / "usr")

    # Bundle non-standard codec shared libs if linked
    lib_dir = appdir / "usr" / "lib"
    lib_dir.mkdir(parents=True, exist_ok=True)
    for lib in collect_extra_shared_libs(bin_dir / "photon-image-viewer"):
        dst = lib_dir / lib.name
        if not dst.exists():
            shutil.copy2(lib, dst)

    apprun_src = ROOT / "packaging" / "linux" / "appimage" / "AppRun"
    apprun_dst = appdir / "AppRun"
    shutil.copy2(apprun_src, apprun_dst)
    apprun_dst.chmod(apprun_dst.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

    # Top-level .desktop and icon required by appimagetool
    desktop_src = appdir / "usr" / "share" / "applications" / "io.github.tienv2i.Photon.ImageViewer.desktop"
    desktop_txt = desktop_src.read_text(encoding="utf-8").replace(
        "Exec=/usr/bin/photon-image-viewer", "Exec=photon-image-viewer"
    ).replace("TryExec=/usr/bin/photon-image-viewer", "TryExec=photon-image-viewer")
    (appdir / "io.github.tienv2i.Photon.ImageViewer.desktop").write_text(desktop_txt, encoding="utf-8")
    shutil.copy2(
        ROOT / "packaging" / "linux" / "io.github.tienv2i.Photon.ImageViewer.svg",
        appdir / "io.github.tienv2i.Photon.ImageViewer.svg",
    )

    tool = os.environ.get("APPIMAGETOOL") or shutil.which("appimagetool")
    if not tool:
        raise RuntimeError(
            "appimagetool not found. Set APPIMAGETOOL=/path/to/appimagetool-x86_64.AppImage or install it in PATH."
        )

    target = out_dir / f"photon-image-suite-{version}-x86_64.AppImage"
    env = os.environ.copy()
    env["ARCH"] = "x86_64"
    cmd = [tool]
    if str(tool).endswith(".AppImage"):
        cmd.append("--appimage-extract-and-run")
    cmd.extend([str(appdir), str(target)])
    run(cmd, env=env)
    shutil.rmtree(appdir)
    return target


def build_flatpak(bin_dir: Path, version: str, out_dir: Path) -> Path:
    fp_work = out_dir / "_flatpak_work"
    if fp_work.exists():
        shutil.rmtree(fp_work)
    fp_work.mkdir(parents=True, exist_ok=True)

    # Stage tree for Flatpak manifest (`stage/bin`, `stage/share`, `stage/lib`)
    stage_tmp = fp_work / "_stage_tmp"
    stage_unix_tree(bin_dir, stage_tmp, "/app/bin")
    fp_stage = fp_work / "stage"
    shutil.move(str(stage_tmp / "usr"), str(fp_stage))
    shutil.rmtree(stage_tmp)

    lib_dir = fp_stage / "lib"
    lib_dir.mkdir(parents=True, exist_ok=True)
    for lib in collect_extra_shared_libs(bin_dir / "photon-image-viewer"):
        dst = lib_dir / lib.name
        if not dst.exists():
            shutil.copy2(lib, dst)

    manifest_src = ROOT / "packaging" / "linux" / "flatpak" / "io.github.tienv2i.Photon.yml"
    manifest_dst = fp_work / "io.github.tienv2i.Photon.yml"
    shutil.copy2(manifest_src, manifest_dst)

    build_dir = fp_work / "build-dir"
    repo_dir = fp_work / "repo"
    run(
        [
            "flatpak-builder",
            "--force-clean",
            "--user",
            f"--repo={repo_dir}",
            str(build_dir),
            str(manifest_dst),
        ],
        cwd=fp_work,
    )
    target = out_dir / f"photon-image-suite-{version}-x86_64.flatpak"
    run(
        [
            "flatpak",
            "build-bundle",
            str(repo_dir),
            str(target),
            "io.github.tienv2i.Photon",
        ],
        cwd=fp_work,
    )
    shutil.rmtree(fp_work)
    return target


def main() -> int:
    parser = argparse.ArgumentParser(description="Package Photon Image Suite for Linux.")
    parser.add_argument(
        "--formats",
        default="deb,rpm,arch,tarball",
        help="Comma-separated formats: deb,rpm,arch,appimage,flatpak,tarball (or 'all')",
    )
    parser.add_argument(
        "--bin-dir",
        type=Path,
        default=ROOT / "target" / "release",
        help="Directory containing compiled release binaries",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=ROOT / "dist",
        help="Output directory for generated packages",
    )
    parser.add_argument(
        "--version",
        default=None,
        help="Override package version (default: Cargo.toml [workspace.package].version)",
    )
    args = parser.parse_args()

    version = args.version or read_workspace_version()
    formats = (
        ["deb", "rpm", "arch", "appimage", "flatpak", "tarball"]
        if args.formats.strip() == "all"
        else [f.strip().lower() for f in args.formats.split(",") if f.strip()]
    )

    args.out_dir.mkdir(parents=True, exist_ok=True)
    stage_root = ROOT / "dist" / "stage"
    stage_unix_tree(args.bin_dir, stage_root, "/usr/bin")

    has_nfpm = shutil.which("nfpm") is not None
    produced: list[Path] = []
    for fmt in formats:
        if fmt in ("deb", "rpm", "arch"):
            if has_nfpm:
                produced.append(build_with_nfpm(fmt, version, args.out_dir))
            elif fmt == "deb":
                produced.append(build_deb_native(stage_root, version, args.out_dir))
            elif fmt == "arch":
                produced.append(build_arch_native(stage_root, version, args.out_dir))
            else:
                raise RuntimeError("rpm packaging requires `nfpm` installed in PATH")
        elif fmt == "tarball":
            produced.append(build_tarball(stage_root, version, args.out_dir))
        elif fmt == "appimage":
            produced.append(build_appimage(args.bin_dir, stage_root, version, args.out_dir))
        elif fmt == "flatpak":
            produced.append(build_flatpak(args.bin_dir, version, args.out_dir))
        else:
            raise ValueError(f"Unknown format: {fmt}")

    print("\nPackaged artifacts:")
    for p in produced:
        sz_mb = p.stat().st_size / (1024 * 1024)
        print(f"  - {p} ({sz_mb:.2f} MiB)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
