#!/usr/bin/env python3
"""Per-application modular builder, Prod installer, and side-by-side Dev installer.

Supports building and installing each application in `crates/apps/*` independently:
- `viewer`  (`crates/apps/image-viewer` — active in `0.1-dev`)
- `manager` (`crates/apps/image-manager` — roadmap, auto-enabled once crate dir exists)
- `editor`  (`crates/apps/image-editor` — roadmap, auto-enabled once crate dir exists)
- `all`     (all currently active apps in the workspace)

Key guarantees:
1. Building `<app>` invokes `cargo build` ONLY on `<app>`'s packages (`-p ...`), never
   compiling unrelated apps or GUI crates when `--role headless` / `--role cli` is chosen.
2. `install <app>` installs optimized `--release` Prod binaries + `.desktop` launcher.
3. `install-dev <app>` installs isolated `-dev` wrappers + `.Dev.desktop` launcher into
   `~/.local` (by default) with `<ENV_PREFIX>_PROFILE=dev`, so Prod and Dev coexist 100%
   side-by-side with separate taskbar icons, sockets, logs, and `config.json` files.
"""

from __future__ import annotations

import argparse
import dataclasses
import json
import os
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
PACKAGING_LINUX = ROOT / "packaging" / "linux"
ICON_SIZES = (16, 24, 32, 48, 64, 128, 256)


@dataclasses.dataclass(frozen=True)
class AppSpec:
    alias: str
    slug: str
    display_name: str
    app_id: str
    env_prefix: str
    crate_dir: pathlib.Path
    pkg_gui: str
    pkg_cli: str
    pkg_headless: str
    bin_gui: str
    bin_cli: str
    bin_headless: str
    mime_types: str

    @property
    def is_implemented(self) -> bool:
        return (self.crate_dir / "gui" / "Cargo.toml").is_file()


VIEWER_MIME_LIST: tuple[str, ...] = (
    # Standard & Web/Mobile Raster
    "image/png",
    "image/apng",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "image/bmp",
    # Modern High-Efficiency Containers (HEIC / HEIF / AVIF / JPEG XL / JPEG 2000)
    "image/heic",
    "image/heif",
    "image/heic-sequence",
    "image/heif-sequence",
    "image/avif",
    "image/jxl",
    "image/jp2",
    "image/x-jp2",
    "image/jpx",
    "image/jpm",
    # Vector & Layered Formats (note: archive/doc containers cbz/zip/pdf intentionally excluded)
    "image/svg+xml",
    "image/svg+xml-compressed",
    "image/vnd.adobe.photoshop",
    # HDR, Icons & Technical Raster
    "image/tiff",
    "image/qoi",
    "image/x-tga",
    "image/vnd.microsoft.icon",
    "image/x-win-bitmap",
    "image/x-icns",
    "image/x-portable-anymap",
    "image/x-portable-bitmap",
    "image/x-portable-graymap",
    "image/x-portable-pixmap",
    "image/x-exr",
    "image/vnd.radiance",
    "image/x-hdr",
    "image/x-farbfeld",
    "image/vnd.ms-dds",
    # Camera RAW
    "image/x-adobe-dng",
    "image/x-canon-cr2",
    "image/x-canon-cr3",
    "image/x-nikon-nef",
    "image/x-sony-arw",
    "image/x-fuji-raf",
    "image/x-olympus-orf",
    "image/x-panasonic-rw2",
    "image/x-pentax-pef",
    "image/x-dcraw",
)
VIEWER_MIMES = ";".join(VIEWER_MIME_LIST) + ";"
EDITOR_MIMES = (
    "image/openraster;image/png;image/jpeg;image/webp;image/tiff;"
    "image/avif;image/heic;image/heif;image/bmp;image/gif;image/qoi;"
    "image/x-tga;image/vnd.microsoft.icon;image/vnd.adobe.photoshop;"
)

