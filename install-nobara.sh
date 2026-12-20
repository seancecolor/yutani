#!/usr/bin/env bash
# ==============================================================================
# YUTANI WAYLAND DISPLAY PROFILER v1.1.1 — NOBARA / FEDORA LINUX INSTALLER
# ==============================================================================
# Builds and installs the Yutani binary, multi-size CRT Amber icons, KDE Plasma /
# Wayland .desktop launcher, Desktop shortcut, and USB colorimeter udev rules.
# Works cleanly whether invoked as `./install-nobara.sh` or `sudo ./install-nobara.sh`.
#
# Usage:
#   ./install-nobara.sh [OPTIONS]
#
# Options:
#   --update                 Pull latest git changes, rebuild, and update binary in-place
#   --system                 Install system-wide to /usr/local & /usr/share (default)
#   --user                   Install user-local only (~/.local) without sudo
#   --no-deps                Skip checking/installing Nobara dnf build packages
#   --no-udev                Skip installing /etc/udev/rules.d/60-yutani-colorimeters.rules
#   --no-desktop-shortcut    Do not place a clickable launcher icon on ~/Desktop
#   --no-build, --skip-build Use existing target/release/yutani without cargo build
#   -h, --help               Show this help message
# ==============================================================================

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_ID="yutani.calibration"
BIN_NAME="yutani"
VERSION="$(awk -F'"' '/^version *=/ { print $2; exit }' "${SCRIPT_DIR}/Cargo.toml" 2>/dev/null || echo "1.1.1")"

UPDATE_MODE=0
SYSTEM_INSTALL=1
INSTALL_DEPS=1
INSTALL_UDEV=1
DESKTOP_SHORTCUT=1
SKIP_BUILD=0

for arg in "$@"; do
    case "$arg" in
        --update|-u)
            UPDATE_MODE=1
            ;;
        --system)
            SYSTEM_INSTALL=1
            ;;
        --user)
            SYSTEM_INSTALL=0
            INSTALL_DEPS=0
            INSTALL_UDEV=0
            ;;
        --no-deps)
            INSTALL_DEPS=0
            ;;
        --no-udev)
            INSTALL_UDEV=0
            ;;
        --no-desktop-shortcut)
            DESKTOP_SHORTCUT=0
            ;;
        --no-build|--skip-build)
            SKIP_BUILD=1
            ;;
        -h|--help)
            sed -n '2,22p' "${BASH_SOURCE[0]}"
            exit 0
            ;;
        *)
            echo "[!] Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

# Detect privilege context and resolve the real desktop user even when invoked via `sudo`
if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
    IS_ROOT=1
    SUDO_CMD=""
else
    IS_ROOT=0
    SUDO_CMD="sudo"
fi

if [[ "$IS_ROOT" -eq 1 ]] && [[ -n "${SUDO_USER:-}" ]] && [[ "${SUDO_USER}" != "root" ]]; then
    REAL_USER="${SUDO_USER}"
    REAL_HOME="$(getent passwd "${REAL_USER}" | cut -d: -f6 || true)"
    if [[ -z "$REAL_HOME" ]]; then
        REAL_HOME="/home/${REAL_USER}"
    fi
    REAL_UID="$(id -u "${REAL_USER}")"
    REAL_GID="$(id -g "${REAL_USER}")"
else
    REAL_USER="$(id -un)"
    REAL_HOME="${HOME}"
    REAL_UID="$(id -u)"
    REAL_GID="$(id -g)"
fi

# Preserve rustup (~/.cargo/bin) in PATH even when invoked under `sudo`
if [[ -d "${REAL_HOME}/.cargo/bin" ]] && [[ ":${PATH}:" != *":${REAL_HOME}/.cargo/bin:"* ]]; then
    export PATH="${REAL_HOME}/.cargo/bin:${PATH}"
fi

run_as_real_user() {
    if [[ "$IS_ROOT" -eq 1 ]] && [[ "$REAL_USER" != "root" ]]; then
        sudo -u "$REAL_USER" env \
            HOME="$REAL_HOME" \
            USER="$REAL_USER" \
            LOGNAME="$REAL_USER" \
            PATH="$PATH" \
            XDG_RUNTIME_DIR="/run/user/${REAL_UID}" \
            DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/${REAL_UID}/bus" \
            "$@"
    else
        "$@"
    fi
}

