#!/usr/bin/env python3
"""Deterministic phase version bumper for Photon Framework Workspace.

Version progression rule (enforced after every completed Phase):
- Format: `0.<minor>.<patch>-<stage>` where `<stage>` in `("dev", "alpha", "beta")`,
  `<minor>` in `1..=9`, `<patch>` in `0..=9`.
- Never auto-increments major version to `1.0.0`.
- Step +1 per completed phase:
  * `0.1.0-dev`   -> `0.1.1-dev` -> `0.1.2-dev` ... -> `0.1.9-dev`
  * `0.1.9-dev`   -> `0.2.0-dev`
  * `0.9.9-dev`   -> `0.1.0-alpha`
  * `0.9.9-alpha` -> `0.1.0-beta`
  * `0.9.9-beta`  -> stops with error (major `1.0.0` requires explicit human release approval).
"""

from __future__ import annotations

import argparse
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
CARGO_TOML = ROOT / "Cargo.toml"
STAGES = ("dev", "alpha", "beta")
VERSION_RE = re.compile(r"^0\.([1-9])\.([0-9])-(dev|alpha|beta)$")
WORKSPACE_VER_RE = re.compile(
    r'(\[workspace\.package\][^\[]*?^\s*version\s*=\s*")([^"]+)(")',
    re.MULTILINE | re.DOTALL,
)


def next_phase_version(current: str) -> str:
    m = VERSION_RE.match(current.strip())
    if not m:
        raise ValueError(
            f"Unsupported version format '{current}' "
            "(expected '0.<1..9>.<0..9>-<dev|alpha|beta>', e.g. '0.1.1-dev')"
        )
    minor = int(m.group(1))
    patch = int(m.group(2))
    stage = m.group(3)

    if patch < 9:
        return f"0.{minor}.{patch + 1}-{stage}"
    if minor < 9:
        return f"0.{minor + 1}.0-{stage}"

    stage_idx = STAGES.index(stage)
    if stage_idx + 1 >= len(STAGES):
        raise ValueError(
            "Reached 0.9.9-beta ceiling: automatic bump to 1.0.0 is forbidden by project policy."
        )
    next_stage = STAGES[stage_idx + 1]
    return f"0.1.0-{next_stage}"


def read_workspace_version(cargo_toml: pathlib.Path = CARGO_TOML) -> str:
    text = cargo_toml.read_text(encoding="utf-8")
    m = WORKSPACE_VER_RE.search(text)
    if not m:
        raise RuntimeError(f"Could not locate [workspace.package] version in {cargo_toml}")
    return m.group(2)


def write_workspace_version(new_version: str, cargo_toml: pathlib.Path = CARGO_TOML) -> tuple[str, str]:
    text = cargo_toml.read_text(encoding="utf-8")
    m = WORKSPACE_VER_RE.search(text)
    if not m:
        raise RuntimeError(f"Could not locate [workspace.package] version in {cargo_toml}")
    old_version = m.group(2)
    updated = text[: m.start(2)] + new_version + text[m.end(2) :]
    cargo_toml.write_text(updated, encoding="utf-8")
    return old_version, new_version


def run_self_test() -> None:
    cases = {
        "0.1.0-dev": "0.1.1-dev",
        "0.1.1-dev": "0.1.2-dev",
        "0.1.8-dev": "0.1.9-dev",
        "0.1.9-dev": "0.2.0-dev",
        "0.8.9-dev": "0.9.0-dev",
        "0.9.8-dev": "0.9.9-dev",
        "0.9.9-dev": "0.1.0-alpha",
        "0.1.0-alpha": "0.1.1-alpha",
        "0.1.9-alpha": "0.2.0-alpha",
        "0.9.9-alpha": "0.1.0-beta",
        "0.1.0-beta": "0.1.1-beta",
        "0.9.8-beta": "0.9.9-beta",
    }
    for src, expected in cases.items():
        got = next_phase_version(src)
        assert got == expected, f"{src} -> expected {expected}, got {got}"

    try:
        next_phase_version("0.9.9-beta")
    except ValueError:
        pass
    else:
        raise AssertionError("0.9.9-beta must not auto-bump to 1.0.0!")

    print("bump_version self-test: ALL 13 CASES PASSED.")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Increment workspace pre-release version by 1 phase step (never to 1.0)."
    )
    parser.add_argument("--show", action="store_true", help="Print current workspace version and exit")
    parser.add_argument("--dry-run", action="store_true", help="Print old -> new version without writing")
    parser.add_argument("--self-test", action="store_true", help="Run built-in transition matrix assertions")
    args = parser.parse_args()

    if args.self_test:
        run_self_test()
        return 0

    cur = read_workspace_version()
    if args.show:
        print(cur)
        return 0

    nxt = next_phase_version(cur)
    if args.dry_run:
        print(f"{cur} -> {nxt} (dry-run)")
        return 0

    old, written = write_workspace_version(nxt)
    print(f"Bumped workspace version: {old} -> {written}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
