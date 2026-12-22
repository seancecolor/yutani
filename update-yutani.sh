#!/usr/bin/env bash
# ==============================================================================
# YUTANI WAYLAND DISPLAY PROFILER — SOURCE UPDATER
# ==============================================================================
# Thin wrapper around install-yutani.sh --update: pulls fast-forward git updates,
# rebuilds the locked release binary, and updates the installed binary/icons/launcher
# in-place. Preserves existing udev rules and generated ICC profiles.
#
# Usage:
#   ./update-yutani.sh [EXTRA install-yutani.sh OPTIONS]
# ==============================================================================

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [[ ! -x "${SCRIPT_DIR}/install-yutani.sh" ]]; then
    echo "[!] Error: ${SCRIPT_DIR}/install-yutani.sh not found or not executable." >&2
    exit 1
fi

exec "${SCRIPT_DIR}/install-yutani.sh" --update "$@"
