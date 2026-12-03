#!/usr/bin/env python3
"""Validate markdown links, #anchor headings, missing images, code fence tags,
and ban emoji and em dashes across README.md and docs/**/*.md."""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
MD_FILES = [ROOT / "README.md"] + sorted((ROOT / "docs").rglob("*.md"))

LINK_RE = re.compile(r"!?\[[^\]]*\]\(([^)]+)\)")
HEADING_RE = re.compile(r"^(#{1,6})\s+(.*)$")
EMOJI_RE = re.compile(
    "[\U0001F300-\U0001FAFF\U00002600-\U000026FF\U00002700-\U000027BF\U0001F000-\U0001F02F]"
)


def github_slug(heading: str) -> str:
    s = heading.strip().lower()
    s = re.sub(r"`([^`]*)`", r"\1", s)
    s = re.sub(r"<[^>]+>", "", s)
    s = re.sub(r"[^\w\s-]", "", s)
    s = re.sub(r"\s+", "-", s)
    return s.strip("-")


def collect_anchors(md_path: pathlib.Path) -> set[str]:
    anchors: set[str] = set()
    counts: dict[str, int] = {}
    in_fence = False
    for line in md_path.read_text(errors="ignore").splitlines():
        s = line.strip()
        if s.startswith("```"):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        m = HEADING_RE.match(line)
        if not m:
            continue
        base = github_slug(m.group(2))
        if not base:
            continue
        n = counts.get(base, 0)
        counts[base] = n + 1
        anchors.add(base if n == 0 else f"{base}-{n}")
    return anchors


anchor_cache = {p: collect_anchors(p) for p in MD_FILES}
errors: list[str] = []

for md in MD_FILES:
    rel_md = md.relative_to(ROOT).as_posix()
    lines = md.read_text(errors="ignore").splitlines()
    in_fence = False
    for lineno, line in enumerate(lines, 1):
        stripped = line.strip()
        if stripped.startswith("```"):
            if not in_fence:
                if stripped == "```":
                    errors.append(f"{rel_md}:{lineno}: fenced code block missing language tag")
                in_fence = True
            else:
                in_fence = False
            continue

        if md.name != "THIRD-PARTY-LICENSES.md":
            if "\u2014" in line:
                errors.append(f"{rel_md}:{lineno}: em dash found (use '-' or ':')")
            if EMOJI_RE.search(line):
                errors.append(f"{rel_md}:{lineno}: emoji found")

        if in_fence:
            continue

        for raw in LINK_RE.findall(line):
            raw_clean = raw.strip().split()[0]
            if not raw_clean or raw_clean.startswith(("http://", "https://", "mailto:")):
                continue
            if "#" in raw_clean:
                target_part, anchor = raw_clean.split("#", 1)
            else:
                target_part, anchor = raw_clean, ""

            if not target_part:
                if anchor and anchor not in anchor_cache[md]:
                    errors.append(f"{rel_md}:{lineno}: broken anchor '#{anchor}'")
                continue

            resolved = (md.parent / target_part).resolve()
            try:
                resolved.relative_to(ROOT)
            except ValueError:
                errors.append(f"{rel_md}:{lineno}: link escapes repo: {raw_clean}")
                continue

            if not resolved.exists():
                errors.append(f"{rel_md}:{lineno}: missing target '{raw_clean}'")
                continue

            if anchor and resolved in anchor_cache and anchor not in anchor_cache[resolved]:
                errors.append(f"{rel_md}:{lineno}: broken anchor '{raw_clean}'")

if errors:
    for e in errors:
        print(f"ERROR: {e}", file=sys.stderr)
    sys.exit(1)

print(f"OK: checked {len(MD_FILES)} markdown files (links, anchors, images, code fences, no emoji/em-dash).")
