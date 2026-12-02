#!/usr/bin/env python3
import pathlib, re, sys

root = pathlib.Path(__file__).resolve().parent.parent
expected_missing = {
    "docs/images/desktop.png",
    "docs/images/fleet-status.png",
    "docs/images/agent-chat.png",
    "docs/images/approvals.png",
    "docs/images/ops-audit.png",
    "docs/images/security-panel.png",
    "docs/images/resource-monitor.png",
}

md_files = [root / "README.md"] + sorted((root / "docs").rglob("*.md"))
link_re = re.compile(r'!?\[[^\]]*\]\(([^)]+)\)')
errors = []

for md in md_files:
    text = md.read_text(errors="ignore")
    for raw in link_re.findall(text):
        target = raw.split("#", 1)[0].strip()
        if not target or target.startswith(("http://", "https://", "mailto:", "#")):
            continue
        resolved = (md.parent / target).resolve()
        try:
            rel = resolved.relative_to(root).as_posix()
        except ValueError:
            errors.append(f"{md.relative_to(root)}: link escapes repo: {raw}")
            continue
        if rel in expected_missing:
            continue
        if not resolved.exists():
            errors.append(f"{md.relative_to(root)}: broken link -> {raw} ({rel})")

if errors:
    for e in errors:
        print(f"ERROR: {e}", file=sys.stderr)
    sys.exit(1)

print(f"OK: checked {len(md_files)} markdown files (skipped only {len(expected_missing)} documented uncaptured screenshots).")
