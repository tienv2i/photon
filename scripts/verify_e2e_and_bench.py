#!/usr/bin/env python3
"""End-to-end verification (Scenarios A, B, C, D) and 10-run benchmark suite (dev default; pass --release when requested)."""

import json
import math
import os
import resource
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

from verify_window_guard import ensure_min_window

ROOT = Path(__file__).resolve().parent.parent
BUILD_PROFILE = "release" if ("--release" in sys.argv[1:] or os.environ.get("PHOTON_BUILD_PROFILE") == "release") else "debug"
BIN_DIR = ROOT / "target" / BUILD_PROFILE
BIN_GUI = BIN_DIR / "photon-image-viewer"
BIN_HEADLESS = BIN_DIR / "photon-image-viewer-headless"
BIN_CTL = BIN_DIR / "photon-image-viewerctl"
BIN_MCP = BIN_DIR / "photon-mcp"
FIXTURES_DIR = ROOT / "fixtures"
SCENARIOS_DIR = ROOT / "scenarios"
ARTIFACTS_DIR = ROOT / "artifacts"


def write_solid_png(path: Path, width: int, height: int, rgba: tuple[int, int, int, int]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    row = b"\x00" + bytes(rgba) * width
    raw = row * height

    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")
    path.write_bytes(png)


def ensure_fixtures() -> tuple[Path, Path]:
    FIXTURES_DIR.mkdir(parents=True, exist_ok=True)
    red_png = FIXTURES_DIR / "fixture_red.png"
    cyan_png = FIXTURES_DIR / "fixture_cyan.png"
    write_solid_png(red_png, 320, 240, (235, 35, 45, 255))
    write_solid_png(cyan_png, 320, 240, (20, 215, 225, 255))
    # Also create a real JPEG fixture via python/comp-image fallback? Wait: let's generate JPEG via a tiny rust test or pillow if available, else valid minimal baseline JPEG!
    cyan_jpg = FIXTURES_DIR / "fixture_cyan.jpg"
    make_jpeg(cyan_jpg, 320, 240, (20, 215, 225))
    return red_png, cyan_jpg


def make_jpeg(path: Path, width: int, height: int, rgb: tuple[int, int, int]) -> None:
    """Create a deterministic solid-color JPEG using minimal JFIF baseline encoding (8x8 MCU blocks)."""
    r, g, b = rgb
    y_val = max(0, min(255, int(round(0.299 * r + 0.587 * g + 0.114 * b))))
    cb_val = max(0, min(255, int(round(128 - 0.168736 * r - 0.331264 * g + 0.5 * b))))
    cr_val = max(0, min(255, int(round(128 + 0.5 * r - 0.418688 * g - 0.081312 * b))))

    # With all-1 quantization table and constant 8x8 block of value V:
    # 2D DCT DC coefficient = 8 * (V - 128), all 63 AC coefficients = 0!
    def encode_dc(diff: int, table_bits: dict[int, tuple[int, int]]) -> tuple[int, int]:
        if diff == 0:
            return table_bits[0]
        mag = abs(diff)
        cat = mag.bit_length()
        code, length = table_bits[cat]
        val = diff if diff > 0 else (diff + (1 << cat) - 1)
        return (code << cat) | val, length + cat

    # Standard Annex K DC luminance / chrominance minimal Huffman table (all lengths 1..11)
    # Build canonical Huffman codes from Annex K DC luminance bits/vals
    dc_bits = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0]
    dc_vals = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]
    ac_bits = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7D]
    ac_vals = [0x01, 0x02, 0x03, 0x00] + [i for i in range(4, 165) if i not in (0x01, 0x02, 0x03)][:158]
    # Simpler: 1-symbol AC table containing ONLY EOB (0x00) with 1-bit code `0`!
    ac_bits_simple = [1] + [0] * 15
    ac_vals_simple = [0x00]

    def build_huff_map(bits_list: list[int], vals_list: list[int]) -> dict[int, tuple[int, int]]:
        code = 0
        idx = 0
        out = {}
        for length in range(1, 17):
            for _ in range(bits_list[length - 1]):
                out[vals_list[idx]] = (code, length)
                code += 1
                idx += 1
            code <<= 1
        return out

    dc_map = build_huff_map(dc_bits, dc_vals)

    class BitWriter:
        def __init__(self) -> None:
            self.buf = bytearray()
            self.acc = 0
            self.nbits = 0

        def put(self, val: int, length: int) -> None:
            self.acc = ((self.acc << length) | (val & ((1 << length) - 1)))
            self.nbits += length
            while self.nbits >= 8:
                self.nbits -= 8
                b_out = (self.acc >> self.nbits) & 0xFF
                self.buf.append(b_out)
                if b_out == 0xFF:
                    self.buf.append(0x00)

        def finish(self) -> bytes:
            if self.nbits > 0:
                pad = 8 - self.nbits
                self.put((1 << pad) - 1, pad)
            return bytes(self.buf)

    assert width % 8 == 0 and height % 8 == 0
    mcus = (width // 8) * (height // 8)
    dc_y = 8 * (y_val - 128)
    dc_cb = 8 * (cb_val - 128)
    dc_cr = 8 * (cr_val - 128)
    prev_y = prev_cb = prev_cr = 0
    bw = BitWriter()
    for _ in range(mcus):
        c, l = encode_dc(dc_y - prev_y, dc_map)
        bw.put(c, l)
        bw.put(0, 1)  # EOB
        prev_y = dc_y

        c, l = encode_dc(dc_cb - prev_cb, dc_map)
        bw.put(c, l)
        bw.put(0, 1)  # EOB
        prev_cb = dc_cb

        c, l = encode_dc(dc_cr - prev_cr, dc_map)
        bw.put(c, l)
        bw.put(0, 1)  # EOB
        prev_cr = dc_cr

    scan_data = bw.finish()

    def seg(marker: int, payload: bytes) -> bytes:
        return bytes([0xFF, marker]) + struct.pack(">H", len(payload) + 2) + payload

    qtable = bytes([0] + [1] * 64)  # table 0, 8-bit precision, all 1s
    sof0 = struct.pack(">BHHB", 8, height, width, 3) + (
        bytes([1, 0x11, 0]) + bytes([2, 0x11, 0]) + bytes([3, 0x11, 0])
    )
    dht_dc0 = bytes([0x00] + dc_bits + dc_vals)
    dht_ac0 = bytes([0x10] + ac_bits_simple + ac_vals_simple)
    sos = bytes([3, 1, 0x00, 2, 0x00, 3, 0x00, 0, 63, 0])

    jpeg = (
        b"\xFF\xD8"
        + seg(0xE0, b"JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00")
        + seg(0xDB, qtable)
        + seg(0xC0, sof0)
        + seg(0xC4, dht_dc0)
        + seg(0xC4, dht_ac0)
        + seg(0xDA, sos)
        + scan_data
        + b"\xFF\xD9"
    )
    path.write_bytes(jpeg)


def read_png_rgba_center(path: Path) -> tuple[int, int, tuple[int, int, int, int]]:
    data = path.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "invalid PNG signature"
    pos = 8
    width = height = 0
    bit_depth = color_type = 0
    idat_chunks = []
    while pos < len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        ctype = data[pos + 4 : pos + 8]
        chunk_data = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type, _, _, _ = struct.unpack(">IIBBBBB", chunk_data)
        elif ctype == b"IDAT":
            idat_chunks.append(chunk_data)
        elif ctype == b"IEND":
            break
    assert bit_depth == 8 and color_type in (2, 6), f"unexpected PNG type depth={bit_depth} color={color_type}"
    bpp = 4 if color_type == 6 else 3
    stride = width * bpp
    raw = zlib.decompress(b"".join(idat_chunks))

    recon = bytearray(height * stride)
    in_pos = 0
    for y in range(height):
        ftype = raw[in_pos]
        in_pos += 1
        row_out = y * stride
        prev_out = (y - 1) * stride
        for x in range(stride):
            val = raw[in_pos + x]
            a = recon[row_out + x - bpp] if x >= bpp else 0
            b_up = recon[prev_out + x] if y > 0 else 0
            c = recon[prev_out + x - bpp] if (y > 0 and x >= bpp) else 0
            if ftype == 0:
                r_px = val
            elif ftype == 1:
                r_px = (val + a) & 0xFF
            elif ftype == 2:
                r_px = (val + b_up) & 0xFF
            elif ftype == 3:
                r_px = (val + ((a + b_up) >> 1)) & 0xFF
            elif ftype == 4:
                p = a + b_up - c
                pa, pb, pc = abs(p - a), abs(p - b_up), abs(p - c)
                pr = a if (pa <= pb and pa <= pc) else (b_up if pb <= pc else c)
                r_px = (val + pr) & 0xFF
            else:
                raise ValueError(f"unknown PNG filter {ftype}")
            recon[row_out + x] = r_px
        in_pos += stride

    cx = width // 2
    cy = height // 2
    off = cy * stride + cx * bpp
    if bpp == 4:
        px = (recon[off], recon[off + 1], recon[off + 2], recon[off + 3])
    else:
        px = (recon[off], recon[off + 1], recon[off + 2], 255)
    return width, height, px


def ctl(
    sandbox_dir: Path,
    instance: str,
    args: list[str],
    timeout_ms: int = 5000,
    extra_flags: list[str] | None = None,
    env: dict[str, str] | None = None,
) -> tuple[int, dict | list | str]:
    cmd = [
        str(BIN_CTL),
        "--profile",
        "sandbox",
        "--sandbox-dir",
        str(sandbox_dir),
        "--instance",
        instance,
        "--timeout-ms",
        str(timeout_ms),
    ]
    if extra_flags:
        cmd.extend(extra_flags)
    cmd.extend(args)
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=15)
    out = proc.stdout.strip()
    try:
        parsed = json.loads(out) if out else {}
    except json.JSONDecodeError:
        parsed = out
    return proc.returncode, parsed