# Auto-detect pre-built release tarball (no Cargo.toml, pre-built ./yutani present)
PREBUILT_MODE=0
if [[ ! -f "${SCRIPT_DIR}/Cargo.toml" ]] && [[ -x "${SCRIPT_DIR}/${BIN_NAME}" ]]; then
    PREBUILT_MODE=1
    SKIP_BUILD=1
fi

# In --update mode, skip dnf/udev steps if current udev rule is already installed
if [[ "$UPDATE_MODE" -eq 1 ]]; then
    INSTALL_DEPS=0
    if [[ -f "/etc/udev/rules.d/60-yutani-colorimeters.rules" ]]; then
        INSTALL_UDEV=0
    fi
fi

amber=$'\033[38;2;255;180;40m'
cyan=$'\033[38;2;90;235;190m'
reset=$'\033[0m'

echo "${amber}========================================================================${reset}"
echo "${amber}  Y U T A N I   W A Y L A N D   //   NOBARA LINUX INSTALLER (v${VERSION})  ${reset}"
echo "${amber}========================================================================${reset}"
echo "  Target User : ${REAL_USER} (${REAL_HOME})"

# ------------------------------------------------------------------------------
# 0. Git Pull (when invoked with --update)
# ------------------------------------------------------------------------------
if [[ "$UPDATE_MODE" -eq 1 ]] && [[ -d "${SCRIPT_DIR}/.git" ]]; then
    echo "${amber}> Pulling latest updates from git repository...${reset}"
    run_as_real_user git -C "$SCRIPT_DIR" pull --ff-only
    VERSION="$(awk -F'"' '/^version *=/ { print $2; exit }' "${SCRIPT_DIR}/Cargo.toml" 2>/dev/null || echo "$VERSION")"
    echo "${cyan}> Updated source tree to Yutani v${VERSION}.${reset}"
fi

# ------------------------------------------------------------------------------
# 1. Check / Install Nobara & Fedora DNF Build + Runtime Dependencies
# ------------------------------------------------------------------------------
if [[ "$INSTALL_DEPS" -eq 1 ]] && command -v dnf >/dev/null 2>&1; then
    if [[ "$PREBUILT_MODE" -eq 1 ]]; then
        REQUIRED_PKGS=(
            libusb1
            lcms2
            colord
        )
    else
        REQUIRED_PKGS=(
            gcc
            pkgconf-pkg-config
            systemd-devel
            libusb1-devel
            hidapi-devel
            lcms2-devel
            wayland-devel
            libxkbcommon-devel
            mesa-libEGL-devel
            colord
        )
        if ! command -v cargo >/dev/null 2>&1; then
            REQUIRED_PKGS+=(cargo rust)
        fi
    fi

    MISSING_PKGS=()
    for pkg in "${REQUIRED_PKGS[@]}"; do
        if ! rpm -q "$pkg" >/dev/null 2>&1; then
            MISSING_PKGS+=("$pkg")
        fi
    done

    if [[ "${#MISSING_PKGS[@]}" -gt 0 ]]; then
        echo "${amber}> Installing missing Nobara/Fedora packages via dnf: ${MISSING_PKGS[*]}${reset}"
        $SUDO_CMD dnf install -y "${MISSING_PKGS[@]}"
    else
        echo "${cyan}> All Nobara/Fedora native libraries and toolchains verified.${reset}"
    fi
fi

# ------------------------------------------------------------------------------
# 2. Build Release Binary (as real user so target/ is not root-owned)
# ------------------------------------------------------------------------------
cd "$SCRIPT_DIR"
if [[ "$SKIP_BUILD" -eq 0 ]]; then
    if ! command -v cargo >/dev/null 2>&1; then
        echo "[!] Error: 'cargo' not found in PATH. Install rustup or run without --no-deps." >&2
        exit 1
    fi
    echo "${amber}> Compiling Yutani v${VERSION} (release profile)...${reset}"
    # Fix ownership of target/ if a previous sudo build left root-owned artifacts
    if [[ "$IS_ROOT" -eq 1 ]] && [[ "$REAL_USER" != "root" ]] && [[ -d "${SCRIPT_DIR}/target" ]]; then
        chown -R "${REAL_UID}:${REAL_GID}" "${SCRIPT_DIR}/target" || true
    fi
    run_as_real_user cargo build --release
fi

if [[ "$PREBUILT_MODE" -eq 1 ]]; then
    RELEASE_BIN="${SCRIPT_DIR}/${BIN_NAME}"
    echo "${cyan}> Detected pre-built release archive — installing ${RELEASE_BIN} directly.${reset}"
