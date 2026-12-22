#!/usr/bin/env bash
# ==============================================================================
# YUTANI WAYLAND DISPLAY PROFILER — UNIVERSAL LINUX INSTALLER
# ==============================================================================
# Installs a pre-built (or locally compiled) Yutani binary, SVG/PNG icons,
# FreeDesktop .desktop launcher, and USB/HID colorimeter udev rules across
# Rocky Linux, Fedora/Nobara/Bazzite, Ubuntu/Debian, Arch/CachyOS, and openSUSE.
#
# Usage:
#   ./install.sh [OPTIONS]
#
# Options:
#   --system    Install system-wide to /usr/local & /usr/share + udev rules (default)
#   --user      Install user-local only (~/.local) without sudo (ideal for Bazzite/Silverblue)
#   --no-udev   Skip installing /etc/udev/rules.d/60-yutani-colorimeters.rules
#   -h, --help  Show this help message
# ==============================================================================

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_ID="yutani.calibration"
BIN_NAME="yutani"

SYSTEM_INSTALL=1
INSTALL_UDEV=1

for arg in "$@"; do
    case "$arg" in
        --system) SYSTEM_INSTALL=1 ;;
        --user)
            SYSTEM_INSTALL=0
            INSTALL_UDEV=0
            ;;
        --no-udev) INSTALL_UDEV=0 ;;
        -h|--help)
            sed -n '2,18p' "${BASH_SOURCE[0]}"
            exit 0
            ;;
        *)
            echo "[!] Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
    SUDO_CMD=""
else
    SUDO_CMD="sudo"
fi

# Locate binary: pre-built release archive (./yutani) or local cargo build (./target/release/yutani)
if [[ -x "${SCRIPT_DIR}/${BIN_NAME}" ]]; then
    SOURCE_BIN="${SCRIPT_DIR}/${BIN_NAME}"
elif [[ -x "${SCRIPT_DIR}/target/release/${BIN_NAME}" ]]; then
    SOURCE_BIN="${SCRIPT_DIR}/target/release/${BIN_NAME}"
else
    echo "[!] Could not find compiled '${BIN_NAME}' binary next to install.sh or in target/release/." >&2
    echo "    Run 'cargo build --release' first, or download a pre-built release archive." >&2
    exit 1
fi

if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
    BIN_DIR="/usr/local/bin"
    APP_DIR="/usr/share/applications"
    ICON_BASE="/usr/share/icons/hicolor"
    PRIV_CMD="$SUDO_CMD"
else
    BIN_DIR="${HOME}/.local/bin"
    APP_DIR="${HOME}/.local/share/applications"
    ICON_BASE="${HOME}/.local/share/icons/hicolor"
    PRIV_CMD=""
fi

TARGET_BIN="${BIN_DIR}/${BIN_NAME}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "> Installing binary to ${TARGET_BIN}..."
$PRIV_CMD install -d -m 0755 "$BIN_DIR" "$APP_DIR" "${ICON_BASE}/scalable/apps"
$PRIV_CMD install -m 0755 "$SOURCE_BIN" "$TARGET_BIN"

echo "> Installing SVG and multi-resolution PNG icons..."
$PRIV_CMD install -m 0644 "${SCRIPT_DIR}/assets/yutani.svg" "${ICON_BASE}/scalable/apps/yutani.svg"
$PRIV_CMD install -m 0644 "${SCRIPT_DIR}/assets/yutani.svg" "${ICON_BASE}/scalable/apps/${APP_ID}.svg"

for sz in 256 128 64 48; do
    ICON_SZ_DIR="${ICON_BASE}/${sz}x${sz}/apps"
    TMP_PNG="${TMP_DIR}/yutani-${sz}.png"
    "$SOURCE_BIN" export-icon --output "$TMP_PNG" --size "$sz" >/dev/null
    $PRIV_CMD install -d -m 0755 "$ICON_SZ_DIR"
    $PRIV_CMD install -m 0644 "$TMP_PNG" "${ICON_SZ_DIR}/yutani.png"
    $PRIV_CMD install -m 0644 "$TMP_PNG" "${ICON_SZ_DIR}/${APP_ID}.png"
done

if [[ "$TARGET_BIN" == *" "* ]]; then
    EXEC_LINE="\"${TARGET_BIN}\""
else
    EXEC_LINE="${TARGET_BIN}"
fi

TMP_DESKTOP="${TMP_DIR}/${APP_ID}.desktop"
while IFS= read -r line || [[ -n "$line" ]]; do
    if [[ "$line" == "Exec=yutani" ]]; then
        printf 'Exec=%s\n' "$EXEC_LINE"
    else
        printf '%s\n' "$line"
    fi
done < "${SCRIPT_DIR}/assets/${APP_ID}.desktop" > "$TMP_DESKTOP"
echo "> Installing FreeDesktop launcher to ${APP_DIR}/${APP_ID}.desktop..."
$PRIV_CMD install -m 0644 "$TMP_DESKTOP" "${APP_DIR}/${APP_ID}.desktop"

if [[ "$INSTALL_UDEV" -eq 1 ]]; then
    UDEV_DEST="/etc/udev/rules.d/60-yutani-colorimeters.rules"
    echo "> Installing USB/HID colorimeter udev rules to ${UDEV_DEST}..."
    $SUDO_CMD rm -f "/etc/udev/rules.d/60-yutani-spyder.rules"
    $SUDO_CMD install -m 0644 "${SCRIPT_DIR}/assets/60-yutani-colorimeters.rules" "$UDEV_DEST"
    if command -v restorecon >/dev/null 2>&1; then
        $SUDO_CMD restorecon -F "$UDEV_DEST" >/dev/null 2>&1 || true
    fi
    if command -v udevadm >/dev/null 2>&1; then
        $SUDO_CMD udevadm control --reload-rules || true
        $SUDO_CMD udevadm trigger --subsystem-match=usb --subsystem-match=hidraw || true
    fi
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    $PRIV_CMD update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    $PRIV_CMD gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
fi

mkdir -p "${HOME}/.local/share/icc"

echo ""
echo "Yutani installed cleanly to ${TARGET_BIN}."
if [[ "$INSTALL_UDEV" -eq 1 ]]; then
    echo "Unplug and replug your colorimeter if it was connected during installation."
fi
