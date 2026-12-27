#!/usr/bin/env bash
# Lightweight VYNX CLI & Studio installer for macOS and Linux.
# Usage: curl -fsSL https://raw.githubusercontent.com/Maks0101aps/VYNX-CLI-STUDIO/main/installer/install.sh | bash
set -euo pipefail

REPO="${VYNX_UPDATE_REPO:-Maks0101aps/VYNX-CLI-STUDIO}"
INSTALL_DIR="${VYNX_INSTALL_DIR:-$HOME/.vynx/bin}"

OS="$(uname -s)"
ARCH="$(uname -m)"
case "$OS-$ARCH" in
  Linux-x86_64)  TARGET="x86_64-unknown-linux-gnu" ;;
  Darwin-arm64)  TARGET="aarch64-apple-darwin" ;;
  *)
    echo "Unsupported platform: $OS-$ARCH (build from source with: cargo install --path crates/vynx-cli)" >&2
    exit 1
    ;;
esac

API_URL="https://api.github.com/repos/${REPO}/releases/latest"
RELEASE_JSON="$(curl -fsSL -H 'User-Agent: vynx-installer' "$API_URL")"
TAG="$(printf '%s' "$RELEASE_JSON" | sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1)"
if [ -z "$TAG" ]; then
  echo "Could not resolve latest VYNX release tag." >&2
  exit 1
fi

ARCHIVE="vynx-${TAG}-${TARGET}.tar.gz"
URL="https://github.com/${REPO}/releases/download/${TAG}/${ARCHIVE}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading VYNX ${TAG} (${TARGET})..."
curl -fsSL -o "${TMP_DIR}/${ARCHIVE}" "$URL"
tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "$TMP_DIR"

mkdir -p "$INSTALL_DIR"
STAGE="${TMP_DIR}/vynx-${TAG}-${TARGET}"
install -m 755 "${STAGE}/vynx" "${INSTALL_DIR}/vynx"
install -m 755 "${STAGE}/vynx-studio" "${INSTALL_DIR}/vynx-studio"

echo "Installed VYNX ${TAG} to ${INSTALL_DIR}"
case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *) echo "Add to your PATH: export PATH=\"${INSTALL_DIR}:\$PATH\"" ;;
esac
