#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PATH="$HOME/.cargo/bin:$PATH"

ARCH="$(uname -m)"
VERSION="$(grep -m1 '^version = ' crates/astermon-node/Cargo.toml | sed -E 's/version = "(.*)"/\1/')"
PKG_NAME="astermon-node-${VERSION}-linux-${ARCH}"
DIST_DIR="$ROOT_DIR/dist"
STAGE_DIR="$DIST_DIR/$PKG_NAME"

cargo build --release -p astermon-node --locked --offline

rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"

install -m 0755 target/release/astermon-node "$STAGE_DIR/astermon-node"
install -m 0644 deploy/astermon-node.service "$STAGE_DIR/astermon-node.service"
install -m 0644 deploy/policy.toml.example "$STAGE_DIR/policy.toml.example"
install -m 0755 deploy/install-node.sh "$STAGE_DIR/install-node.sh"

TARBALL="$DIST_DIR/${PKG_NAME}.tar.gz"
tar -C "$DIST_DIR" -czf "$TARBALL" "$PKG_NAME"
rm -rf "$STAGE_DIR"
sha256sum "$TARBALL" > "${TARBALL}.sha256"

echo "Built $TARBALL"
cat "${TARBALL}.sha256"