elif [[ -f "${SCRIPT_DIR}/target/release/${BIN_NAME}" ]]; then
    RELEASE_BIN="${SCRIPT_DIR}/target/release/${BIN_NAME}"
elif [[ -x "${SCRIPT_DIR}/${BIN_NAME}" ]]; then
    RELEASE_BIN="${SCRIPT_DIR}/${BIN_NAME}"
else
    RELEASE_BIN="${SCRIPT_DIR}/target/release/${BIN_NAME}"
fi
if [[ ! -f "$RELEASE_BIN" ]]; then
    echo "[!] Error: Release binary not found at ${RELEASE_BIN}" >&2
    exit 1
fi

# ------------------------------------------------------------------------------
# 3. Install Binary, SVG/PNG Icons, App Menu Launcher, and Desktop Shortcut
# ------------------------------------------------------------------------------
if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
    BIN_DIR="/usr/local/bin"
    APP_DIR="/usr/share/applications"
    ICON_BASE="/usr/share/icons/hicolor"
    PIXMAPS_DIR="/usr/share/pixmaps"
    PRIV_CMD="$SUDO_CMD"
else
    BIN_DIR="${REAL_HOME}/.local/bin"
    APP_DIR="${REAL_HOME}/.local/share/applications"
    ICON_BASE="${REAL_HOME}/.local/share/icons/hicolor"
    PIXMAPS_DIR="${REAL_HOME}/.local/share/pixmaps"
    PRIV_CMD=""
fi

TARGET_BIN="${BIN_DIR}/${BIN_NAME}"
SCALABLE_ICON_DIR="${ICON_BASE}/scalable/apps"
PNG256_ICON_DIR="${ICON_BASE}/256x256/apps"

TMP_WORK_DIR="$(mktemp -d)"
chmod 0755 "$TMP_WORK_DIR"
trap 'rm -rf "$TMP_WORK_DIR"' EXIT

echo "${amber}> Installing binary to ${TARGET_BIN}...${reset}"
if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
    $PRIV_CMD install -d -m 0755 "$BIN_DIR" "$APP_DIR" "$SCALABLE_ICON_DIR" "$PIXMAPS_DIR"
    $PRIV_CMD install -m 0755 "$RELEASE_BIN" "$TARGET_BIN"
else
    run_as_real_user mkdir -p "$BIN_DIR" "$APP_DIR" "$SCALABLE_ICON_DIR" "$PIXMAPS_DIR"
    run_as_real_user install -m 0755 "$RELEASE_BIN" "$TARGET_BIN"
fi

echo "${amber}> Installing scalable vector & multi-resolution PNG icons to ${ICON_BASE}...${reset}"
if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
    $PRIV_CMD install -m 0644 "${SCRIPT_DIR}/assets/yutani.svg" "${SCALABLE_ICON_DIR}/yutani.svg"
    $PRIV_CMD install -m 0644 "${SCRIPT_DIR}/assets/yutani.svg" "${SCALABLE_ICON_DIR}/${APP_ID}.svg"
else
    run_as_real_user install -m 0644 "${SCRIPT_DIR}/assets/yutani.svg" "${SCALABLE_ICON_DIR}/yutani.svg"
    run_as_real_user install -m 0644 "${SCRIPT_DIR}/assets/yutani.svg" "${SCALABLE_ICON_DIR}/${APP_ID}.svg"
    if [[ ! -f "${ICON_BASE}/index.theme" ]] && [[ -f "/usr/share/icons/hicolor/index.theme" ]]; then
        run_as_real_user cp "/usr/share/icons/hicolor/index.theme" "${ICON_BASE}/index.theme" || true
    fi
fi