APP_SPECS: dict[str, AppSpec] = {
    "viewer": AppSpec(
        alias="viewer",
        slug="photon-image-viewer",
        display_name="Photon Image Viewer",
        app_id="io.github.tienv2i.Photon.ImageViewer",
        env_prefix="PHOTON_VIEWER",
        crate_dir=ROOT / "crates" / "apps" / "image-viewer",
        pkg_gui="viewer-gui",
        pkg_cli="viewer-cli",
        pkg_headless="viewer-headless",
        bin_gui="photon-image-viewer",
        bin_cli="photon-image-viewerctl",
        bin_headless="photon-image-viewer-headless",
        mime_types=VIEWER_MIMES,
    ),
    "manager": AppSpec(
        alias="manager",
        slug="photon-image-manager",
        display_name="Photon Image Manager",
        app_id="io.github.tienv2i.Photon.ImageManager",
        env_prefix="PHOTON_MANAGER",
        crate_dir=ROOT / "crates" / "apps" / "image-manager",
        pkg_gui="manager-gui",
        pkg_cli="manager-cli",
        pkg_headless="manager-headless",
        bin_gui="photon-image-manager",
        bin_cli="photon-image-managerctl",
        bin_headless="photon-image-manager-headless",
        mime_types="",
    ),
    "editor": AppSpec(
        alias="editor",
        slug="photon-image-editor",
        display_name="Photon Image Editor",
        app_id="io.github.tienv2i.Photon.ImageEditor",
        env_prefix="PHOTON_EDITOR",
        crate_dir=ROOT / "crates" / "apps" / "image-editor",
        pkg_gui="editor-gui",
        pkg_cli="editor-cli",
        pkg_headless="editor-headless",
        bin_gui="photon-image-editor",
        bin_cli="photon-image-editorctl",
        bin_headless="photon-image-editor-headless",
        mime_types=EDITOR_MIMES,
    ),
}


def resolve_selected_apps(target: str) -> list[AppSpec]:
    key = target.strip().lower()
    if key == "all":
        active = [spec for spec in APP_SPECS.values() if spec.is_implemented]
        if not active:
            raise SystemExit("error: no implemented apps found under crates/apps/")
        return active
    if key not in APP_SPECS:
        valid = ", ".join([*APP_SPECS.keys(), "all"])
        raise SystemExit(f"error: unknown app '{target}' (expected: {valid})")
    spec = APP_SPECS[key]
    if not spec.is_implemented:
        raise SystemExit(
            f"error: app '{spec.alias}' ({spec.slug}) is on the next roadmap phase and "
            f"has not been scaffolded yet at {spec.crate_dir}."
        )
    return [spec]


def run(cmd: list[str], *, check: bool = False) -> subprocess.CompletedProcess[str]:
    return subprocess.run(cmd, cwd=ROOT, text=True, check=check)


def is_writable_prefix(prefix: pathlib.Path) -> bool:
    cur = prefix
    while not cur.exists() and cur != cur.parent:
        cur = cur.parent
    return os.access(cur, os.W_OK)


def maybe_privileged(cmd: list[str], needs_root: bool) -> list[str]:
    if not needs_root or os.geteuid() == 0:
        return cmd
    res = subprocess.run(["sudo", "-n", "true"], capture_output=True, check=False)
    if res.returncode == 0:
        return ["sudo", "-n", "--", *cmd]
    return ["sudo", "--", *cmd]


def invoking_user() -> tuple[str, pathlib.Path] | None:
    name = os.environ.get("SUDO_USER")
    if os.geteuid() != 0 or not name:
        return None
    import pwd

    try:
        return name, pathlib.Path(pwd.getpwnam(name).pw_dir)
    except KeyError:
        return None


