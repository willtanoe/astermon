#!/usr/bin/env python3
import pathlib
import re
import sys
import yaml

PIN_RE = re.compile(
    r"uses:\s*([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(?:/[^\s@]*)?)@([0-9a-f]{40})\s*#\s*(v[^\s]+)"
)

errors = []
checked_uses = 0

for wf in sorted(pathlib.Path(".github/workflows").glob("*.yml")):
    text = wf.read_text(encoding="utf-8")
    for lineno, line in enumerate(text.splitlines(), 1):
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if "uses:" in stripped:
            if not PIN_RE.search(stripped):
                errors.append(
                    f"{wf}:{lineno}: uses: must pin a 40-char commit SHA with '# vX' comment: {stripped}"
                )
            else:
                checked_uses += 1

    data = yaml.safe_load(text)
    if "permissions" not in data:
        errors.append(f"{wf}: missing top-level permissions")
    wf_env = data.get("env") or {}
    for jname, jbody in (data.get("jobs") or {}).items():
        if "permissions" not in jbody:
            errors.append(f"{wf}: job '{jname}' missing explicit permissions")
        steps = jbody.get("steps") or []
        has_checkout = any(
            str(s.get("uses", "")).startswith("actions/checkout")
            for s in steps
            if isinstance(s, dict)
        )
        if not has_checkout:
            job_env = jbody.get("env") or {}
            for s in steps:
                if not isinstance(s, dict) or "run" not in s:
                    continue
                step_env = s.get("env") or {}
                has_gh_repo = (
                    "GH_REPO" in wf_env or "GH_REPO" in job_env or "GH_REPO" in step_env
                )
                if has_gh_repo:
                    continue
                for rline in str(s["run"]).splitlines():
                    rs = rline.strip()
                    if not rs or rs.startswith("#") or rs.startswith("echo "):
                        continue
                    if re.search(r"(?:^|[;&|(\s])gh\s+", rs) and not re.search(
                        r"(?:--repo|-R)(?:=|\s+)", rs
                    ):
                        errors.append(
                            f"{wf}: job '{jname}' step '{s.get('name', '<unnamed>')}' calls gh without actions/checkout, GH_REPO, or --repo: {rs}"
                        )

if errors:
    for err in errors:
        print("ERROR:", err, file=sys.stderr)
    sys.exit(1)

print(
    f"OK: verified {checked_uses} SHA-pinned uses: lines, explicit permissions, and checkout-free gh repo context across all workflows."
)
