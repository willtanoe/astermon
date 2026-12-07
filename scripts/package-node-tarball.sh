#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

NODE_BIN=""
ARCH="$(uname -m)"
OUT_DIR="$ROOT_DIR/dist"
VERSION="$(grep -m1 '^version = ' crates/astermon-node/Cargo.toml | sed -E 's/version = "(.*)"/\1/')"

usage() {
  cat <<'EOF'
Usage: scripts/package-node-tarball.sh --node-bin <PATH> [--arch <x86_64|aarch64>] [--out-dir <DIR>] [--version <VER>]

Packages a static musl astermon-node binary and all deploy/ assets required by
every deploy/install-node.sh mode (install, --enable-self-update,
--enable-self-update-only, --upgrade-only), writes <tarball>.sha256, and
verifies the resulting tarball contents.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --node-bin)
      NODE_BIN="${2:?missing value for --node-bin}"
      shift 2
      ;;
    --arch)
      ARCH="${2:?missing value for --arch}"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:?missing value for --out-dir}"
      shift 2
      ;;
    --version)
      VERSION="${2:?missing value for --version}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "ERROR: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

case "$ARCH" in
  x86_64|aarch64) ;;
  *)
    echo "ERROR: unsupported architecture '$ARCH' (expected x86_64 or aarch64)" >&2
    exit 1
    ;;
esac

if [[ -z "$NODE_BIN" || ! -f "$NODE_BIN" ]]; then
  echo "ERROR: --node-bin is required and must exist (got '${NODE_BIN}')" >&2
  exit 2
fi

if [[ -z "$VERSION" ]]; then
  echo "ERROR: unable to determine astermon-node version" >&2
  exit 1
fi

if objdump -T "$NODE_BIN" 2>/dev/null | grep -q 'GLIBC_'; then
  echo "ERROR: $NODE_BIN must be static musl with zero GLIBC dependencies" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

PKG_NAME="astermon-node-${VERSION}-linux-${ARCH}"
STAGE_DIR="$OUT_DIR/$PKG_NAME"
TARBALL="$OUT_DIR/${PKG_NAME}.tar.gz"

rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"
trap 'rm -rf "$STAGE_DIR"' EXIT

install -m 0755 "$NODE_BIN" "$STAGE_DIR/astermon-node"
install -m 0644 deploy/astermon-node.service "$STAGE_DIR/astermon-node.service"
install -m 0644 deploy/astermon-node-update.path "$STAGE_DIR/astermon-node-update.path"
install -m 0644 deploy/astermon-node-update.service "$STAGE_DIR/astermon-node-update.service"
install -m 0755 deploy/apply-node-update.sh "$STAGE_DIR/apply-node-update.sh"
install -m 0644 deploy/policy.toml.example "$STAGE_DIR/policy.toml.example"
install -m 0755 deploy/install-node.sh "$STAGE_DIR/install-node.sh"

tar -C "$OUT_DIR" -czf "$TARBALL" "$PKG_NAME"
rm -rf "$STAGE_DIR"
(cd "$OUT_DIR" && sha256sum "${PKG_NAME}.tar.gz" > "${PKG_NAME}.tar.gz.sha256")

contents="$(tar -tzf "$TARBALL")"
required_entries=(
  "${PKG_NAME}/astermon-node"
  "${PKG_NAME}/astermon-node.service"
  "${PKG_NAME}/astermon-node-update.path"
  "${PKG_NAME}/astermon-node-update.service"
  "${PKG_NAME}/apply-node-update.sh"
  "${PKG_NAME}/policy.toml.example"
  "${PKG_NAME}/install-node.sh"
)
for req in "${required_entries[@]}"; do
  if ! printf '%s\n' "$contents" | grep -qxF "$req"; then
    echo "ERROR: packaged tarball $TARBALL is missing required file: $req" >&2
    exit 1
  fi
done

echo "Packaged $TARBALL (verified ${#required_entries[@]} required entries)"
cat "${TARBALL}.sha256"
