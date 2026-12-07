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
DIST_DIR="$ROOT_DIR/dist"
NODE_BIN="target/${TARGET}/release/astermon-node"

cargo build --release -p astermon-node --locked --target "$TARGET"

bash "$ROOT_DIR/scripts/package-node-tarball.sh" \
  --node-bin "$NODE_BIN" \
  --arch "$ARCH" \
  --out-dir "$DIST_DIR" \
  --version "$VERSION"
