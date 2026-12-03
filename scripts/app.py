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
import re
import shutil
import subprocess
import sys
import tomllib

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
EDITOR_MIME_LIST: tuple[str, ...] = ("image/openraster",) + VIEWER_MIME_LIST
EDITOR_MIMES = ";".join(EDITOR_MIME_LIST) + ";"

APP_SPECS: dict[str, AppSpec] = {
    "viewer": AppSpec(
        alias="viewer",
        slug="photon-image-viewer",
        display_name="Photon Viewer",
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
        display_name="Photon Manager",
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
        display_name="Photon Editor",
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


def _read_toml(path: pathlib.Path) -> dict:
    with path.open("rb") as fh:
        return tomllib.load(fh)


def discover_apps() -> dict[str, AppSpec]:
    specs = dict(APP_SPECS)
    apps_root = ROOT / "crates" / "apps"
    if not apps_root.is_dir():
        return specs
    known_dirs = {s.crate_dir.resolve() for s in specs.values()}
    for child in sorted(apps_root.iterdir()):
        if not child.is_dir() or child.resolve() in known_dirs:
            continue
        gui_toml = child / "gui" / "Cargo.toml"
        cli_toml = child / "cli" / "Cargo.toml"
        hl_toml = child / "headless" / "Cargo.toml"
        if not (gui_toml.is_file() and cli_toml.is_file() and hl_toml.is_file()):
            continue
        gui_data = _read_toml(gui_toml)
        cli_data = _read_toml(cli_toml)
        hl_data = _read_toml(hl_toml)
        alias = child.name
        pkg_gui = gui_data["package"]["name"]
        pkg_cli = cli_data["package"]["name"]
        pkg_hl = hl_data["package"]["name"]
        bin_gui = gui_data.get("bin", [{}])[0].get("name", f"photon-{alias}")
        bin_cli = cli_data.get("bin", [{}])[0].get("name", f"photon-{alias}ctl")
        bin_hl = hl_data.get("bin", [{}])[0].get("name", f"photon-{alias}-headless")
        camel = "".join(part.title() for part in alias.split("-"))
        specs[alias] = AppSpec(
            alias=alias,
            slug=f"photon-{alias}",
            display_name=f"Photon {alias.replace('-', ' ').title()}",
            app_id=f"io.github.tienv2i.Photon.{camel}",
            env_prefix=f"PHOTON_{alias.replace('-', '_').upper()}",
            crate_dir=child,
            pkg_gui=pkg_gui,
            pkg_cli=pkg_cli,
            pkg_headless=pkg_hl,
            bin_gui=bin_gui,
            bin_cli=bin_cli,
            bin_headless=bin_hl,
            mime_types="",
        )
    return specs


def resolve_selected_apps(target: str) -> list[AppSpec]:
    specs = discover_apps()
    key = target.strip().lower()
    if key == "all":
        active = [spec for spec in specs.values() if spec.is_implemented]
        if not active:
            raise SystemExit("error: no implemented apps found under crates/apps/")
        return active
    if key not in specs:
        valid = ", ".join([*specs.keys(), "all"])
        raise SystemExit(f"error: unknown app '{target}' (expected: {valid})")
    spec = specs[key]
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
    if role in ("gui", "full", "cli"):
        cmd.extend(["-p", "fw-mcp"])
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

    # Also install unified L1 MCP gateway (`photon-mcp`) when built
    mcp_src = rel_dir / "photon-mcp"
    if mcp_src.is_file():
        mcp_dst = bindir / "photon-mcp"
        rc = install_file(mcp_src, mcp_dst, "755", needs_root)
        if rc != 0:
            return rc
        print(f"Installed [mcp] (Unified Code Mode Gateway) -> {mcp_dst}")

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

    # Also install side-by-side Dev wrapper for unified L1 MCP gateway (`photon-mcp-dev`)
    mcp_built = build_dir / "photon-mcp"
    if mcp_built.is_file():
        if copy_bins:
            mcp_exec = prefix / "libexec" / "photon-mcp-dev" / "photon-mcp"
            rc = install_file(mcp_built, mcp_exec, "755", needs_root)
            if rc != 0:
                return rc
        else:
            mcp_exec = mcp_built
        mcp_wrapper = stage / "photon-mcp-dev.sh"
        mcp_wrapper.write_text(
            "#!/bin/sh\n"
            "# Isolated side-by-side Dev wrapper for Photon Unified Code Mode MCP Gateway\n"
            f'exec "{mcp_exec}" --profile "${{PHOTON_MCP_PROFILE:-dev}}" "$@"\n',
            encoding="utf-8",
        )
        mcp_dst = bindir / "photon-mcp-dev"
        rc = install_file(mcp_wrapper, mcp_dst, "755", needs_root)
        if rc != 0:
            return rc
        print(f"Installed [mcp] (Dev side-by-side) -> {mcp_dst}")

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
    for spec in discover_apps().values():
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


def cmd_test(
    specs: list[AppSpec],
    *,
    release: bool,
    role: str = "full",
    extra: list[str] | None = None,
) -> int:
    cmd = ["cargo", "test"]
    for spec in specs:
        for pkg in packages_for_role(spec, role, with_headless=False):
            cmd.extend(["-p", pkg])
        if role == "full":
            for suffix in ("protocol", "core", "host"):
                pkg_base = spec.pkg_gui.removesuffix("-gui")
                extra_pkg = f"{pkg_base}-{suffix}"
                if extra_pkg not in cmd:
                    cmd.extend(["-p", extra_pkg])
    if release:
        cmd.append("--release")
    if extra:
        cmd.extend(["--", *extra])
    print("+", " ".join(cmd))
    return run(cmd).returncode


def cmd_check(target: str) -> int:
    rc = run([sys.executable, "scripts/check_deps.py"]).returncode
    if rc != 0:
        return rc
    rc = run(["cargo", "fmt", "--all", "--", "--check"]).returncode
    if rc != 0:
        return rc
    specs = resolve_selected_apps(target)
    pkgs: list[str] = []
    for spec in specs:
        base = spec.pkg_gui.removesuffix("-gui")
        pkgs.extend(
            [
                f"{base}-protocol",
                f"{base}-core",
                f"{base}-host",
                spec.pkg_headless,
                spec.pkg_cli,
                spec.pkg_gui,
            ]
        )
    clippy_cmd = ["cargo", "clippy"]
    for pkg in pkgs:
        clippy_cmd.extend(["-p", pkg])
    clippy_cmd.extend(["--all-targets", "--", "-D", "warnings"])
    print("+", " ".join(clippy_cmd))
    rc = run(clippy_cmd).returncode
    if rc != 0:
        return rc
    return cmd_test(specs, release=False, role="full")


def _binary_for_role(spec: AppSpec, role: str) -> tuple[str, str]:
    if role == "gui":
        return spec.pkg_gui, spec.bin_gui
    if role == "headless":
        return spec.pkg_headless, spec.bin_headless
    if role == "cli":
        return spec.pkg_cli, spec.bin_cli
    raise SystemExit(f"unsupported run role '{role}' (expected: gui | headless | cli)")


def cmd_run(
    spec: AppSpec,
    *,
    role: str,
    release: bool,
    profile: str | None,
    skip_build: bool,
    extra: list[str],
) -> int:
    pkg, bname = _binary_for_role(spec, role)
    if not skip_build:
        build_cmd = ["cargo", "build", "-p", pkg]
        if release:
            build_cmd.append("--release")
        print("+", " ".join(build_cmd))
        rc = run(build_cmd).returncode
        if rc != 0:
            return rc
    profile_dir = "release" if release else "debug"
    exe = ROOT / "target" / profile_dir / bname
    env = dict(os.environ)
    if profile:
        env[f"{spec.env_prefix}_PROFILE"] = profile
    cmd = [str(exe), *extra]
    print("+", " ".join(cmd))
    return subprocess.run(cmd, cwd=ROOT, env=env, check=False).returncode


def cmd_dev(
    spec: AppSpec,
    *,
    role: str,
    install_stage: bool,
    skip_build: bool,
    extra: list[str],
) -> int:
    if install_stage:
        prefix = resolve_prefix(None, user=False, default_user=True)
        rc = cmd_install_dev(
            [spec],
            prefix,
            release=False,
            copy_bins=False,
            with_headless=(role == "headless"),
            skip_build=skip_build,
            full_icons=False,
        )
        if rc != 0:
            return rc
        if role == "gui" and not extra:
            return 0
    return cmd_run(
        spec,
        role=role,
        release=False,
        profile="dev",
        skip_build=skip_build,
        extra=extra,
    )


def _write_scaffold_file(path: pathlib.Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content.lstrip("\n"), encoding="utf-8")


def _register_app_in_cargo_toml(alias: str, prefix: str) -> None:
    cargo_toml = ROOT / "Cargo.toml"
    text = cargo_toml.read_text(encoding="utf-8")
    rel_dir = f"crates/apps/{alias}"
    member_lines = "".join(
        f'    "{rel_dir}/{role}",\n'
        for role in ("protocol", "core", "host", "headless", "cli", "gui")
    )
    if f'"{rel_dir}/protocol"' not in text:
        text = text.replace(
            "]\ndefault-members = [",
            f"{member_lines}]\ndefault-members = [",
            1,
        )
    default_lines = f'    "{rel_dir}/gui",\n    "{rel_dir}/cli",\n'
    if f'"{rel_dir}/gui"' not in text:
        text = text.replace(
            "]\n\n[workspace.package]",
            f"{default_lines}]\n\n[workspace.package]",
            1,
        )
    dep_marker = "# Direct third-party dependencies used by L3 applications"
    dep_block = (
        f"# L3: {alias} packages\n"
        f'{prefix}-protocol = {{ path = "{rel_dir}/protocol" }}\n'
        f'{prefix}-core = {{ path = "{rel_dir}/core" }}\n'
        f'{prefix}-host = {{ path = "{rel_dir}/host" }}\n\n'
    )
    if f"{prefix}-protocol =" not in text:
        text = text.replace(dep_marker, dep_block + dep_marker, 1)
    cargo_toml.write_text(text, encoding="utf-8")


def cmd_new_app(
    alias: str,
    *,
    display_name: str | None,
    app_id: str | None,
    env_prefix: str | None,
) -> int:
    if not re.fullmatch(r"[a-z][a-z0-9-]{1,30}", alias):
        raise SystemExit(
            f"error: invalid app name '{alias}' (expected lowercase kebab-case [a-z][a-z0-9-]+)"
        )
    app_dir = ROOT / "crates" / "apps" / alias
    if app_dir.exists():
        raise SystemExit(f"error: {app_dir} already exists")

    pkg_prefix = alias.replace("-", "_")
    slug = f"photon-{alias}"
    disp = display_name or f"Photon {alias.replace('-', ' ').title()}"
    aid = app_id or f"io.github.tienv2i.Photon.{''.join(w.title() for w in alias.split('-'))}"
    env_pfx = env_prefix or f"PHOTON_{pkg_prefix.upper()}"

    _write_scaffold_file(
        app_dir / "protocol/Cargo.toml",
        f"""
[package]
name = "{alias}-protocol"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
fw-protocol = {{ workspace = true }}
schemars = {{ workspace = true }}
serde = {{ workspace = true }}
serde_json = {{ workspace = true }}
""",
    )
    _write_scaffold_file(
        app_dir / "protocol/src/lib.rs",
        f"""
use fw_protocol::ProtocolCommand;
use schemars::JsonSchema;
use serde::{{Deserialize, Serialize}};

pub const APP_SLUG: &str = "{slug}";
pub const APP_ID_BASE: &str = "{aid}";
pub const APP_DISPLAY_NAME: &str = "{disp}";
pub const APP_ENV_PREFIX: &str = "{env_pfx}";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AppState {{
    pub revision: u64,
    pub status_text: String,
}}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AppCommand {{
    SetStatus {{ text: String }},
}}

impl ProtocolCommand for AppCommand {{
    fn command_name(&self) -> &str {{
        match self {{
            Self::SetStatus {{ .. }} => "set_status",
        }}
    }}
}}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "query", rename_all = "snake_case")]
pub enum AppQuery {{
    State,
    Schema,
}}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AppEvent {{
    Updated {{ revision: u64 }},
}}

pub fn protocol_schemas() -> serde_json::Value {{
    serde_json::json!({{
        "state": schemars::schema_for!(AppState),
        "command": schemars::schema_for!(AppCommand),
        "query": schemars::schema_for!(AppQuery),
        "event": schemars::schema_for!(AppEvent),
    }})
}}
""",
    )

    _write_scaffold_file(
        app_dir / "core/Cargo.toml",
        f"""
[package]
name = "{alias}-core"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
{alias}-protocol = {{ workspace = true }}
fw-protocol = {{ workspace = true }}
fw-runtime = {{ workspace = true }}
serde_json = {{ workspace = true }}
""",
    )
    _write_scaffold_file(
        app_dir / "core/src/lib.rs",
        f"""
use {pkg_prefix}_protocol::{{AppCommand, AppEvent, AppQuery, AppState, protocol_schemas}};
use fw_protocol::{{CommandResponse, Envelope, ProtocolError}};
use fw_runtime::AppCore;

#[derive(Default)]
pub struct CoreImpl {{
    state: AppState,
}}

impl AppCore for CoreImpl {{
    type State = AppState;
    type Command = AppCommand;
    type Query = AppQuery;
    type Event = AppEvent;
    type Custom = ();

    fn snapshot(&self) -> Self::State {{
        self.state.clone()
    }}

    fn revision(&self) -> u64 {{
        self.state.revision
    }}

    fn dispatch(&mut self, envelope: Envelope<Self::Command>) -> CommandResponse {{
        match envelope.command {{
            AppCommand::SetStatus {{ text }} => {{
                self.state.status_text = text;
                self.state.revision += 1;
                CommandResponse::completed(envelope.id, self.state.revision)
            }}
        }}
    }}

    fn query(&self, query: Self::Query) -> Result<serde_json::Value, ProtocolError> {{
        match query {{
            AppQuery::State => serde_json::to_value(&self.state)
                .map_err(|e| ProtocolError::new("encode_error", e.to_string())),
            AppQuery::Schema => Ok(protocol_schemas()),
        }}
    }}
}}
""",
    )

    _write_scaffold_file(
        app_dir / "host/Cargo.toml",
        f"""
[package]
name = "{alias}-host"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
{alias}-core = {{ workspace = true }}
{alias}-protocol = {{ workspace = true }}
fw-ipc = {{ workspace = true, features = ["server"] }}
fw-observe = {{ workspace = true, features = ["router", "subscriber"] }}
fw-runtime = {{ workspace = true }}
fw-shell = {{ workspace = true }}
fw-storage = {{ workspace = true }}
tokio = {{ workspace = true }}
""",
    )
    _write_scaffold_file(
        app_dir / "host/src/lib.rs",
        f"""
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use {pkg_prefix}_core::CoreImpl;
use {pkg_prefix}_protocol::{{APP_DISPLAY_NAME, APP_ENV_PREFIX, APP_ID_BASE, APP_SLUG}};
use fw_ipc::server::{{IpcServerControl, bind_socket, serve_with_control}};
use fw_observe::{{DebugRouter, DiagnosticsReport, InstanceStatusReport, MilestoneTracker}};
use fw_runtime::{{CoreHandle, CoreRuntime, RuntimeOptions}};
use fw_shell::{{InstanceRecord, InstanceRegistrationGuard, LaunchLock, acquire_launch_lock, register_instance}};
use fw_storage::{{AppBranding, AppIdentity, AppPaths, Profile}};
use tokio::sync::watch;

pub struct StartedHost {{
    pub identity: AppIdentity,
    pub paths: AppPaths,
    pub core: CoreHandle<CoreImpl>,
    pub quit_tx: watch::Sender<bool>,
    pub quit_rx: watch::Receiver<bool>,
    _lock: LaunchLock,
    _reg: InstanceRegistrationGuard,
}}

pub fn resolve_identity(
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    instance: Option<&str>,
) -> Result<(AppIdentity, AppPaths), String> {{
    let branding = AppBranding::simple(APP_SLUG, APP_ID_BASE, APP_DISPLAY_NAME, APP_ENV_PREFIX);
    let prof = Profile::resolve(profile, sandbox_dir, &branding.env_prefix)?;
    let id = AppIdentity::new(branding, prof, instance, env!("CARGO_PKG_VERSION"), 1)?;
    let paths = AppPaths::for_identity(&id);
    Ok((id, paths))
}}

pub fn start_host(
    rt: &tokio::runtime::Handle,
    identity: AppIdentity,
    paths: AppPaths,
    mode: &str,
    debug_router: DebugRouter,
) -> Result<StartedHost, String> {{
    paths.ensure_runtime_dirs().map_err(|e| e.to_string())?;
    let lock = acquire_launch_lock(&paths.socket_path, Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    let core = CoreRuntime::spawn_on(rt, CoreImpl::default(), RuntimeOptions::default());
    let milestones = Arc::new(MilestoneTracker::new());
    milestones.mark_core_ready();
    let rec = InstanceRecord::for_identity(&identity, &paths, mode);
    let reg = register_instance(&paths, &rec).map_err(|e| e.to_string())?;
    let (quit_tx, quit_rx) = watch::channel(false);
    let listener = rt
        .block_on(bind_socket(&paths.socket_path))
        .map_err(|e| e.to_string())?;
    milestones.mark_control_ready();

    let id_clone = identity.clone();
    let mode_s = mode.to_owned();
    let core_c = core.clone();
    let caps = debug_router.capabilities().clone();
    let ms = milestones.clone();
    let paths_c = paths.clone();
    let build_status = Arc::new(move || InstanceStatusReport {{
        app_id: id_clone.app_id.clone(),
        display_name: id_clone.display_name.clone(),
        profile: id_clone.profile.as_str().to_owned(),
        instance_id: id_clone.instance_id.clone(),
        mode: mode_s.clone(),
        pid: std::process::id(),
        version: id_clone.version.clone(),
        protocol_version: 1,
        boot_id: "boot-1".to_owned(),
        revision: core_c.latest_snapshot().revision,
        content_generation: 0,
        shutting_down: false,
        readiness: ms.snapshot(),
        capabilities: caps.clone(),
    }});
    let st_fn = build_status.clone();
    let ctl = IpcServerControl::<CoreImpl> {{
        core: core.clone(),
        debug_router,
        build_status,
        build_diagnostics: Arc::new(move || DiagnosticsReport {{
            status: st_fn(),
            recent_errors: Vec::new(),
            journal_path: None,
            log_dir: paths_c.log_dir.to_string_lossy().into_owned(),
            screenshot_dir: paths_c.screenshot_dir.to_string_lossy().into_owned(),
        }}),
        on_dispatch_done: None,
        export_journal: Arc::new(|| Ok(Vec::new())),
        quit_tx: quit_tx.clone(),
    }};
    rt.spawn(serve_with_control::<CoreImpl>(listener, ctl));
    Ok(StartedHost {{
        identity,
        paths,
        core,
        quit_tx,
        quit_rx,
        _lock: lock,
        _reg: reg,
    }})
}}
""",
    )

    _write_scaffold_file(
        app_dir / "headless/Cargo.toml",
        f"""
[package]
name = "{alias}-headless"
version.workspace = true
edition.workspace = true
license.workspace = true

[[bin]]
name = "{slug}-headless"
path = "src/main.rs"

[dependencies]
{alias}-host = {{ workspace = true }}
clap = {{ workspace = true }}
fw-observe = {{ workspace = true, features = ["router"] }}
tokio = {{ workspace = true }}
""",
    )
    _write_scaffold_file(
        app_dir / "headless/src/main.rs",
        f"""
use std::path::PathBuf;
use std::process::ExitCode;

use {pkg_prefix}_host::{{resolve_identity, start_host}};
use clap::Parser;
use fw_observe::DebugRouter;

#[derive(Parser)]
struct Cli {{
    #[arg(long)]
    profile: Option<String>,
    #[arg(long)]
    sandbox_dir: Option<PathBuf>,
    #[arg(long)]
    instance: Option<String>,
}}

fn main() -> ExitCode {{
    let cli = Cli::parse();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let (id, paths) = resolve_identity(cli.profile.as_deref(), cli.sandbox_dir, cli.instance.as_deref()).unwrap();
    let mut host = start_host(rt.handle(), id, paths, "headless", DebugRouter::headless()).unwrap();
    rt.block_on(async move {{
        let _ = host.quit_rx.changed().await;
    }});
    ExitCode::SUCCESS
}}
""",
    )

    _write_scaffold_file(
        app_dir / "cli/Cargo.toml",
        f"""
[package]
name = "{alias}-cli"
version.workspace = true
edition.workspace = true
license.workspace = true

[[bin]]
name = "{slug}ctl"
path = "src/main.rs"

[dependencies]
{alias}-protocol = {{ workspace = true }}
clap = {{ workspace = true }}
fw-cli = {{ workspace = true }}
fw-ipc = {{ workspace = true, features = ["client"] }}
fw-observe = {{ workspace = true }}
fw-storage = {{ workspace = true }}
serde_json = {{ workspace = true }}
tokio = {{ workspace = true }}
""",
    )
    _write_scaffold_file(
        app_dir / "cli/src/main.rs",
        f"""
use std::path::PathBuf;
use std::process::ExitCode;

use {pkg_prefix}_protocol::{{
    APP_DISPLAY_NAME, APP_ENV_PREFIX, APP_ID_BASE, APP_SLUG, AppCommand, AppEvent, AppQuery,
}};
use clap::{{Parser, Subcommand}};
use fw_cli::{{next_req_id, print_ipc_response, print_json}};
use fw_ipc::{{IpcRequest, send_once}};
use fw_observe::{{
    DebugRequest, ResizeUnit, WindowControlAction, WindowControlRequest, WindowResizeRequest,
}};
use fw_storage::{{AppBranding, AppIdentity, AppPaths, Profile}};

#[derive(Parser)]
struct Cli {{
    #[arg(long)]
    profile: Option<String>,
    #[arg(long)]
    sandbox_dir: Option<PathBuf>,
    #[arg(long)]
    instance: Option<String>,
    #[arg(long)]
    pretty: bool,
    #[command(subcommand)]
    cmd: SubCmd,
}}

#[derive(Subcommand)]
enum SubCmd {{
    Status,
    Resize {{ #[arg(long)] width: u32, #[arg(long)] height: u32 }},
    WakeUp,
    Restore,
    Quit,
}}

fn main() -> ExitCode {{
    let cli = Cli::parse();
    let branding = AppBranding::simple(APP_SLUG, APP_ID_BASE, APP_DISPLAY_NAME, APP_ENV_PREFIX);
    let prof = Profile::resolve(cli.profile.as_deref(), cli.sandbox_dir, &branding.env_prefix).unwrap();
    let id = AppIdentity::new(branding, prof, cli.instance.as_deref(), env!("CARGO_PKG_VERSION"), 1).unwrap();
    let paths = AppPaths::for_identity(&id);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let req: IpcRequest<AppCommand, AppQuery> = match cli.cmd {{
        SubCmd::Status => IpcRequest::Status,
        SubCmd::Resize {{ width, height }} => IpcRequest::Debug {{
            request: DebugRequest::ResizeWindow(WindowResizeRequest {{
                request_id: next_req_id("resize"),
                width,
                height,
                unit: ResizeUnit::Px,
                unmaximize: true,
                allow_below_min: false,
                timeout_ms: 3000,
            }}),
        }},
        SubCmd::WakeUp => IpcRequest::Debug {{
            request: DebugRequest::WindowControl(WindowControlRequest {{
                request_id: next_req_id("wake"),
                action: WindowControlAction::WakeUp,
                activation_token: None,
                timeout_ms: 3000,
            }}),
        }},
        SubCmd::Restore => IpcRequest::Debug {{
            request: DebugRequest::WindowControl(WindowControlRequest {{
                request_id: next_req_id("restore"),
                action: WindowControlAction::Restore,
                activation_token: None,
                timeout_ms: 3000,
            }}),
        }},
        SubCmd::Quit => IpcRequest::Quit,
    }};
    match rt.block_on(send_once::<AppCommand, AppQuery, AppEvent>(&paths.socket_path, &req)) {{
        Ok(resp) => {{
            let _ = print_ipc_response(&resp, cli.pretty);
            ExitCode::SUCCESS
        }}
        Err(err) => {{
            print_json(&serde_json::json!({{ "ok": false, "error": err }}), cli.pretty);
            ExitCode::FAILURE
        }}
    }}
}}
""",
    )

    _write_scaffold_file(
        app_dir / "gui/Cargo.toml",
        f"""
[package]
name = "{alias}-gui"
version.workspace = true
edition.workspace = true
license.workspace = true

[[bin]]
name = "{slug}"
path = "src/main.rs"

[dependencies]
{alias}-core = {{ workspace = true }}
{alias}-host = {{ workspace = true }}
{alias}-protocol = {{ workspace = true }}
clap = {{ workspace = true }}
comp-egui-kit = {{ workspace = true }}
comp-egui-viewport = {{ workspace = true }}
eframe = {{ workspace = true }}
egui = {{ workspace = true }}
fw-observe = {{ workspace = true, features = ["router"] }}
fw-protocol = {{ workspace = true }}
tokio = {{ workspace = true }}
""",
    )
    _write_scaffold_file(
        app_dir / "gui/src/main.rs",
        f"""
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use {pkg_prefix}_host::{{resolve_identity, start_host}};
use {pkg_prefix}_protocol::APP_DISPLAY_NAME;
use clap::Parser;
use comp_egui_kit::{{ThemeController, ThemeMode, install_builtin_noto}};
use comp_egui_viewport::{{
    WindowCommandController, WindowCommandOutcome, WindowCommandSpec, WindowControlKind,
    WindowResizeSpec, WindowResizeUnit,
}};
use eframe::egui;
use fw_observe::{{
    DebugRouter, GuiDebugCommand, GuiDebugReceiver, ResizeUnit, WindowControlAction,
    WindowGeometryReport,
}};
use fw_protocol::{{ERR_UNSUPPORTED, ProtocolError}};
use tokio::sync::oneshot;

#[derive(Parser)]
struct Cli {{
    #[arg(long)]
    profile: Option<String>,
    #[arg(long)]
    sandbox_dir: Option<PathBuf>,
    #[arg(long)]
    instance: Option<String>,
}}

struct AppUi {{
    debug_rx: GuiDebugReceiver,
    theme_ctl: ThemeController,
    window_ctl: WindowCommandController,
    pending_win: Option<(String, oneshot::Sender<Result<WindowGeometryReport, ProtocolError>>)>,
}}

impl AppUi {{
    fn drain_debug(&mut self, ctx: &egui::Context) {{
        while let Ok(cmd) = self.debug_rx.try_recv() {{
            match cmd {{
                GuiDebugCommand::ResizeWindow {{ request, reply }} => {{
                    let spec = WindowCommandSpec::Resize(WindowResizeSpec {{
                        width: request.width,
                        height: request.height,
                        unit: match request.unit {{
                            ResizeUnit::Px => WindowResizeUnit::PhysicalPx,
                            ResizeUnit::Pt => WindowResizeUnit::LogicalPt,
                        }},
                        unmaximize: request.unmaximize,
                        allow_below_min: request.allow_below_min,
                        min_inner_size_pt: [480.0, 320.0],
                        timeout: Duration::from_millis(request.timeout_ms),
                    }});
                    if let Some(WindowCommandOutcome::Failed {{ code, message }}) = self.window_ctl.enqueue(spec) {{
                        let _ = reply.send(Err(ProtocolError::new(code, message)));
                    }} else {{
                        self.pending_win = Some((request.request_id, reply));
                        ctx.request_repaint();
                    }}
                }}
                GuiDebugCommand::WindowControl {{ request, reply }} => {{
                    let spec = WindowCommandSpec::Control {{
                        kind: match request.action {{
                            WindowControlAction::WakeUp => WindowControlKind::WakeUp,
                            WindowControlAction::Restore => WindowControlKind::Restore,
                            WindowControlAction::Unmaximize => WindowControlKind::Unmaximize,
                            WindowControlAction::Maximize => WindowControlKind::Maximize,
                            WindowControlAction::Minimize => WindowControlKind::Minimize,
                        }},
                        timeout: Duration::from_millis(request.timeout_ms),
                    }};
                    if let Some(WindowCommandOutcome::Failed {{ code, message }}) = self.window_ctl.enqueue(spec) {{
                        let _ = reply.send(Err(ProtocolError::new(code, message)));
                    }} else {{
                        self.pending_win = Some((request.request_id, reply));
                        ctx.request_repaint();
                    }}
                }}
                GuiDebugCommand::CaptureScreenshot {{ reply, .. }} => {{
                    let _ = reply.send(Err(ProtocolError::new(ERR_UNSUPPORTED, "not wired in starter")));
                }}
                GuiDebugCommand::CaptureUiTree {{ reply }} => {{
                    let _ = reply.send(Err(ProtocolError::new(ERR_UNSUPPORTED, "not wired in starter")));
                }}
                GuiDebugCommand::PerformAction {{ reply, .. }} => {{
                    let _ = reply.send(Err(ProtocolError::new(ERR_UNSUPPORTED, "not wired in starter")));
                }}
            }}
        }}
    }}
}}

impl eframe::App for AppUi {{
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {{
        let ctx = ui.ctx().clone();
        self.theme_ctl.sync(&ctx, ThemeMode::Dark, 1.0, &egui::FontFamily::Proportional);
        self.drain_debug(&ctx);
        if let Some(outcome) = self.window_ctl.step(&ctx)
            && let Some((request_id, reply)) = self.pending_win.take()
        {{
            match outcome {{
                WindowCommandOutcome::Completed(s) => {{
                    let _ = reply.send(Ok(WindowGeometryReport {{
                        request_id,
                        window_id: "root".to_owned(),
                        width_px: s.width_px,
                        height_px: s.height_px,
                        width_pt: s.width_pt,
                        height_pt: s.height_pt,
                        pixels_per_point: s.pixels_per_point,
                        visible: s.visible,
                        minimized: s.minimized,
                        maximized: s.maximized,
                        fullscreen: s.fullscreen,
                        focused: s.focused,
                        elapsed_ms: s.elapsed_ms,
                    }}));
                }}
                WindowCommandOutcome::Failed {{ code, message }} => {{
                    let _ = reply.send(Err(ProtocolError::new(code, message)));
                }}
            }}
        }}
        egui::CentralPanel::default().show(ui, |ui| {{
            ui.heading(APP_DISPLAY_NAME);
        }});
    }}
}}

fn main() -> ExitCode {{
    let cli = Cli::parse();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let (id, paths) = resolve_identity(cli.profile.as_deref(), cli.sandbox_dir, cli.instance.as_deref()).unwrap();
    let (router, rx) = DebugRouter::with_gui_channel(16, None);
    let _host = start_host(rt.handle(), id, paths, "gui", router).unwrap();
    let opts = eframe::NativeOptions {{
        viewport: egui::ViewportBuilder::default().with_inner_size([960.0, 640.0]),
        ..Default::default()
    }};
    let _ = eframe::run_native(
        APP_DISPLAY_NAME,
        opts,
        Box::new(|cc| {{
            install_builtin_noto(&cc.egui_ctx);
            Ok(Box::new(AppUi {{
                debug_rx: rx,
                theme_ctl: ThemeController::default(),
                window_ctl: WindowCommandController::new(),
                pending_win: None,
            }}))
        }}),
    );
    ExitCode::SUCCESS
}}
""",
    )

    _register_app_in_cargo_toml(alias, alias)
    print(f"Created 6-crate L3 app '{alias}' ({slug}) at {app_dir} and registered in Cargo.toml")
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

    p_test = sub.add_parser("test", help="Run cargo test selectively for <app> or 'all'")
    p_test.add_argument("app", nargs="?", default="all", help="viewer | manager | editor | all | <custom>")
    p_test.add_argument("--release", action="store_true")
    p_test.add_argument("--role", choices=("gui", "headless", "cli", "full"), default="full")

    p_check = sub.add_parser("check", help="Run dependency gate + fmt + clippy + tests for <app> or 'all'")
    p_check.add_argument("app", nargs="?", default="all", help="viewer | manager | editor | all | <custom>")

    p_run = sub.add_parser("run", help="Build (unless --skip-build) and run an app binary")
    p_run.add_argument("app", nargs="?", default="viewer", help="viewer | manager | editor | <custom>")
    p_run.add_argument("--role", choices=("gui", "headless", "cli"), default="gui")
    p_run.add_argument("--release", action="store_true")
    p_run.add_argument("--profile", default=None, help="Override <ENV_PREFIX>_PROFILE (dev|prod|sandbox)")
    p_run.add_argument("--skip-build", action="store_true")

    p_dev = sub.add_parser("dev", help="Fast dev workflow: build debug (+ optional install-dev) and run in dev profile")
    p_dev.add_argument("app", nargs="?", default="viewer", help="viewer | manager | editor | <custom>")
    p_dev.add_argument("--role", choices=("gui", "headless", "cli"), default="gui")
    p_dev.add_argument("--install", action="store_true", help="Stage -dev wrapper into ~/.local before running")
    p_dev.add_argument("--skip-build", action="store_true")

    p_new = sub.add_parser("new", help="Scaffold a new 6-crate L3 app under crates/apps/<name>")
    p_new.add_argument("name", help="App kebab-case name (e.g. batch-worker)")
    p_new.add_argument("--display-name", default=None)
    p_new.add_argument("--app-id", default=None)
    p_new.add_argument("--env-prefix", default=None)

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

    raw_argv = sys.argv[1:]
    if "--" in raw_argv:
        idx = raw_argv.index("--")
        cli_argv, trailing = raw_argv[:idx], raw_argv[idx + 1 :]
    else:
        cli_argv, trailing = raw_argv, []

    args = parser.parse_args(cli_argv)
    if args.action == "list":
        return cmd_list()
    if args.action == "new":
        return cmd_new_app(
            args.name,
            display_name=args.display_name,
            app_id=args.app_id,
            env_prefix=args.env_prefix,
        )
    if args.action == "check":
        return cmd_check(args.app)

    specs = resolve_selected_apps(args.app)
    if args.action == "build":
        return build_apps(
            specs,
            release=args.release,
            role=args.role,
            with_headless=args.with_headless,
        )
    if args.action == "test":
        return cmd_test(specs, release=args.release, role=args.role, extra=trailing)
    if args.action == "run":
        if len(specs) != 1:
            raise SystemExit("error: 'run' requires a single app (not 'all')")
        return cmd_run(
            specs[0],
            role=args.role,
            release=args.release,
            profile=args.profile,
            skip_build=args.skip_build,
            extra=trailing,
        )
    if args.action == "dev":
        if len(specs) != 1:
            raise SystemExit("error: 'dev' requires a single app (not 'all')")
        return cmd_dev(
            specs[0],
            role=args.role,
            install_stage=args.install,
            skip_build=args.skip_build,
            extra=trailing,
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