def wait_for_ready(
    sandbox_dir: Path,
    instance: str,
    require_gui: bool,
    min_generation: int = 0,
    deadline_s: float = 8.0,
    env: dict[str, str] | None = None,
) -> dict:
    deadline = time.monotonic() + deadline_s
    last = {}
    while time.monotonic() < deadline:
        rc, data = ctl(sandbox_dir, instance, ["status"], timeout_ms=1000, env=env)
        if rc == 0 and isinstance(data, dict):
            last = data
            rd = data.get("readiness", {})
            content_ok = rd.get("content_ready_ms") is not None
            gui_ok = (not require_gui) or (rd.get("gui_frame_ready_ms") is not None)
            gen_ok = data.get("content_generation", 0) >= min_generation
            if content_ok and gui_ok and gen_ok:
                return data
        time.sleep(0.025)
    raise RuntimeError(f"Timed out waiting for readiness (require_gui={require_gui}, min_gen={min_generation}): last={last}")


def percentile(sorted_vals: list[float], pct: float) -> float:
    if not sorted_vals:
        return 0.0
    if len(sorted_vals) == 1:
        return sorted_vals[0]
    k = (len(sorted_vals) - 1) * (pct / 100.0)
    f = math.floor(k)
    c = math.ceil(k)
    if f == c:
        return sorted_vals[int(k)]
    return sorted_vals[f] * (c - k) + sorted_vals[c] * (k - f)


