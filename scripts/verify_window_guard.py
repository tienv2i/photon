"""Shared GUI window-geometry guard for automated verification scripts (T12).

Before layout/screenshot assertions that expect a standard desktop viewport
(for example zero toolbar overflow, side-by-side layout checks, or modal tab
bounds), this helper inspects `window-root` via `debug ui-tree` and requests
`debug resize --width <W> --height <H> --unit pt --unmaximize true` if the
window is smaller than requested.

Per AGENTS.md §2.1, if the active window manager / VM compositor refuses to
resize up to the minimum threshold (e.g. tiling WM or fixed 529x414 VM), the
helper emits a clear `[manual]` skip notice instead of building workarounds or
falsely failing the test.
"""

from __future__ import annotations

import time
from typing import Callable

CtlRunner = Callable[[list[str]], tuple[int, dict]]


def query_window_bounds_pt(run_ctl: CtlRunner) -> tuple[float, float] | None:
    rc, tree = run_ctl(["debug", "ui-tree"])
    if rc != 0 or not isinstance(tree, dict):
        return None
    for node in tree.get("nodes", []):
        if node.get("id") == "window-root":
            b = node.get("bounds") or {}
            w = b.get("width")
            h = b.get("height")
            if isinstance(w, (int, float)) and isinstance(h, (int, float)):
                return (float(w), float(h))
    ws = tree.get("window_size")
    if isinstance(ws, list) and len(ws) == 2 and all(isinstance(v, (int, float)) for v in ws):
        return (float(ws[0]), float(ws[1]))
    return None


def ensure_min_window(
    run_ctl: CtlRunner,
    min_w: int = 1024,
    min_h: int = 680,
    *,
    label: str = "gui",
    wait_s: float = 1.5,
) -> tuple[bool, tuple[float, float] | None]:
    """Ensure the GUI viewport is at least ``min_w x min_h`` pt.

    Returns ``(ok, (width, height))``. When ``ok`` is ``False``, callers
    should print a ``[manual]`` notice and skip geometry-sensitive assertions.
    """
    dims = query_window_bounds_pt(run_ctl)
    if dims is not None and dims[0] >= min_w - 2 and dims[1] >= min_h - 2:
        return True, dims

    run_ctl(
        [
            "debug",
            "resize",
            "--width",
            str(min_w),
            "--height",
            str(min_h),
            "--unit",
            "pt",
            "--unmaximize",
            "true",
        ]
    )
    deadline = time.monotonic() + wait_s
    last_dims = dims
    while time.monotonic() < deadline:
        last_dims = query_window_bounds_pt(run_ctl)
        if last_dims is not None and last_dims[0] >= min_w - 2 and last_dims[1] >= min_h - 2:
            return True, last_dims
        time.sleep(0.05)

    w_str = f"{last_dims[0]:.0f}x{last_dims[1]:.0f}" if last_dims else "unknown"
    print(
        f"[manual] {label}: WM/compositor clamped window to {w_str} (< {min_w}x{min_h} pt); "
        "skipping geometry-sensitive GUI checks per AGENTS.md §2.1"
    )
    return False, last_dims