# Generate crisp raster PNG icons directly via the built-in Yutani icon exporter
for sz in 256 128 64 48; do
    ICON_SZ_DIR="${ICON_BASE}/${sz}x${sz}/apps"
    TMP_PNG="${TMP_WORK_DIR}/yutani-${sz}.png"
    "$RELEASE_BIN" export-icon --output "$TMP_PNG" --size "$sz" >/dev/null
    chmod 0644 "$TMP_PNG"
    if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
        $PRIV_CMD install -d -m 0755 "$ICON_SZ_DIR"
        $PRIV_CMD install -m 0644 "$TMP_PNG" "${ICON_SZ_DIR}/yutani.png"
        $PRIV_CMD install -m 0644 "$TMP_PNG" "${ICON_SZ_DIR}/${APP_ID}.png"
        if [[ "$sz" -eq 256 ]]; then
            $PRIV_CMD install -m 0644 "$TMP_PNG" "${PIXMAPS_DIR}/yutani.png"
            $PRIV_CMD install -m 0644 "$TMP_PNG" "${PIXMAPS_DIR}/${APP_ID}.png"
        fi
    else
        run_as_real_user mkdir -p "$ICON_SZ_DIR"
        run_as_real_user install -m 0644 "$TMP_PNG" "${ICON_SZ_DIR}/yutani.png"
        run_as_real_user install -m 0644 "$TMP_PNG" "${ICON_SZ_DIR}/${APP_ID}.png"
        if [[ "$sz" -eq 256 ]]; then
            run_as_real_user install -m 0644 "$TMP_PNG" "${PIXMAPS_DIR}/yutani.png"
            run_as_real_user install -m 0644 "$TMP_PNG" "${PIXMAPS_DIR}/${APP_ID}.png"
        fi
    fi
done

# Quote Exec binary path only if it contains spaces
if [[ "$TARGET_BIN" == *" "* ]]; then
    EXEC_LINE="\"${TARGET_BIN}\""
else
    EXEC_LINE="${TARGET_BIN}"
fi

TMP_DESKTOP="${TMP_WORK_DIR}/${APP_ID}.desktop"
sed \
    -e "s|^Exec=yutani$|Exec=${EXEC_LINE}|" \
    -e "s|^Icon=yutani$|Icon=${PNG256_ICON_DIR}/yutani.png|" \
    "${SCRIPT_DIR}/assets/${APP_ID}.desktop" > "$TMP_DESKTOP"
chmod 0644 "$TMP_DESKTOP"

echo "${amber}> Installing FreeDesktop launcher to ${APP_DIR}/${APP_ID}.desktop...${reset}"
# Remove any legacy duplicate or stranded launchers so KDE shows one clean entry
if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
    $PRIV_CMD rm -f "/usr/share/applications/yutani.desktop"
    rm -f "${REAL_HOME}/.local/share/applications/yutani.desktop" \
          "${REAL_HOME}/.local/share/applications/${APP_ID}.desktop" || true
    if [[ "$IS_ROOT" -eq 1 ]]; then
        rm -f "/root/.local/bin/yutani" \
              "/root/.local/share/applications/yutani.desktop" \
              "/root/.local/share/applications/${APP_ID}.desktop" || true
    fi
    $PRIV_CMD install -m 0644 "$TMP_DESKTOP" "${APP_DIR}/${APP_ID}.desktop"
else
    run_as_real_user rm -f "${APP_DIR}/yutani.desktop"
    run_as_real_user install -m 0644 "$TMP_DESKTOP" "${APP_DIR}/${APP_ID}.desktop"
fi

# Resolve the real user's Desktop directory and install a trusted, executable shortcut
DESKTOP_FILE=""
if [[ "$DESKTOP_SHORTCUT" -eq 1 ]]; then
    DESKTOP_DIR=""
    if command -v xdg-user-dir >/dev/null 2>&1; then
        DESKTOP_DIR="$(run_as_real_user xdg-user-dir DESKTOP 2>/dev/null || true)"
    fi
    if [[ -z "$DESKTOP_DIR" ]] || [[ "$DESKTOP_DIR" == "$REAL_HOME" ]] || [[ "$DESKTOP_DIR" == "${REAL_HOME}/" ]]; then
        DESKTOP_DIR="${REAL_HOME}/Desktop"
    fi
    run_as_real_user mkdir -p "$DESKTOP_DIR"
    run_as_real_user rm -f "${DESKTOP_DIR}/yutani.desktop"
    DESKTOP_FILE="${DESKTOP_DIR}/${APP_ID}.desktop"
    echo "${amber}> Creating clickable Desktop icon at ${DESKTOP_FILE}...${reset}"
    if [[ "$IS_ROOT" -eq 1 ]] && [[ "$REAL_USER" != "root" ]]; then
        install -o "$REAL_UID" -g "$REAL_GID" -m 0755 "$TMP_DESKTOP" "$DESKTOP_FILE"
    else
        install -m 0755 "$TMP_DESKTOP" "$DESKTOP_FILE"
    fi
    if command -v gio >/dev/null 2>&1; then
        run_as_real_user gio set "$DESKTOP_FILE" metadata::trusted true >/dev/null 2>&1 || true
    fi