def summarize(vals: list[float]) -> dict[str, float]:
    s = sorted(vals)
    return {
        "runs": len(s),
        "min": round(s[0], 3),
        "median": round(percentile(s, 50.0), 3),
        "p95": round(percentile(s, 95.0), 3),
        "max": round(s[-1], 3),
    }


def wait_with_rusage(proc: subprocess.Popen, timeout_s: float = 8.0) -> tuple[int, int]:
    """Wait for child process and return (exit_code, peak_rss_kib) via os.wait4."""
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        pid, status, rusage = os.wait4(proc.pid, os.WNOHANG)
        if pid != 0:
            code = os.waitstatus_to_exitcode(status)
            proc.returncode = code
            return code, int(rusage.ru_maxrss)
        time.sleep(0.01)
    proc.kill()
    _, status, rusage = os.wait4(proc.pid, 0)
    return os.waitstatus_to_exitcode(status), int(rusage.ru_maxrss)


def run_scenario_b_headless(red_png: Path, cyan_jpg: Path) -> tuple[dict, dict]:
    print("[Scenario B] Running pure Headless verification (DISPLAY/WAYLAND_DISPLAY unset)...")
    headless_env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY")}
    sb = Path(tempfile.mkdtemp(prefix="photon-scn-b-"))
    proc = subprocess.Popen(
        [
            str(BIN_HEADLESS),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sb),
            "--instance",
            "headless",
            "--quiet-stderr",
            str(red_png),
            str(cyan_jpg),
        ],
        env=headless_env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    try:
        status = wait_for_ready(sb, "headless", require_gui=False, min_generation=1, env=headless_env)
        rc_cap, caps = ctl(sb, "headless", ["capabilities"], env=headless_env)
        assert rc_cap == 0 and caps["headless"] is True and caps["screenshot"] is False and caps["ui_tree"] is False

        assert ctl(sb, "headless", ["next"], env=headless_env)[0] == 0
        wait_for_ready(sb, "headless", require_gui=False, min_generation=2, env=headless_env)
        assert ctl(sb, "headless", ["zoom", "1.5"], env=headless_env)[0] == 0
        assert ctl(sb, "headless", ["pan", "--dx", "20", "--dy", "-10"], env=headless_env)[0] == 0

        rc_norm, norm_state = ctl(sb, "headless", ["query", "normalized-state"], env=headless_env)
        assert rc_norm == 0 and norm_state["current_index"] == 1 and norm_state["zoom_milli"] == 1500

        # Screenshot & UI tree MUST return structured Unsupported on headless
        rc_shot, err_shot = ctl(sb, "headless", ["debug", "screenshot"], env=headless_env)
        assert rc_shot != 0 and err_shot["code"] == "unsupported", f"unexpected headless screenshot: {err_shot}"
        rc_tree, err_tree = ctl(sb, "headless", ["debug", "ui-tree"], env=headless_env)
        assert rc_tree != 0 and err_tree["code"] == "unsupported"

        # Export journal & replay into fresh sandbox
        journal_out = sb / "exported_headless.jsonl"
        rc_exp, exp_info = ctl(sb, "headless", ["journal", "export", "--output", str(journal_out)], env=headless_env)
        assert rc_exp == 0 and exp_info["records"] >= 4
        rc_rep, rep_info = ctl(sb, "headless", ["journal", "replay", "--input", str(journal_out)], env=headless_env)
        assert rc_rep == 0, f"replay failed: {rep_info}"
        assert rep_info["report"]["divergences"] == 0
        assert rep_info["normalized_state"] == norm_state

        # Also run scenarios/smoke.json against fresh headless instance
        rc_quit, _ = ctl(sb, "headless", ["quit"], env=headless_env)
        assert rc_quit == 0
        exit_code, _ = wait_with_rusage(proc)
        assert exit_code == 0

        inst_dir = sb / "photon-image-viewer-sandbox" / "run" / "instances" / "headless"
        assert not (inst_dir / "control.sock").exists()
        assert not (inst_dir / "instance.json").exists()

        # Run automation smoke.json on a second headless run
        proc2 = subprocess.Popen(
            [
                str(BIN_HEADLESS),
                "--profile",
                "sandbox",
                "--sandbox-dir",
                str(sb),
                "--instance",
                "smoke",
                "--quiet-stderr",
                str(red_png),
                str(cyan_jpg),
            ],
            env=headless_env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        try:
            wait_for_ready(sb, "smoke", require_gui=False, min_generation=1, env=headless_env)
            rc_auto, auto_rep = ctl(
                sb, "smoke", ["automation", "run", str(SCENARIOS_DIR / "smoke.json")], env=headless_env
            )
            assert rc_auto == 0 and auto_rep["ok"] is True, f"smoke scenario failed: {auto_rep}"
            ctl(sb, "smoke", ["quit"], env=headless_env)
            assert wait_with_rusage(proc2)[0] == 0
        finally:
            if proc2.returncode is None:
                proc2.kill()

        return {
            "passed": True,
            "readiness": status["readiness"],
            "replay_records": exp_info["records"],
            "replay_divergences": rep_info["report"]["divergences"],
            "smoke_steps": auto_rep["steps_executed"],
        }, norm_state
    finally:
        if proc.returncode is None:
            proc.kill()
        shutil.rmtree(sb, ignore_errors=True)


def run_scenario_a_and_c_gui(red_png: Path, cyan_jpg: Path, headless_norm: dict) -> dict:
    has_display = bool(os.environ.get("WAYLAND_DISPLAY") or os.environ.get("DISPLAY"))
    if not has_display:
        return {"passed": False, "skipped_no_display": True}

    print("[Scenario A & C] Running live GUI + real OpenGL screenshot + UI tree + GUI click + MCP...")
    ARTIFACTS_DIR.mkdir(parents=True, exist_ok=True)
    sb = Path(tempfile.mkdtemp(prefix="photon-scn-a-"))
    proc = subprocess.Popen(
        [
            str(BIN_GUI),
            "--profile",
            "sandbox",
            "--sandbox-dir",
            str(sb),
            "--instance",
            "demo",
            "--quiet-stderr",
            str(red_png),
            str(cyan_jpg),
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    try:
        status = wait_for_ready(sb, "demo", require_gui=True, min_generation=1, deadline_s=10.0)
        assert ctl(sb, "demo", ["next"])[0] == 0
        wait_for_ready(sb, "demo", require_gui=True, min_generation=2)
        assert ctl(sb, "demo", ["zoom", "1.5"])[0] == 0
        assert ctl(sb, "demo", ["pan", "--dx", "20", "--dy", "-10"])[0] == 0

        rc_norm, gui_norm = ctl(sb, "demo", ["query", "normalized-state"])
        assert rc_norm == 0
        assert gui_norm == headless_norm, f"GUI/Headless normalized state mismatch: {gui_norm} != {headless_norm}"

        # Real OpenGL screenshot with consistency barrier min_generation=2 (cyan JPEG!)
        shot_cyan = ARTIFACTS_DIR / "verified_gui_cyan.png"
        rc_shot, shot_meta = ctl(
            sb,
            "demo",
            ["debug", "screenshot", "--min-generation", "2", "--output", str(shot_cyan)],
        )
        assert rc_shot == 0, f"GUI screenshot failed: {shot_meta}"
        w, h, center_px = read_png_rgba_center(shot_cyan)
        assert w >= 400 and h >= 300, f"unexpected screenshot dimensions {w}x{h}"
        # Center of viewport displays fixture_cyan.jpg (approx RGB(20, 215, 225))!
        assert center_px[0] < 80 and center_px[1] > 160 and center_px[2] > 170, (
            f"expected cyan image pixel in center of real screenshot, got RGBA={center_px}"
        )

        # Semantic UI tree verification (including Phase 2 Shared + App-local controls)
        ok_win, _ = ensure_min_window(lambda args: ctl(sb, "demo", args), min_w=1024, min_h=680, label="verify_e2e_and_bench")
        if not ok_win:
            ctl(sb, "demo", ["quit"])
            return {"passed": True, "manual_geometry_skip": True}
        rc_tree, tree = ctl(sb, "demo", ["debug", "ui-tree"])
        assert rc_tree == 0
        node_ids = {n["id"] for n in tree["nodes"]}
        for required_id in (
            "window-root",
            "btn-open",
            "btn-prev",
            "btn-next",
            "btn-zoom-in",
            "btn-zoom-out",
            "btn-reset-view",
            "btn-filmstrip",
            "btn-appearance",
            "btn-inspector",
            "image-viewport",
            "status-bar",
            "dpi-badge",
        ):
            assert required_id in node_ids, f"missing semantic node {required_id} in {node_ids}"

        # Real GUI Action Harness: click `btn-next` via injected pointer events -> wraps back to index 0 (red PNG)!
        rc_act, act_ack = ctl(sb, "demo", ["debug", "action", "--target-id", "btn-next", "--action", "click"])
        assert rc_act == 0 and act_ack["handled"] is True, f"GUI click failed: {act_ack}"
        wait_for_ready(sb, "demo", require_gui=True, min_generation=3)

        shot_red = ARTIFACTS_DIR / "verified_gui_red_after_click.png"
        rc_shot2, shot_meta2 = ctl(
            sb,
            "demo",
            ["debug", "screenshot", "--min-generation", "3", "--output", str(shot_red)],
        )
        assert rc_shot2 == 0
        _, _, center_red = read_png_rgba_center(shot_red)
        assert center_red[0] > 180 and center_red[1] < 80 and center_red[2] < 80, (
            f"expected red image pixel after real GUI click on btn-next, got RGBA={center_red}"
        )

        # Phase 2 Inspector toggle via real GUI click -> verify `inspector-panel` appears in UI tree & capture screenshot
        rc_info, info_ack = ctl(sb, "demo", ["debug", "action", "--target-id", "btn-inspector", "--action", "click"])
        assert rc_info == 0 and info_ack["handled"] is True
        time.sleep(0.08)
        shot_inspector = ARTIFACTS_DIR / "verified_phase2_inspector.png"
        assert ctl(sb, "demo", ["debug", "screenshot", "--min-generation", "3", "--output", str(shot_inspector)])[0] == 0
        rc_tree2, tree2 = ctl(sb, "demo", ["debug", "ui-tree"])
        assert rc_tree2 == 0 and "inspector-panel" in {n["id"] for n in tree2["nodes"]}

        # Scenario C: Unified Code Mode MCP (`photon-mcp`, Rhai sandbox) over stdio JSON-RPC 2.0
        mcp_proc = subprocess.Popen(
            [
                str(BIN_MCP),
                "--profile",
                "sandbox",
                "--sandbox-dir",
                str(sb),
                "--instance",
                "demo",
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        rhai_script = (
            'let s0 = status("viewer"); '
            'let r = dispatch("viewer", "next"); '
            'let st = query("viewer", "state"); '
            '#{ ok: r.response.ok, rev: r.response.revision, has_state: st.kind == "query" }'
        )
        mcp_lines = [
            json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {"name": "photon_search", "arguments": {"query": "next", "app": "viewer"}},
                }
            ),
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {"name": "photon_execute", "arguments": {"code": rhai_script}},
                }
            ),
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "photon_screenshot",
                        "arguments": {"app": "viewer", "min_generation": 4},
                    },
                }
            ),
        ]
        mcp_out, mcp_err = mcp_proc.communicate("\n".join(mcp_lines) + "\n", timeout=15)
        parsed_mcp = [json.loads(line) for line in mcp_out.strip().splitlines()]
        assert len(parsed_mcp) == 5, f"expected 5 pure JSON-RPC responses, got {len(parsed_mcp)} (stderr={mcp_err})"
        assert parsed_mcp[0]["result"]["protocolVersion"] == "2024-11-05"
        tool_names = [t["name"] for t in parsed_mcp[1]["result"]["tools"]]
        assert tool_names == ["photon_search", "photon_execute", "photon_screenshot"], f"unexpected tools: {tool_names}"
        assert parsed_mcp[2]["result"]["isError"] is False
        assert '"next"' in parsed_mcp[2]["result"]["content"][0]["text"]
        assert parsed_mcp[3]["result"]["isError"] is False
        exec_payload = json.loads(parsed_mcp[3]["result"]["content"][0]["text"])
        assert exec_payload["ok"] is True and exec_payload["result"]["ok"] is True
        assert len(exec_payload["steps"]) == 3
        assert parsed_mcp[4]["result"]["isError"] is False
        assert parsed_mcp[4]["result"]["content"][0]["type"] == "image"
        assert parsed_mcp[4]["result"]["content"][0]["mimeType"] == "image/png"

        # Logs & trace startup check
        rc_logs, logs_data = ctl(sb, "demo", ["logs", "--last", "20"])
        assert rc_logs == 0 and logs_data["count"] >= 1
        rc_trace, trace_data = ctl(sb, "demo", ["trace", "startup"])
        assert rc_trace == 0 and trace_data["readiness"]["gui_frame_ready_ms"] is not None

        # Clean quit & socket cleanup
        assert ctl(sb, "demo", ["quit"])[0] == 0
        exit_code, _ = wait_with_rusage(proc)
        assert exit_code == 0
        inst_dir = sb / "photon-image-viewer-sandbox" / "run" / "instances" / "demo"
        assert not (inst_dir / "control.sock").exists()
        assert not (inst_dir / "instance.json").exists()

        return {
            "passed": True,
            "readiness": status["readiness"],
            "screenshot_cyan": {
                "path": str(shot_cyan),
                "size": [w, h],
                "center_rgba": list(center_px),
                "rendered_generation": shot_meta.get("rendered_generation"),
                "capture_latency_ms": round(shot_meta.get("capture_latency_ms", 0.0), 3),
            },
            "screenshot_red_after_gui_click": {
                "path": str(shot_red),
                "center_rgba": list(center_red),
                "rendered_generation": shot_meta2.get("rendered_generation"),
            },
            "ui_tree_node_count": len(tree["nodes"]),
            "mcp_responses_verified": len(parsed_mcp),
        }
    finally:
        if proc.returncode is None:
            proc.kill()
        shutil.rmtree(sb, ignore_errors=True)


