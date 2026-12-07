#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/release.sh [--dry-run] [--push] [--scaffold-changelog] <VERSION>

Prepare a release commit and annotated tag for <VERSION> (X.Y.Z or X.Y.Z-rcN).

Options:
  --dry-run             Validate preconditions (including CHANGELOG.md) and print planned edits
  --scaffold-changelog  Insert a draft CHANGELOG.md section for <VERSION> from git log and exit
  --push                Push main and the v<VERSION> tag to origin after pre-push checks pass
  -h, --help            Show this help
EOF
}

DRY_RUN=0
DO_PUSH=0
SCAFFOLD_CHANGELOG=0
VERSION=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --scaffold-changelog)
      SCAFFOLD_CHANGELOG=1
      shift
      ;;
    --push)
      DO_PUSH=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    -*)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
    *)
      if [[ -n "$VERSION" ]]; then
        echo "Unexpected extra argument: $1" >&2
        usage >&2
        exit 2
      fi
      VERSION="$1"
      shift
      ;;
  esac
done

if [[ -z "$VERSION" ]]; then
  usage >&2
  exit 2
fi

ROOT="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
cd "$ROOT"

if [[ ! -f Cargo.toml ]]; then
  echo "ERROR: run scripts/release.sh from inside the astermon repository." >&2
  exit 1
fi

CURRENT_VERSION=$(python3 - <<'PY'
import re, pathlib
txt = pathlib.Path("Cargo.toml").read_text(encoding="utf-8")
m = re.search(r'^version\s*=\s*"([^"]+)"', txt, re.M)
if not m:
    raise SystemExit("cannot read version from Cargo.toml")
print(m.group(1))
PY
)

python3 - "$CURRENT_VERSION" "$VERSION" <<'PY'
import re, sys

cur_s, new_s = sys.argv[1], sys.argv[2]
SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-rc(\d+))?$")

def parse(v):
    m = SEMVER_RE.match(v)
    if not m:
        return None
    maj, min_, pat = int(m.group(1)), int(m.group(2)), int(m.group(3))
    rc = m.group(4)
    if rc is not None:
        rc_num = int(rc)
        if rc_num < 1:
            return None
        return (maj, min_, pat, 0, rc_num)
    return (maj, min_, pat, 1, 0)

cur_p = parse(cur_s)
new_p = parse(new_s)
if new_p is None:
    print(f"ERROR: invalid version '{new_s}' (expected X.Y.Z or X.Y.Z-rcN with N>=1)", file=sys.stderr)
    sys.exit(1)
if cur_p is None:
    print(f"ERROR: invalid current version in Cargo.toml: '{cur_s}'", file=sys.stderr)
    sys.exit(1)
if new_p <= cur_p:
    print(f"ERROR: new version {new_s} must be higher than current version {cur_s}", file=sys.stderr)
    sys.exit(1)
PY

if [[ -n "$(git status --porcelain)" ]]; then
  echo "ERROR: working tree is not clean; commit or stash changes first." >&2
  exit 1
fi

if [[ "$SCAFFOLD_CHANGELOG" -eq 1 ]]; then
  if [[ "$DO_PUSH" -eq 1 || "$DRY_RUN" -eq 1 ]]; then
    echo "ERROR: --scaffold-changelog cannot be combined with --dry-run or --push." >&2
    exit 2
  fi
  if [[ ! -f CHANGELOG.md ]]; then
    echo "ERROR: CHANGELOG.md not found." >&2
    exit 1
  fi
  if ./scripts/changelog-section.sh "$VERSION" >/dev/null 2>&1; then
    echo "ERROR: CHANGELOG.md already has a section for '${VERSION}'." >&2
    exit 1
  fi

  PREV_TAG=$(git describe --tags --abbrev=0 2>/dev/null || true)
  RELEASE_DATE=$(date -u +%Y-%m-%d)
  if [[ -n "$PREV_TAG" ]]; then
    COMMIT_LINES=$(git log --no-merges --pretty=format:"- %s" "${PREV_TAG}..HEAD")
  else
    COMMIT_LINES=$(git log --no-merges --pretty=format:"- %s" HEAD)
  fi
  if [[ -z "$COMMIT_LINES" ]]; then
    COMMIT_LINES="- TODO: summarize user-visible changes."
  fi

  python3 - "$VERSION" "$RELEASE_DATE" "$COMMIT_LINES" <<'PY'
import pathlib, re, sys

version, rel_date, commits = sys.argv[1], sys.argv[2], sys.argv[3]
p = pathlib.Path("CHANGELOG.md")
txt = p.read_text(encoding="utf-8")

draft = f"## [{version}] - {rel_date}\n\n### Added\n\n{commits.strip()}\n\n"
m = re.search(r'^## \[(?!Unreleased\])', txt, re.M)
if m:
    idx = m.start()
    updated = txt[:idx] + draft + txt[idx:]
else:
    updated = txt.rstrip() + "\n\n" + draft

p.write_text(updated, encoding="utf-8")
PY

  echo "Inserted draft section for ${VERSION} into CHANGELOG.md${PREV_TAG:+ (from ${PREV_TAG}..HEAD)}."
  echo "Edit CHANGELOG.md, commit it, and re-run scripts/release.sh ${VERSION}."
  exit 0
fi

BRANCH=$(git rev-parse --abbrev-ref HEAD)
if [[ "$BRANCH" != "main" ]]; then
  echo "ERROR: current branch is '$BRANCH'; must be on 'main'." >&2
  exit 1
fi

git fetch origin main --tags --quiet

HEAD_SHA=$(git rev-parse HEAD)
ORIGIN_SHA=$(git rev-parse origin/main)
if [[ "$HEAD_SHA" != "$ORIGIN_SHA" ]]; then
  echo "ERROR: local main ($HEAD_SHA) does not equal origin/main ($ORIGIN_SHA)." >&2
  exit 1