def packages_for_role(spec: AppSpec, role: str, with_headless: bool) -> list[str]:
    if role == "gui":
        pkgs = [spec.pkg_gui, spec.pkg_cli]
    elif role == "headless":
        pkgs = [spec.pkg_headless, spec.pkg_cli]
    elif role == "cli":
        pkgs = [spec.pkg_cli]
    elif role == "full":
        pkgs = [spec.pkg_gui, spec.pkg_cli, spec.pkg_headless]
    else:
        raise SystemExit(f"unknown role: {role}")
    if with_headless and spec.pkg_headless not in pkgs:
        pkgs.append(spec.pkg_headless)
    return pkgs


def build_apps(
    specs: list[AppSpec],
    *,
    release: bool,
    role: str = "gui",
    with_headless: bool = False,
) -> int:
    cmd = ["cargo", "build"]
    for spec in specs:
        for pkg in packages_for_role(spec, role, with_headless):
            cmd.extend(["-p", pkg])
    if release:
        cmd.append("--release")
    print("+", " ".join(cmd))
    return run(cmd).returncode


def render_desktop(template_path: pathlib.Path, bindir: pathlib.Path, mimetypes: str) -> str:
    return (
        template_path.read_text(encoding="utf-8")
        .replace("@BINDIR@", str(bindir))
        .replace("@MIMETYPES@", mimetypes)
    )


def validate_desktop_file(path: pathlib.Path) -> int:
    validator = shutil.which("desktop-file-validate")
    if not validator:
        return 0
    res = subprocess.run([validator, str(path)], capture_output=True, text=True, check=False)
    if res.returncode != 0:
        print(res.stdout or res.stderr, file=sys.stderr)
    return res.returncode


def rasterise_svg(svg_path: pathlib.Path, size: int, dest: pathlib.Path) -> bool:
    rsvg = shutil.which("rsvg-convert")
    if not rsvg or not svg_path.is_file():
        return False
    dest.parent.mkdir(parents=True, exist_ok=True)
    res = subprocess.run(
        [rsvg, "-w", str(size), "-h", str(size), str(svg_path), "-o", str(dest)],
        check=False,
    )
    return res.returncode == 0 and dest.is_file()


def install_file(src: pathlib.Path, dst: pathlib.Path, mode: str, needs_root: bool) -> int:
    if not needs_root:
        dst.parent.mkdir(parents=True, exist_ok=True)
        tmp = dst.parent / f".{dst.name}.tmp-{os.getpid()}"
        shutil.copyfile(src, tmp)
        os.chmod(tmp, int(mode, 8))
        os.replace(tmp, dst)
        return 0
    return run(maybe_privileged(["install", "-D", f"-m{mode}", str(src), str(dst)], needs_root)).returncode


def refresh_desktop_caches(
    prefix: pathlib.Path,
    needs_root: bool,
    *,
    refresh_icon_cache: bool = True,
) -> None:
    apps_dir = prefix / "share" / "applications"
    if shutil.which("update-desktop-database") and apps_dir.is_dir():
        run(maybe_privileged(["update-desktop-database", str(apps_dir)], needs_root))

    if not refresh_icon_cache:
        return

    theme_dir = prefix / "share" / "icons" / "hicolor"
    if theme_dir.is_dir():
        sys_index = pathlib.Path("/usr/share/icons/hicolor/index.theme")
        local_index = theme_dir / "index.theme"
        if sys_index.is_file() and not local_index.is_file():
            stage_idx = ROOT / "target" / "install-stage" / "index.theme"
            stage_idx.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(sys_index, stage_idx)
            install_file(stage_idx, local_index, "644", needs_root)
        if shutil.which("gtk-update-icon-cache") and local_index.is_file():
            run(
                maybe_privileged(
                    ["gtk-update-icon-cache", "-f", "-t", str(theme_dir)],
                    needs_root,
                )
            )


def warn_if_user_shadows(prefix: pathlib.Path, desktop_id: str) -> None:
    caller = invoking_user()
    home = caller[1] if caller else pathlib.Path.home()
    user_prefix = (home / ".local").resolve()
    if prefix.resolve() == user_prefix:
        return
    shadow = user_prefix / "share" / "applications" / f"{desktop_id}.desktop"
    if shadow.exists():
        print(
            f"WARNING: user-local launcher {shadow} shadows {prefix}.\n"
            f"  Remove it with: python3 scripts/app.py uninstall --user <app>",
            file=sys.stderr,
        )


