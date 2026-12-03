#!/usr/bin/env python3
"""Automated Cargo dependency graph gate checker for Photon Image Suite (L3 apps)."""

import json
import subprocess
import sys

FORBIDDEN_GUI_CRATES = {
    "egui",
    "eframe",
    "epaint",
    "egui-winit",
    "egui_glow",
    "egui-wgpu",
    "egui_system_font_provider",
    "fontique",
    "rfd",
    "comp-egui-kit",
    "comp-egui-viewport",
    "winit",
    "glow",
    "glutin",
    "glutin-winit",
    "wgpu",
    "iced",
    "iced_core",
    "wayland-client",
    "x11rb",
    "x11-dl",
}

FORBIDDEN_IMAGE_CRATES = {
    "image",
    "png",
    "comp-image",
    "jxl-oxide",
    "resvg",
    "usvg",
    "psd",
}


def cargo_metadata() -> dict:
    out = subprocess.check_output(["cargo", "metadata", "--format-version", "1"], text=True)
    return json.loads(out)


def cargo_tree_packages(pkg: str, edges: str = "normal,build") -> set[str]:
    cmd = [
        "cargo",
        "tree",
        "-p",
        pkg,
        "-e",
        edges,
        "--prefix",
        "none",
        "--format",
        "{p}",
    ]
    out = subprocess.check_output(cmd, text=True)
    names = set()
    for line in out.splitlines():
        line = line.strip()
        if not line:
            continue
        names.add(line.split(" ")[0])
    return names


def main() -> int:
    meta = cargo_metadata()
    ws_ids = set(meta["workspace_members"])
    ws_pkgs = {p["id"]: p for p in meta["packages"] if p["id"] in ws_ids}

    l3_pkgs = sorted(
        p["name"]
        for p in ws_pkgs.values()
        if "/crates/apps/" in p["manifest_path"].replace("\\", "/")
    )
    all_gui_pkgs = {p for p in l3_pkgs if p.endswith("-gui")}
    all_core_pkgs = {p for p in l3_pkgs if p.endswith("-core")}
    all_host_pkgs = {p for p in l3_pkgs if p.endswith("-host")}

    errors: list[str] = []

    # 1. L3 isolation: non-GUI protocol/core/host/headless must have ZERO GUI deps
    for non_gui_app_pkg in l3_pkgs:
        if non_gui_app_pkg.endswith(("-protocol", "-core", "-host", "-headless")):
            closure = cargo_tree_packages(non_gui_app_pkg, "normal,build") - {non_gui_app_pkg}
            bad_gui = closure & (FORBIDDEN_GUI_CRATES | {"comp-egui-viewport"} | all_gui_pkgs)
            if bad_gui:
                errors.append(
                    f"[L3 non-GUI] {non_gui_app_pkg} pulls GUI crates: {sorted(bad_gui)}"
                )

    # 2. L3 lightweight CLIs must have ZERO GUI, ZERO image decoder, ZERO AppCore runtime
    for cli_pkg in l3_pkgs:
        if cli_pkg.endswith("-cli"):
            cli_closure = cargo_tree_packages(cli_pkg, "normal,build") - {cli_pkg}
            bad_cli = cli_closure & (
                FORBIDDEN_GUI_CRATES
                | FORBIDDEN_IMAGE_CRATES
                | {"fw-runtime", "comp-egui-viewport", "rhai"}
                | all_core_pkgs
                | all_host_pkgs
                | all_gui_pkgs
            )
            if bad_cli:
                errors.append(
                    f"[L3 CLI] {cli_pkg} pulls forbidden GUI/decoder/actor/rhai deps: {sorted(bad_cli)}"
                )

    # 3. L1 unified MCP gateway (`fw-mcp`) must have ZERO GUI, ZERO image decoder, ZERO L2/L3 deps
    if any(p["name"] == "fw-mcp" for p in ws_pkgs.values()):
        mcp_closure = cargo_tree_packages("fw-mcp", "normal,build") - {"fw-mcp"}
        bad_mcp = mcp_closure & (
            FORBIDDEN_GUI_CRATES
            | FORBIDDEN_IMAGE_CRATES
            | {"fw-runtime", "comp-egui-viewport", "comp-egui-kit", "comp-dir-scan", "comp-open"}
            | set(l3_pkgs)
        )
        if bad_mcp:
            errors.append(
                f"[L1 MCP] fw-mcp pulls forbidden GUI/decoder/L2/L3 deps: {sorted(bad_mcp)}"
            )

    print("=== Photon Image Suite Dependency Gate Summary ===")
    print(f"L3 app crates ({len(l3_pkgs)}): {', '.join(l3_pkgs)}")

    if errors:
        print("\nDEPENDENCY GATE FAILED:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print("ALL L3 DEPENDENCY GATES PASSED.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