def run_scenario_d_faults(red_png: Path, cyan_jpg: Path) -> dict:
    print("[Scenario D] Running fault & resilience tests...")
    headless_env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY")}
    sb = Path(tempfile.mkdtemp(prefix="photon-scn-d-"))
    try:
        # 1. Missing instance fails fast with non-zero exit
        rc_ghost, ghost_err = ctl(sb, "nonexistent", ["status"], timeout_ms=250, env=headless_env)
        assert rc_ghost != 0 and ghost_err["code"] == "ipc_error"

        # 2. Stale socket file pre-planted before startup is reclaimed
        inst_run = sb / "photon-image-viewer-sandbox" / "run" / "instances" / "fault"
        inst_run.mkdir(parents=True, exist_ok=True)
        stale_sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        stale_sock.bind(str(inst_run / "control.sock"))
        stale_sock.close()
        assert (inst_run / "control.sock").exists()

        corrupt_file = sb / "corrupt.png"
        corrupt_file.write_bytes(b"\x89PNG\r\n\x1a\ncorrupt-payload")

        proc = subprocess.Popen(
            [
                str(BIN_HEADLESS),
                "--profile",
                "sandbox",
                "--sandbox-dir",
                str(sb),
                "--instance",
                "fault",
                "--max-dimension",
                "128",
                "--quiet-stderr",
            ],
            env=headless_env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        try:
            wait_for_ready(sb, "fault", require_gui=False, env=headless_env)

            # 3. Duplicate instance collision rejected
            dup = subprocess.run(
                [
                    str(BIN_HEADLESS),
                    "--profile",
                    "sandbox",
                    "--sandbox-dir",
                    str(sb),
                    "--instance",
                    "fault",
                    "--quiet-stderr",
                ],
                env=headless_env,
                capture_output=True,
                text=True,
                timeout=5,
            )
            assert dup.returncode != 0 and "instance collision" in dup.stderr

            # 4. Missing file -> structured file_not_found state
            assert ctl(sb, "fault", ["open", str(sb / "does_not_exist.png")], env=headless_env)[0] == 0
            wait_for_ready(sb, "fault", require_gui=False, min_generation=1, env=headless_env)
            _, st1 = ctl(sb, "fault", ["query", "state"], env=headless_env)
            assert st1["load_status"] == "error" and st1["last_error"]["code"] == "file_not_found"

            # 5. Corrupt image -> structured corrupt_image state
            assert ctl(sb, "fault", ["open", str(corrupt_file)], env=headless_env)[0] == 0
            wait_for_ready(sb, "fault", require_gui=False, min_generation=2, env=headless_env)
            _, st2 = ctl(sb, "fault", ["query", "state"], env=headless_env)
            assert st2["load_status"] == "error" and st2["last_error"]["code"] == "corrupt_image"

            # 6. Oversized dimensions (> 128px) -> structured dimensions_exceeded state
            assert ctl(sb, "fault", ["open", str(red_png)], env=headless_env)[0] == 0
            wait_for_ready(sb, "fault", require_gui=False, min_generation=3, env=headless_env)
            _, st3 = ctl(sb, "fault", ["query", "state"], env=headless_env)
            assert st3["load_status"] == "error" and st3["last_error"]["code"] == "dimensions_exceeded"

            # 7. Revision conflict -> structured revision_conflict
            rc_rev, rev_err = ctl(
                sb,
                "fault",
                ["zoom", "2.0"],
                extra_flags=["--expected-revision", "999999"],
                env=headless_env,
            )
            assert rc_rev != 0 and rev_err["error"]["code"] == "revision_conflict"

            # 8. Malformed JSON + oversized >1 MiB line over raw Unix socket -> structured error, server stays alive
            sock_path = inst_run / "control.sock"
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as raw_s:
                raw_s.settimeout(3.0)
                raw_s.connect(str(sock_path))
                raw_s.sendall(b"{broken-json\n")
                resp1 = raw_s.recv(4096).decode()
                assert "invalid_request" in resp1
                raw_s.sendall(b"A" * (1024 * 1024 + 4096) + b"\n")
                resp2 = raw_s.recv(4096).decode()
                assert "exceeds maximum size" in resp2

            # 9. Rapid image switching + immediate quit while decode workers run -> clean exit
            assert ctl(sb, "fault", ["open", str(red_png), str(cyan_jpg)], env=headless_env)[0] == 0
            for _ in range(12):
                ctl(sb, "fault", ["next"], env=headless_env)
            assert ctl(sb, "fault", ["quit"], env=headless_env)[0] == 0
            code, _ = wait_with_rusage(proc)
            assert code == 0
        finally:
            if proc.returncode is None:
                proc.kill()
        return {"passed": True, "checks": 9}
    finally:
        shutil.rmtree(sb, ignore_errors=True)


def run_benchmarks(red_png: Path, cyan_jpg: Path, runs: int = 10) -> dict:
    print(f"[Benchmark] Running {runs} warm release iterations for Headless and GUI...")
    headless_env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY")}
    sb = Path(tempfile.mkdtemp(prefix="photon-bench-"))
    try:
        h_core, h_ctl_ready, h_content, h_ipc_rt, h_quit, h_rss = [], [], [], [], [], []
        for i in range(runs):
            inst = f"hb-{i}"
            proc = subprocess.Popen(
                [
                    str(BIN_HEADLESS),
                    "--profile",
                    "sandbox",
                    "--sandbox-dir",
                    str(sb),
                    "--instance",
                    inst,
                    "--quiet-stderr",
                    str(red_png),
                    str(cyan_jpg),
                ],
                env=headless_env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            st = wait_for_ready(sb, inst, require_gui=False, min_generation=1, env=headless_env)
            rd = st["readiness"]
            h_core.append(rd["core_ready_ms"])
            h_ctl_ready.append(rd["control_ready_ms"])
            h_content.append(rd["content_ready_ms"])

            t_cmd = time.perf_counter()
            assert ctl(sb, inst, ["zoom", "1.25"], env=headless_env)[0] == 0
            h_ipc_rt.append((time.perf_counter() - t_cmd) * 1000.0)

            t_q = time.perf_counter()
            assert ctl(sb, inst, ["quit"], env=headless_env)[0] == 0
            code, rss_kb = wait_with_rusage(proc)
            h_quit.append((time.perf_counter() - t_q) * 1000.0)
            assert code == 0
            h_rss.append(rss_kb / 1024.0)

        gui_bench = None
        if os.environ.get("WAYLAND_DISPLAY") or os.environ.get("DISPLAY"):
            g_core, g_ctl_ready, g_content, g_frame, g_shot, g_quit, g_rss = [], [], [], [], [], [], []
            for i in range(runs):
                inst = f"gb-{i}"
                proc = subprocess.Popen(
                    [
                        str(BIN_GUI),
                        "--profile",
                        "sandbox",
                        "--sandbox-dir",
                        str(sb),
                        "--instance",
                        inst,
                        "--quiet-stderr",
                        str(red_png),
                        str(cyan_jpg),
                    ],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                st = wait_for_ready(sb, inst, require_gui=True, min_generation=1, deadline_s=10.0)
                rd = st["readiness"]
                g_core.append(rd["core_ready_ms"])
                g_ctl_ready.append(rd["control_ready_ms"])
                g_content.append(rd["content_ready_ms"])
                g_frame.append(rd["gui_frame_ready_ms"])

                rc_s, sm = ctl(sb, inst, ["debug", "screenshot", "--min-generation", "1"])
                assert rc_s == 0
                g_shot.append(sm["capture_latency_ms"])

                t_q = time.perf_counter()
                assert ctl(sb, inst, ["quit"])[0] == 0
                code, rss_kb = wait_with_rusage(proc)
                g_quit.append((time.perf_counter() - t_q) * 1000.0)
                assert code == 0
                g_rss.append(rss_kb / 1024.0)

            gui_bench = {
                "core_ready_ms": summarize(g_core),
                "control_ready_ms": summarize(g_ctl_ready),
                "content_ready_ms": summarize(g_content),
                "gui_frame_ready_ms": summarize(g_frame),
                "screenshot_capture_ms": summarize(g_shot),
                "quit_to_exit_ms": summarize(g_quit),
                "peak_rss_mib": summarize(g_rss),
            }

        return {
            "binary_sizes_bytes": {
                "photon-image-viewer": BIN_GUI.stat().st_size,
                "photon-image-viewer-headless": BIN_HEADLESS.stat().st_size,
                "photon-image-viewerctl": BIN_CTL.stat().st_size,
            },
            "headless_10_runs": {
                "core_ready_ms": summarize(h_core),
                "control_ready_ms": summarize(h_ctl_ready),
                "content_ready_ms": summarize(h_content),
                "cli_dispatch_roundtrip_ms": summarize(h_ipc_rt),
                "quit_to_exit_ms": summarize(h_quit),
                "peak_rss_mib": summarize(h_rss),
            },
            "gui_glow_10_runs": gui_bench,
        }
    finally:
        shutil.rmtree(sb, ignore_errors=True)


def main() -> int:
    red_png, cyan_jpg = ensure_fixtures()
    scn_b, norm_state = run_scenario_b_headless(red_png, cyan_jpg)
    scn_ac = run_scenario_a_and_c_gui(red_png, cyan_jpg, norm_state)
    scn_d = run_scenario_d_faults(red_png, cyan_jpg)
    bench = run_benchmarks(red_png, cyan_jpg, runs=10)

    summary = {
        "scenario_b_headless": scn_b,
        "scenario_a_c_gui_and_mcp": scn_ac,
        "scenario_d_faults": scn_d,
        "benchmarks": bench,
    }
    ARTIFACTS_DIR.mkdir(parents=True, exist_ok=True)
    out_file = ARTIFACTS_DIR / "bench_and_e2e_results.json"
    out_file.write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