def set_default_mime_handler(desktop_id: str, mime_types: str) -> None:
    xdg_mime = shutil.which("xdg-mime")
    if not xdg_mime or not mime_types:
        return
    caller = invoking_user()
    for mime in (m for m in mime_types.split(";") if m):
        cmd = [xdg_mime, "default", f"{desktop_id}.desktop", mime]
        if caller:
            name, home = caller
            cmd = [
                "sudo",
                "-u",
                name,
                "env",
                f"HOME={home}",
                f"XDG_CONFIG_HOME={home / '.config'}",
                *cmd,
            ]
        subprocess.run(cmd, check=False)


def prod_targets(spec: AppSpec, prefix: pathlib.Path, with_headless: bool) -> dict[str, pathlib.Path]:
    share = prefix / "share"
    out = {
        spec.bin_gui: prefix / "bin" / spec.bin_gui,
        spec.bin_cli: prefix / "bin" / spec.bin_cli,
        "desktop": share / "applications" / f"{spec.app_id}.desktop",
        "icon_svg": share / "icons" / "hicolor" / "scalable" / "apps" / f"{spec.app_id}.svg",
    }
    if with_headless:
        out[spec.bin_headless] = prefix / "bin" / spec.bin_headless
    for edge in ICON_SIZES:
        out[f"icon_{edge}"] = (
            share / "icons" / "hicolor" / f"{edge}x{edge}" / "apps" / f"{spec.app_id}.png"
        )
    return out


def dev_targets(spec: AppSpec, prefix: pathlib.Path, with_headless: bool) -> dict[str, pathlib.Path]:
    share = prefix / "share"
    dev_id = f"{spec.app_id}.Dev"
    out = {
        f"{spec.bin_gui}-dev": prefix / "bin" / f"{spec.bin_gui}-dev",
        f"{spec.bin_cli}-dev": prefix / "bin" / f"{spec.bin_cli}-dev",
        "desktop": share / "applications" / f"{dev_id}.desktop",
        "icon_svg": share / "icons" / "hicolor" / "scalable" / "apps" / f"{dev_id}.svg",
    }
    if with_headless:
        out[f"{spec.bin_headless}-dev"] = prefix / "bin" / f"{spec.bin_headless}-dev"
    for edge in ICON_SIZES:
        out[f"icon_{edge}"] = (
            share / "icons" / "hicolor" / f"{edge}x{edge}" / "apps" / f"{dev_id}.png"
        )
    return out


