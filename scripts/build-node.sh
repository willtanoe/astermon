#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PATH="$HOME/.cargo/bin:$PATH"

ARCH="$(uname -m)"
case "$ARCH" in
  x86_64|aarch64) ;;
  *)
    echo "ERROR: unsupported architecture '$ARCH' (expected x86_64 or aarch64)" >&2
    exit 1
    ;;
esac

TARGET="${ARCH}-unknown-linux-musl"
if ! rustup target list --installed | grep -qx "$TARGET"; then
  echo "Installing Rust musl target: $TARGET"
  if ! rustup target add "$TARGET"; then
    echo "ERROR: missing Rust musl target '$TARGET'. Install it with: rustup target add $TARGET" >&2
    exit 1
  fi
fi

VERSION="$(grep -m1 '^version = ' crates/astermon-node/Cargo.toml | sed -E 's/version = "(.*)"/\1/')"
PKG_NAME="astermon-node-${VERSION}-linux-${ARCH}"
DIST_DIR="$ROOT_DIR/dist"
STAGE_DIR="$DIST_DIR/$PKG_NAME"
NODE_BIN="target/${TARGET}/release/astermon-node"

cargo build --release -p astermon-node --locked --target "$TARGET"

if objdump -T "$NODE_BIN" 2>/dev/null | grep -q 'GLIBC_'; then
  echo "ERROR: $NODE_BIN must be static musl with zero GLIBC dependencies" >&2
  exit 1
fi

rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"

install -m 0755 "$NODE_BIN" "$STAGE_DIR/astermon-node"
install -m 0644 deploy/astermon-node.service "$STAGE_DIR/astermon-node.service"
install -m 0644 deploy/policy.toml.example "$STAGE_DIR/policy.toml.example"
install -m 0755 deploy/apply-node-update.sh "$STAGE_DIR/apply-node-update.sh"
install -m 0644 deploy/astermon-node-update.path "$STAGE_DIR/astermon-node-update.path"
install -m 0644 deploy/astermon-node-update.service "$STAGE_DIR/astermon-node-update.service"
install -m 0755 deploy/install-node.sh "$STAGE_DIR/install-node.sh"

TARBALL="$DIST_DIR/${PKG_NAME}.tar.gz"
tar -C "$DIST_DIR" -czf "$TARBALL" "$PKG_NAME"
rm -rf "$STAGE_DIR"
sha256sum "$TARBALL" > "${TARBALL}.sha256"

echo "Built $TARBALL"
cat "${TARBALL}.sha256"