fi

TAG="v${VERSION}"
if git rev-parse -q --verify "refs/tags/${TAG}" >/dev/null 2>&1; then
  echo "ERROR: local tag '${TAG}' already exists." >&2
  exit 1
fi

if [[ -n "$(git ls-remote --tags origin "refs/tags/${TAG}")" ]]; then
  echo "ERROR: remote tag '${TAG}' already exists on origin." >&2
  exit 1
fi

if ! ./scripts/changelog-section.sh "$VERSION" >/dev/null 2>&1; then
  echo "ERROR: CHANGELOG.md has no section for '${VERSION}'." >&2
  echo "Run 'scripts/release.sh --scaffold-changelog ${VERSION}' to insert a draft, edit it, commit CHANGELOG.md, and re-run." >&2
  exit 1
fi

verify_release_node_tarball() {
  local pkg_ver="$1"
  local arch target pkg tmp_rel_verify
  arch="$(uname -m)"
  case "$arch" in
    x86_64|aarch64) ;;
    *)
      echo "ERROR: unsupported architecture '$arch' for node tarball verification" >&2
      exit 1
      ;;
  esac
  target="${arch}-unknown-linux-musl"
  export PATH="$HOME/.cargo/bin:$PATH"
  if ! rustup target list --installed | grep -qx "$target"; then
    rustup target add "$target"
  fi
  cargo build --release --locked -p astermon-hub
  cargo build --release --locked --target "$target" -p astermon-node

  tmp_rel_verify=$(mktemp -d "${TMPDIR:-/tmp}/astermon-release-verify.XXXXXX")
  trap 'rm -rf "$tmp_rel_verify"' RETURN
  pkg="astermon-node-${pkg_ver}-linux-${arch}"
  bash scripts/package-node-tarball.sh \
    --node-bin "target/${target}/release/astermon-node" \
    --arch "$arch" \
    --out-dir "$tmp_rel_verify" \
    --version "$pkg_ver"
  (cd "$tmp_rel_verify" && sha256sum "${pkg}.tar.gz" > SHA256SUMS)
  bash scripts/verify-install-node.sh \
    --hub-bin ./target/release/astermon-hub \
    --tarball "$tmp_rel_verify/${pkg}.tar.gz" \
    --sha256sums "$tmp_rel_verify/SHA256SUMS" \
    --port 18799
  rm -rf "$tmp_rel_verify"
  trap - RETURN
}

echo "Preconditions OK: ${CURRENT_VERSION} -> ${VERSION} on main (${HEAD_SHA:0:7}) (CHANGELOG.md verified)"

if [[ "$DRY_RUN" -eq 1 ]]; then
  cat <<EOF
[dry-run] Would update version ${CURRENT_VERSION} -> ${VERSION} in:
  - Cargo.toml
  - crates/astermon-proto/Cargo.toml
  - crates/astermon-node/Cargo.toml
  - Cargo.lock (via cargo update -w --offline)
  - frontend/package.json (only if version equals ${CURRENT_VERSION})
  - docs/NODE-DEPLOY.md, docs/DEPLOY-HUB.md
[dry-run] Would run ./scripts/generate-third-party-licenses.sh
[dry-run] Would run bash scripts/pre-push-check.sh
[dry-run] Would build, package, and verify node tarball for ${CURRENT_VERSION}
[dry-run] Would commit "release: ${TAG}" and create annotated tag "${TAG}"
[dry-run] Would print: git push origin main ${TAG}
EOF
  verify_release_node_tarball "$CURRENT_VERSION"
  exit 0
fi

python3 - "$CURRENT_VERSION" "$VERSION" <<'PY'
import json, pathlib, re, sys

cur_v, new_v = sys.argv[1], sys.argv[2]

for rel in ["Cargo.toml", "crates/astermon-proto/Cargo.toml", "crates/astermon-node/Cargo.toml"]:
    p = pathlib.Path(rel)
    txt = p.read_text(encoding="utf-8")
    updated, count = re.subn(r'^(version\s*=\s*")[^"]+(")', rf'\g<1>{new_v}\2', txt, count=1, flags=re.M)
    if count != 1:
        raise SystemExit(f"failed to update version in {rel}")
    p.write_text(updated, encoding="utf-8")

pkg_path = pathlib.Path("frontend/package.json")
if pkg_path.exists():
    pkg = json.loads(pkg_path.read_text(encoding="utf-8"))
    if pkg.get("version") == cur_v:
        pkg["version"] = new_v
        pkg_path.write_text(json.dumps(pkg, indent=2) + "\n", encoding="utf-8")

for doc_rel in ["docs/NODE-DEPLOY.md", "docs/DEPLOY-HUB.md"]:
    dp = pathlib.Path(doc_rel)
    if dp.exists():
        dtxt = dp.read_text(encoding="utf-8")
        dp.write_text(dtxt.replace(cur_v, new_v), encoding="utf-8")
PY

if command -v cargo >/dev/null 2>&1; then
  cargo update -w --offline
elif [[ -x /root/.cargo/bin/cargo ]]; then
  /root/.cargo/bin/cargo update -w --offline
else
  echo "ERROR: cargo not found" >&2
  exit 1
fi

./scripts/generate-third-party-licenses.sh
bash scripts/pre-push-check.sh
verify_release_node_tarball "$VERSION"

git add -A
git commit -m "release: ${TAG}"
git tag -a "${TAG}" -m "Release ${TAG}"

echo ""
echo "Release commit and annotated tag ${TAG} created."
echo "Push command:"
echo "  git push origin main ${TAG}"

if [[ "$DO_PUSH" -eq 1 ]]; then
  git push origin main "${TAG}"
fi