def cmd_install_prod(
    specs: list[AppSpec],
    prefix: pathlib.Path,
    *,
    with_headless: bool,
    skip_build: bool,
    set_default: bool,
) -> int:
    if not skip_build:
        rc = build_apps(specs, release=True, role="gui", with_headless=with_headless)
        if rc != 0:
            return rc

    needs_root = not is_writable_prefix(prefix)
    stage = ROOT / "target" / "install-stage" / "prod"
    stage.mkdir(parents=True, exist_ok=True)
    rel_dir = ROOT / "target" / "release"
    bindir = prefix / "bin"

    for spec in specs:
        targets = prod_targets(spec, prefix, with_headless)
        required_bins = [spec.bin_gui, spec.bin_cli] + ([spec.bin_headless] if with_headless else [])
        for bname in required_bins:
            if not (rel_dir / bname).is_file():
                print(f"error: missing built binary {rel_dir / bname}", file=sys.stderr)
                return 1

        desktop_tpl = PACKAGING_LINUX / f"{spec.app_id}.desktop.in"
        staged_desktop = stage / f"{spec.app_id}.desktop"
        staged_desktop.write_text(
            render_desktop(desktop_tpl, bindir, spec.mime_types),
            encoding="utf-8",
        )
        if validate_desktop_file(staged_desktop) != 0:
            return 1

        sources: dict[str, tuple[pathlib.Path, str]] = {
            spec.bin_gui: (rel_dir / spec.bin_gui, "755"),
            spec.bin_cli: (rel_dir / spec.bin_cli, "755"),
            "desktop": (staged_desktop, "644"),
        }
        if with_headless:
            sources[spec.bin_headless] = (rel_dir / spec.bin_headless, "755")

        svg_src = PACKAGING_LINUX / f"{spec.app_id}.svg"
        if svg_src.is_file():
            sources["icon_svg"] = (svg_src, "644")
            for edge in ICON_SIZES:
                png_stage = stage / "icons" / spec.alias / f"{edge}x{edge}" / f"{spec.app_id}.png"
                if rasterise_svg(svg_src, edge, png_stage):
                    sources[f"icon_{edge}"] = (png_stage, "644")

        for key, (src, mode) in sources.items():
            dst = targets[key]
            rc = install_file(src, dst, mode, needs_root)
            if rc != 0:
                return rc

        warn_if_user_shadows(prefix, spec.app_id)
        if set_default and spec.alias == "viewer":
            set_default_mime_handler(spec.app_id, spec.mime_types)

        print(f"Installed [{spec.alias}] (Prod: {spec.app_id}) -> {prefix}:")
        for key in sources:
            print(f"  {key:28} -> {targets[key]}")

    refresh_desktop_caches(prefix, needs_root)
    return 0


def cmd_install_dev(
    specs: list[AppSpec],
    prefix: pathlib.Path,
    *,
    release: bool,
    copy_bins: bool,
    with_headless: bool,
    skip_build: bool,
    full_icons: bool = False,
) -> int:
    if not skip_build:
        rc = build_apps(specs, release=release, role="gui", with_headless=with_headless)
        if rc != 0:
            return rc

    needs_root = not is_writable_prefix(prefix)
    stage = ROOT / "target" / "install-stage" / "dev"
    stage.mkdir(parents=True, exist_ok=True)
    build_dir = ROOT / "target" / ("release" if release else "debug")
    bindir = prefix / "bin"

    for spec in specs:
        dev_id = f"{spec.app_id}.Dev"
        targets = dev_targets(spec, prefix, with_headless)
        bins = [spec.bin_gui, spec.bin_cli] + ([spec.bin_headless] if with_headless else [])
        for bname in bins:
            if not (build_dir / bname).is_file():
                print(f"error: missing built binary {build_dir / bname}", file=sys.stderr)
                return 1

        desktop_tpl = PACKAGING_LINUX / f"{dev_id}.desktop.in"
        staged_desktop = stage / f"{dev_id}.desktop"
        staged_desktop.write_text(
            render_desktop(desktop_tpl, bindir, spec.mime_types),
            encoding="utf-8",
        )
        if validate_desktop_file(staged_desktop) != 0:
            return 1

        sources: dict[str, tuple[pathlib.Path, str]] = {
            "desktop": (staged_desktop, "644"),
        }

        for bname in bins:
            built_bin = build_dir / bname
            if copy_bins:
                libexec_dst = prefix / "libexec" / f"{spec.slug}-dev" / bname
                targets[f"{bname}-libexec"] = libexec_dst
                sources[f"{bname}-libexec"] = (built_bin, "755")
                exec_target = libexec_dst
            else:
                exec_target = built_bin

            wrapper = stage / f"{bname}-dev.sh"
            wrapper.write_text(
                "#!/bin/sh\n"
                f"# Isolated side-by-side Dev wrapper for {spec.display_name}\n"
                f'export {spec.env_prefix}_PROFILE="${{{spec.env_prefix}_PROFILE:-dev}}"\n'
                f'exec "{exec_target}" "$@"\n',
                encoding="utf-8",
            )
            sources[f"{bname}-dev"] = (wrapper, "755")

        svg_src = PACKAGING_LINUX / f"{dev_id}.svg"
        if svg_src.is_file():
            sources["icon_svg"] = (svg_src, "644")
            if full_icons:
                for edge in ICON_SIZES:
                    png_stage = stage / "icons" / spec.alias / f"{edge}x{edge}" / f"{dev_id}.png"
                    if rasterise_svg(svg_src, edge, png_stage):
                        sources[f"icon_{edge}"] = (png_stage, "644")

        for key, (src, mode) in sources.items():
            dst = targets[key]
            rc = install_file(src, dst, mode, needs_root)
            if rc != 0:
                return rc

        mode_desc = "copied to libexec" if copy_bins else f"linked to {build_dir}"
        print(f"Installed [{spec.alias}] (Dev side-by-side: {dev_id}, {mode_desc}) -> {prefix}:")
        for key in sources:
            print(f"  {key:32} -> {targets[key]}")

    refresh_desktop_caches(prefix, needs_root, refresh_icon_cache=full_icons)
    return 0


