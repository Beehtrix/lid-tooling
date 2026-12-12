#!/usr/bin/env bash
# Install lidc, and optionally lid-mcp and lid-lsp, from the latest GitHub release.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.sh | bash
#   curl -fsSL https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.sh | bash -s -- --mcp
#   curl -fsSL https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.sh | bash -s -- --mcp --lsp
#
# Flags:
#   --mcp        Also install lid-mcp (MCP server for AI agents)
#   --lsp        Also install lid-lsp (language server, used by the Orca plugin)
#   --dir DIR    Install to DIR instead of /usr/local/bin
#   --version V  Install a specific version tag (e.g. v0.2.3)
#
# Each binary is checked against the .sha256 file published next to it in the
# release. Every requested binary is downloaded and checked before any is
# installed: a missing or mismatched checksum for any of them stops the install
# before anything is copied into the install directory.

set -euo pipefail

INSTALL_MCP=false
INSTALL_LSP=false
INSTALL_DIR="/usr/local/bin"
VERSION=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --mcp)     INSTALL_MCP=true; shift ;;
    --lsp)     INSTALL_LSP=true; shift ;;
    --dir)     INSTALL_DIR="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    *)         echo "Unknown flag: $1" >&2; exit 1 ;;
  esac
done

# ── Detect platform ──────────────────────────────────────────────────────────

OS="$(uname -s)"
ARCH="$(uname -m)"

case "${OS}-${ARCH}" in
  Darwin-arm64)  TARGET="aarch64-apple-darwin" ;;
  Darwin-x86_64) TARGET="x86_64-apple-darwin" ;;
  Linux-x86_64)  TARGET="x86_64-unknown-linux-gnu" ;;
  Linux-aarch64) TARGET="aarch64-unknown-linux-gnu" ;;
  *) echo "Unsupported platform: ${OS}-${ARCH}" >&2; exit 1 ;;
esac

# ── Checksum tool ───────────────────────────────────────────────────────────

if command -v sha256sum >/dev/null 2>&1; then
  SHA256=(sha256sum)
elif command -v shasum >/dev/null 2>&1; then
  SHA256=(shasum -a 256)
else
  echo "Neither sha256sum nor shasum was found; cannot verify the download." >&2
  exit 1
fi

# ── Resolve version ──────────────────────────────────────────────────────────

if [[ -z "$VERSION" ]]; then
  VERSION="$(curl -fsSL "https://api.github.com/repos/EtaCassiopeia/lid-tooling/releases/latest" \
    | grep '"tag_name"' | sed 's/.*"tag_name": *"\([^"]*\)".*/\1/')"
fi

echo "Installing lid-tooling ${VERSION} for ${TARGET}"

BASE_URL="https://github.com/EtaCassiopeia/lid-tooling/releases/download/${VERSION}"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

# Fail unless $1 matches the digest in $2, a sha256sum-style checksum file
# ("<hex>  <name>", or "<hex> *<name>" from the Windows build).
verify() {
  local file="$1" sums="$2" asset="$3" expected actual
  expected="$(awk 'NR == 1 { print tolower($1) }' "$sums")"
  if [[ ! "$expected" =~ ^[0-9a-f]{64}$ ]]; then
    echo "Malformed checksum file for ${asset}" >&2
    exit 1
  fi
  actual="$("${SHA256[@]}" "$file" | awk '{ print tolower($1) }')"
  if [[ "$actual" != "$expected" ]]; then
    echo "Checksum mismatch for ${asset}: expected ${expected}, got ${actual}" >&2
    exit 1
  fi
}

# Download $1 into $TMP and check it; nothing is installed yet.
fetch_bin() {
  local name="$1"
  local asset="${name}-${TARGET}"
  echo "  → ${name}"
  curl -fsSL "${BASE_URL}/${asset}" -o "${TMP}/${name}"
  curl -fsSL "${BASE_URL}/${asset}.sha256" -o "${TMP}/${name}.sha256"
  verify "${TMP}/${name}" "${TMP}/${name}.sha256" "$asset"
}

install_bin() {
  local name="$1"
  chmod +x "${TMP}/${name}"
  if [[ -w "$INSTALL_DIR" ]]; then
    mv "${TMP}/${name}" "${INSTALL_DIR}/${name}"
  else
    sudo mv "${TMP}/${name}" "${INSTALL_DIR}/${name}"
  fi
}

BINS=(lidc)
if $INSTALL_MCP; then BINS+=(lid-mcp); fi
if $INSTALL_LSP; then BINS+=(lid-lsp); fi

# All or nothing: every binary is downloaded and verified before any is
# installed, so a failed check never leaves a new lidc beside an old lid-mcp.
for name in "${BINS[@]}"; do fetch_bin "$name"; done
mkdir -p "$INSTALL_DIR"
for name in "${BINS[@]}"; do install_bin "$name"; done

echo ""
echo "Done!  Try:  lidc --version"
if $INSTALL_MCP; then echo "         and:  lid-mcp --help"; fi
