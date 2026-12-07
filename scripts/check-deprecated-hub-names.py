#!/usr/bin/env python3
"""Fail if tracked non-historical files contain deprecated hub identifiers.

Checks tracked files against deprecated `astermon` hub patterns (package/bin
flags, CLI invocations, systemd units, config/data/runtime paths, release asset
names) unless explicitly justified in scripts/deprecated-hub-names-allowlist.txt.
"""

from __future__ import annotations

import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
ALLOWLIST_PATH = ROOT / "scripts" / "deprecated-hub-names-allowlist.txt"

HISTORICAL_PREFIXES = (
    "docs/reports/",
    "docs/PROGRESS.md",
    "docs/step0-spec.md",
    "CHANGELOG.md",
    "docs/MIGRATING-TO-ASTERMON-HUB.md",
)

PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    ("cargo -p/--package/--bin astermon", re.compile(r"(-p|--package|--bin)\s+astermon(?![-a-z_])")),
    ("cargo command naming astermon", re.compile(r"cargo\s+(run|build|test|check|install)\b[^\n]*\bastermon(?![-a-z_])")),
    ("target/*/astermon", re.compile(r"target/[^\s\"']*/astermon(?![-a-z_])")),
    ("CLI astermon subcommand", re.compile(r"\bastermon\s+(serve|doctor|status|update|user|setup-token|backup-db|version|--version|--help)\b")),
    ("ExecStart=/User=/Group= astermon", re.compile(r"(ExecStart|User|Group)=[^\n]*\bastermon(?![-a-z_])")),
    ("systemctl/journalctl bare astermon", re.compile(r"(systemctl|journalctl)[^\n]*\bastermon(?![-a-z_.])")),
    ("sudo -u astermon", re.compile(r"sudo\s+-u\s+astermon(?![-a-z_])")),
    ("owner/group flag -o/-g astermon", re.compile(r"(?:^|\s)-[og]\s+astermon(?![-a-z_])")),
    ("owner:group astermon", re.compile(r"\b(?:root|astermon):astermon(?![-a-z_])")),
    ("chown/chgrp bare astermon", re.compile(r"\b(?:chown|chgrp)\s+(?:-[A-Za-z]+\s+)*(?:root:)?astermon(?![-a-z_])")),
    ("id/getent/del bare astermon", re.compile(r"(?:^|\s)(?:id(?:\s+-[a-zA-Z]+)*|getent\s+(?:passwd|group)|groupdel|userdel)\s+astermon(?![-a-z_])")),
    ("useradd/usermod/groupadd bare astermon", re.compile(r"(?:^|\s)(?:useradd|usermod|groupadd)\b[^\n]*\sastermon(?![-a-z_])")),
    ("install_managed_file bare astermon", re.compile(r"\binstall_managed_file\b[^\n]*\sastermon(?![-a-z_])")),
    ("/usr/local/bin/astermon", re.compile(r"/usr/local/bin/astermon(?=\s|$|\"|')")),
    ("astermon.service", re.compile(r"astermon\.service")),
    ("astermon-backup.service/timer", re.compile(r"astermon-backup\.(service|timer)")),
    ("/etc/astermon", re.compile(r"/etc/astermon(?![-a-z])")),
    ("/var/lib/astermon", re.compile(r"/var/lib/astermon(?![-a-z])")),
    ("/usr/local/lib/astermon", re.compile(r"/usr/local/lib/astermon(?![-a-z])")),
    ("/run/astermon", re.compile(r"/run/astermon(?![-a-z])")),
    ("astermon.toml", re.compile(r"astermon\.toml(?![-a-z])")),
    ("astermon.env", re.compile(r"astermon\.env(?![-a-z])")),
    ("astermon.db", re.compile(r"astermon\.db(?![-a-z])")),
    ("astermon-db-", re.compile(r"astermon-db-")),
    ("astermon-linux-", re.compile(r"astermon-linux-")),
    ("10-astermon-paths.conf", re.compile(r"10-astermon-paths\.conf")),
    ("astermon:: crate import", re.compile(r"astermon::")),
]


def load_allowlist() -> dict[str, list[str]]:
    entries: dict[str, list[str]] = {}
    for lineno, raw in enumerate(ALLOWLIST_PATH.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = [p.strip() for p in line.split("|", 2)]
        if len(parts) != 3 or not parts[0] or not parts[2]:
            raise SystemExit(
                f"ERROR: invalid allowlist line {lineno} in {ALLOWLIST_PATH}: {raw!r}"
            )
        path, substr, _reason = parts
        entries.setdefault(path, []).append(substr)
    return entries


def is_allowlisted(rel_path: str, line: str, allowlist: dict[str, list[str]]) -> bool:
    for substr in allowlist.get(rel_path, []):
        if substr == "" or substr in line:
            return True
    return False


def main() -> int:
    allowlist = load_allowlist()
    tracked = subprocess.check_output(["git", "ls-files"], cwd=ROOT, text=True).splitlines()
    violations: list[str] = []
    checked = 0

    for rel in tracked:
        if rel.startswith(HISTORICAL_PREFIXES):
            continue
        p = ROOT / rel
        if not p.is_file():
            continue
        try:
            text = p.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            continue
        checked += 1
        for lineno, line in enumerate(text.splitlines(), 1):
            for label, rx in PATTERNS:
                if rx.search(line) and not is_allowlisted(rel, line, allowlist):
                    violations.append(f"{rel}:{lineno}: [{label}] {line.strip()}")

    if violations:
        print(f"ERROR: found {len(violations)} deprecated hub identifier(s):", file=sys.stderr)
        for v in violations:
            print(f"  {v}", file=sys.stderr)
        return 1

    print(f"OK: checked {checked} tracked non-historical files for deprecated hub identifiers (0 unallowlisted hits).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