def cmd_uninstall(specs: list[AppSpec], prefix: pathlib.Path, *, dev: bool) -> int:
    needs_root = not is_writable_prefix(prefix)
    removed = 0
    for spec in specs:
        targets = (
            dev_targets(spec, prefix, with_headless=True)
            if dev
            else prod_targets(spec, prefix, with_headless=True)
        )
        if dev:
            libexec_dir = prefix / "libexec" / f"{spec.slug}-dev"
            for bname in (spec.bin_gui, spec.bin_cli, spec.bin_headless):
                targets[f"{bname}-libexec"] = libexec_dir / bname

        for key, dst in targets.items():
            if dst.exists() or dst.is_symlink():
                res = run(maybe_privileged(["rm", "-f", str(dst)], needs_root))
                if res.returncode != 0:
                    return res.returncode
                print(f"  removed [{spec.alias}] {key:24} {dst}")
                removed += 1

        if dev:
            libexec_dir = prefix / "libexec" / f"{spec.slug}-dev"
            if libexec_dir.is_dir() and not any(libexec_dir.iterdir()):
                run(maybe_privileged(["rmdir", str(libexec_dir)], needs_root))

    if removed == 0:
        channel = "dev" if dev else "prod"
        print(f"uninstall ({channel}): nothing found under {prefix}")
        return 0

    refresh_desktop_caches(prefix, needs_root)
    print("Uninstall complete (per-app user config.json and ui_state.json preserved).")
    return 0


def cmd_list() -> int:
    cfg_home = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", pathlib.Path.home() / ".config"))
    rows = []
    for spec in APP_SPECS.values():
        rows.append(
            {
                "app": spec.alias,
                "implemented": spec.is_implemented,
                "packages": {
                    "gui": spec.pkg_gui,
                    "cli": spec.pkg_cli,
                    "headless": spec.pkg_headless,
                },
                "binaries": {
                    "prod": [spec.bin_gui, spec.bin_cli, spec.bin_headless],
                    "dev": [
                        f"{spec.bin_gui}-dev",
                        f"{spec.bin_cli}-dev",
                        f"{spec.bin_headless}-dev",
                    ],
                },
                "mime_type_count": len([m for m in spec.mime_types.split(";") if m]),
                "config_files": {
                    "prod": str(cfg_home / spec.slug / "config.json"),
                    "dev": str(cfg_home / f"{spec.slug}-dev" / "config.json"),
                },
            }
        )
    print(json.dumps(rows, indent=2))
    return 0