fi

# Ensure ~/.local/share/icc exists (owned by real user) for one-click profile installation
run_as_real_user mkdir -p "${REAL_HOME}/.local/share/icc"

# Restore SELinux file contexts on Fedora / Nobara if restorecon is present
if [[ "$SYSTEM_INSTALL" -eq 1 ]] && command -v restorecon >/dev/null 2>&1; then
    $PRIV_CMD restorecon -F "$TARGET_BIN" "${APP_DIR}/${APP_ID}.desktop" >/dev/null 2>&1 || true
    $PRIV_CMD restorecon -R "$ICON_BASE" "$PIXMAPS_DIR" >/dev/null 2>&1 || true
fi

# ------------------------------------------------------------------------------
# 4. Install USB & HID Colorimeter udev Rules (Datacolor, X-Rite, Hughski, HCFR)
# ------------------------------------------------------------------------------
if [[ "$INSTALL_UDEV" -eq 1 ]]; then
    UDEV_DEST="/etc/udev/rules.d/60-yutani-colorimeters.rules"
    echo "${amber}> Installing USB/HID colorimeter udev rules to ${UDEV_DEST}...${reset}"
    $SUDO_CMD rm -f "/etc/udev/rules.d/60-yutani-spyder.rules"
    $SUDO_CMD install -m 0644 "${SCRIPT_DIR}/assets/60-yutani-colorimeters.rules" "$UDEV_DEST"
    if command -v restorecon >/dev/null 2>&1; then
        $SUDO_CMD restorecon -F "$UDEV_DEST" >/dev/null 2>&1 || true
    fi
    if command -v udevadm >/dev/null 2>&1; then
        $SUDO_CMD udevadm control --reload-rules
        for vid in 085c 0765 0971 0670 273f 04db 2799; do
            $SUDO_CMD udevadm trigger --subsystem-match=usb --attr-match="idVendor=${vid}" || true
        done
        $SUDO_CMD udevadm trigger --subsystem-match=hidraw || true
        $SUDO_CMD udevadm trigger --subsystem-match=tty || true
    fi
fi

# ------------------------------------------------------------------------------
# 5. Refresh KDE Plasma 6 / FreeDesktop Icon & Application Caches
# ------------------------------------------------------------------------------
run_as_real_user rm -f "${REAL_HOME}/.cache/icon-cache.kcache" || true
if command -v xdg-desktop-menu >/dev/null 2>&1; then
    if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
        $PRIV_CMD xdg-desktop-menu forceupdate >/dev/null 2>&1 || true
    else
        run_as_real_user xdg-desktop-menu forceupdate >/dev/null 2>&1 || true
    fi
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
        $PRIV_CMD update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
    fi
    if [[ -d "${REAL_HOME}/.local/share/applications" ]]; then
        run_as_real_user update-desktop-database "${REAL_HOME}/.local/share/applications" >/dev/null 2>&1 || true
    fi
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    if [[ "$SYSTEM_INSTALL" -eq 1 ]]; then
        $PRIV_CMD gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
    else
        run_as_real_user gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
    fi
fi
if command -v kbuildsycoca6 >/dev/null 2>&1; then
    run_as_real_user kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
elif command -v kbuildsycoca5 >/dev/null 2>&1; then
    run_as_real_user kbuildsycoca5 --noincremental >/dev/null 2>&1 || true
fi

echo ""
echo "${cyan}========================================================================${reset}"
echo "${cyan}  YUTANI v${VERSION} INSTALLATION COMPLETE                              ${reset}"
echo "${cyan}========================================================================${reset}"
echo "  Binary   : ${TARGET_BIN}"
echo "  Launcher : ${APP_DIR}/${APP_ID}.desktop"
echo "  Icon     : ${PNG256_ICON_DIR}/yutani.png"
if [[ -n "$DESKTOP_FILE" ]] && [[ -f "$DESKTOP_FILE" ]]; then
    echo "  Desktop  : ${DESKTOP_FILE}"
fi
if [[ "$INSTALL_UDEV" -eq 1 ]]; then
    echo "  USB Rule : /etc/udev/rules.d/60-yutani-colorimeters.rules (reloaded)"
fi
echo ""
echo "You can now launch 'Yutani Display Profiler' directly from your Nobara"
echo "Application Launcher, KRunner (Alt+Space), or Desktop icon!"
