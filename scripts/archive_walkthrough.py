#!/usr/bin/env python3
"""Automatic rotation/archiving helper for `docs/WALKTHROUGH.md`.

Keeps `docs/WALKTHROUGH.md` concise so agents and developers never have to load
an unbounded history file. Whenever total line count exceeds `--max-lines`
(default: 220 lines) and more than `--keep-phases` (default: 2) `## Phase`
sections exist, older `## Phase ...` sections are moved into
`docs/archive/walkthrough-archive.md` and linked from `docs/WALKTHROUGH.md`.
"""

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_WALKTHROUGH = ROOT / "docs" / "WALKTHROUGH.md"
DEFAULT_ARCHIVE_DIR = ROOT / "docs" / "archive"
PHASE_HEADING_RE = re.compile(r"^##\s+(Phase\s+[^\n]+)$", re.MULTILINE)
ARCHIVE_LINK_LINE = "- Lịch sử các phase trước đã được lưu trữ tại: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)"


def split_sections(text: str) -> tuple[str, list[tuple[str, str]]]:
    matches = list(PHASE_HEADING_RE.finditer(text))
    if not matches:
        return text, []
    preamble = text[: matches[0].start()]
    sections: list[tuple[str, str]] = []
    for i, m in enumerate(matches):
        end = matches[i + 1].start() if i + 1 < len(matches) else len(text)
        title = m.group(1).strip()
        body = text[m.start() : end].rstrip() + "\n\n"
        sections.append((title, body))
    return preamble, sections


def archive_if_needed(
    walkthrough_path: Path,
    archive_dir: Path,
    max_lines: int,
    max_bytes: int,
    keep_phases: int,
) -> int:
    if not walkthrough_path.is_file():
        print(f"Walkthrough file not found: {walkthrough_path} (nothing to archive)")
        return 0

    raw = walkthrough_path.read_text(encoding="utf-8")
    total_lines = raw.count("\n") + 1
    total_bytes = len(raw.encode("utf-8"))
    preamble, sections = split_sections(raw)

    if (total_lines <= max_lines and total_bytes <= max_bytes) or len(sections) <= keep_phases:
        print(
            f"Walkthrough within threshold ({total_lines}/{max_lines} lines, {total_bytes}/{max_bytes} B, "
            f"{len(sections)} phase sections) — no rotation needed."
        )
        return 0

    # Sections are ordered oldest -> newest (or if newest-first, keep the latest `keep_phases`).
    # Convention in docs/WALKTHROUGH.md: newest phase at the bottom OR top?
    # Detect by phase number so both conventions rotate the OLDEST phases!
    def phase_num(item: tuple[int, tuple[str, str]]) -> tuple[int, int]:
        idx, (title, _) = item
        m = re.search(r"Phase\s+(\d+)(?:\.(\d+))?", title)
        if not m:
            return (9999, 0, idx)
        return (int(m.group(1)), int(m.group(2) or 0), idx)

    indexed = list(enumerate(sections))
    by_age = sorted(indexed, key=phase_num)
    to_archive_indices = {idx for idx, _ in by_age[: max(0, len(sections) - keep_phases)]}

    archived_chunks = [sections[i][1] for i in sorted(to_archive_indices, key=lambda k: phase_num((k, sections[k])))]
    kept_chunks = [sections[i][1] for i in range(len(sections)) if i not in to_archive_indices]

    archive_dir.mkdir(parents=True, exist_ok=True)
    archive_file = archive_dir / "walkthrough-archive.md"
    if archive_file.is_file():
        existing = archive_file.read_text(encoding="utf-8").rstrip() + "\n\n"
    else:
        existing = "# Photon Image Suite — Walkthrough Archive\n\nLưu trữ chi tiết các giai đoạn trước của dự án.\n\n"
    archive_file.write_text(existing + "".join(archived_chunks), encoding="utf-8")

    if ARCHIVE_LINK_LINE not in preamble:
        preamble = preamble.rstrip() + "\n\n" + ARCHIVE_LINK_LINE + "\n\n"

    new_main = preamble + "".join(kept_chunks).rstrip() + "\n"
    walkthrough_path.write_text(new_main, encoding="utf-8")
    new_lines = new_main.count("\n") + 1
    print(
        f"Archived {len(archived_chunks)} older phase section(s) to {archive_file}; "
        f"{walkthrough_path.name} reduced from {total_lines} to {new_lines} lines."
    )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Archive old phases from docs/WALKTHROUGH.md when too long.")
    parser.add_argument("--file", type=Path, default=DEFAULT_WALKTHROUGH)
    parser.add_argument("--archive-dir", type=Path, default=DEFAULT_ARCHIVE_DIR)
    parser.add_argument("--max-lines", type=int, default=120)
    parser.add_argument("--max-bytes", type=int, default=6000)
    parser.add_argument("--keep-phases", type=int, default=2)
    args = parser.parse_args()
    return archive_if_needed(args.file, args.archive_dir, args.max_lines, args.max_bytes, args.keep_phases)


if __name__ == "__main__":
    sys.exit(main())