def resolve_prefix(explicit: pathlib.Path | None, user: bool, default_user: bool = False) -> pathlib.Path:
    if explicit is not None:
        return explicit.expanduser().resolve()
    if user or default_user:
        return (pathlib.Path.home() / ".local").resolve()
    return pathlib.Path(os.environ.get("PREFIX", "/usr/local")).resolve()


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Per-app build, install (Prod), and side-by-side install-dev manager."
    )
    sub = parser.add_subparsers(dest="action", required=True)

    sub.add_parser("list", help="List workspace apps, selective packages, and config paths")

    p_build = sub.add_parser("build", help="Build a single app (or 'all') selectively")
    p_build.add_argument("app", nargs="?", default="viewer", help="viewer | manager | editor | all")
    p_build.add_argument("--release", action="store_true", help="Build optimized release binaries")
    p_build.add_argument(
        "--role",
        choices=("gui", "headless", "cli", "full"),
        default="gui",
        help="Target subset to compile (default: gui = gui + cli)",
    )
    p_build.add_argument("--with-headless", action="store_true", help="Also build headless binary")

    p_inst = sub.add_parser("install", help="Build --release and install Prod channel for <app>")
    p_inst.add_argument("app", nargs="?", default="viewer", help="viewer | manager | editor | all")
    p_inst.add_argument("--prefix", type=pathlib.Path, default=None)
    p_inst.add_argument("--user", action="store_true", help="Install into ~/.local (no root)")
    p_inst.add_argument("--with-headless", action="store_true")
    p_inst.add_argument("--skip-build", action="store_true")
    p_inst.add_argument(
        "--set-default",
        action="store_true",
        help="Set Viewer as default xdg-mime handler for supported image types",
    )

    p_dev = sub.add_parser(
        "install-dev",
        help="Install isolated side-by-side Dev channel (-dev) into ~/.local by default",
    )
    p_dev.add_argument("app", nargs="?", default="viewer", help="viewer | manager | editor | all")
    p_dev.add_argument("--prefix", type=pathlib.Path, default=None)
    p_dev.add_argument(
        "--release",
        action="store_true",
        help="Use target/release instead of fast target/debug for dev wrapper",
    )
    mode_grp = p_dev.add_mutually_exclusive_group()
    mode_grp.add_argument(
        "--link",
        action="store_true",
        help="Point -dev wrapper directly at target/{debug,release} (default)",
    )
    mode_grp.add_argument(
        "--copy",
        action="store_true",
        help="Copy built binaries into <prefix>/libexec/<app>-dev/",
    )
    p_dev.add_argument("--with-headless", action="store_true")
    p_dev.add_argument("--skip-build", action="store_true")
    p_dev.add_argument(
        "--full-icons",
        action="store_true",
        help="Also rasterize 7 PNG icon sizes + rebuild gtk-update-icon-cache (skipped by default for speed)",
    )

    for uname in ("uninstall", "uninstall-dev"):
        pu = sub.add_parser(uname, help=f"Remove {uname} artifacts for <app> (preserves config)")
        pu.add_argument("app", nargs="?", default="viewer", help="viewer | manager | editor | all")
        pu.add_argument("--prefix", type=pathlib.Path, default=None)
        pu.add_argument("--user", action="store_true", help="Target ~/.local")

    args = parser.parse_args()
    if args.action == "list":
        return cmd_list()

    specs = resolve_selected_apps(args.app)
    if args.action == "build":
        return build_apps(
            specs,
            release=args.release,
            role=args.role,
            with_headless=args.with_headless,
        )
    if args.action == "install":
        prefix = resolve_prefix(args.prefix, args.user, default_user=False)
        return cmd_install_prod(
            specs,
            prefix,
            with_headless=args.with_headless,
            skip_build=args.skip_build,
            set_default=args.set_default,
        )
    if args.action == "install-dev":
        prefix = resolve_prefix(args.prefix, user=False, default_user=True)
        return cmd_install_dev(
            specs,
            prefix,
            release=args.release,
            copy_bins=args.copy,
            with_headless=args.with_headless,
            skip_build=args.skip_build,
            full_icons=args.full_icons,
        )
    if args.action == "uninstall":
        prefix = resolve_prefix(args.prefix, args.user, default_user=False)
        return cmd_uninstall(specs, prefix, dev=False)
    if args.action == "uninstall-dev":
        prefix = resolve_prefix(args.prefix, args.user, default_user=True)
        return cmd_uninstall(specs, prefix, dev=True)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
