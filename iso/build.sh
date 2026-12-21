#!/usr/bin/env bash
# Build Nonix ISO
# Requires: archiso (or artix-archiso), base-devel, squashfs-tools
# Run as root: sudo ./build.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(dirname "$SCRIPT_DIR")"
WORK_DIR="/tmp/nonix-build"
OUT_DIR="${REPO_DIR}/out"
REPO_PKG_DIR="/tmp/nonix-repo"

RED='\033[0;31m'
NC='\033[0m'

log() { echo -e "${RED}[NONIX]${NC} $*"; }

# --- Step 1: Build Nonix Rust binaries ---
log "Building Nonix components..."
cd "$REPO_DIR"
cargo build --release \
    -p veryon \
    -p veryon-greeter \
    -p veryon-settings \
    -p veryon-network \
    -p veryon-polkit \
    -p nonix-store \
    -p nonix-welcome \
    -p nonix-backup \
    -p nonix-drivers \
    -p nonixinstall

# --- Step 2: Stage binaries into airootfs ---
log "Staging binaries..."
BINS_SRC="${REPO_DIR}/target/release"
BINS_DST="${SCRIPT_DIR}/airootfs/usr/bin"

for bin in veryon veryonctl veryon-greeter veryon-settings veryon-network veryon-polkit \
           nonix-store nonix-welcome nonix-backup nonix-drivers nonixinstall; do
    if [ -f "${BINS_SRC}/${bin}" ]; then
        cp "${BINS_SRC}/${bin}" "${BINS_DST}/${bin}"
        chmod 755 "${BINS_DST}/${bin}"
        log "  Staged: ${bin}"
    else
        log "  Warning: ${bin} not found in release build"
    fi
done

# --- Step 3: Stage config files ---
log "Staging config files..."

# Desktop entries
cp "${REPO_DIR}/packaging/veryon.desktop" \
   "${SCRIPT_DIR}/airootfs/usr/share/applications/" 2>/dev/null || true
cp "${REPO_DIR}/packaging/veryon-settings.desktop" \
   "${SCRIPT_DIR}/airootfs/usr/share/applications/" 2>/dev/null || true
cp "${REPO_DIR}/packaging/veryon-network.desktop" \
   "${SCRIPT_DIR}/airootfs/usr/share/applications/" 2>/dev/null || true

# --- Step 4: Build ISO ---
log "Building ISO..."
rm -rf "$WORK_DIR"
mkdir -p "$WORK_DIR" "$OUT_DIR"

# Use mkarchiso if available, fall back to manual squashfs
if command -v mkarchiso &>/dev/null; then
    mkarchiso -v -w "$WORK_DIR" -o "$OUT_DIR" "$SCRIPT_DIR"
else
    log "mkarchiso not found. Install archiso package."
    log "On Artix: sudo pacman -S artix-archiso"
    exit 1
fi

log "ISO built: $(ls -1 "${OUT_DIR}"/nonix-*.iso 2>/dev/null | tail -1)"
log "Done."
