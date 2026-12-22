#!/usr/bin/env bash
# ==============================================================================
# YUTANI WAYLAND DISPLAY PROFILER — UNINSTALLER FOR NOBARA / FEDORA LINUX
# ==============================================================================

set -euo pipefail

APP_ID="yutani.calibration"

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
else
    REAL_USER="$(id -un)"
    REAL_HOME="${HOME}"
    REAL_UID="$(id -u)"
fi

run_as_real_user() {
    if [[ "$IS_ROOT" -eq 1 ]] && [[ "$REAL_USER" != "root" ]]; then
        sudo -u "$REAL_USER" env \
            HOME="$REAL_HOME" \
            USER="$REAL_USER" \
            LOGNAME="$REAL_USER" \
            XDG_RUNTIME_DIR="/run/user/${REAL_UID}" \
            DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/${REAL_UID}/bus" \
            "$@"
    else
        "$@"
    fi
}

DESKTOP_DIR=""
if command -v xdg-user-dir >/dev/null 2>&1; then
    DESKTOP_DIR="$(run_as_real_user xdg-user-dir DESKTOP 2>/dev/null || true)"
fi
if [[ -z "$DESKTOP_DIR" ]] || [[ "$DESKTOP_DIR" == "$REAL_HOME" ]] || [[ "$DESKTOP_DIR" == "${REAL_HOME}/" ]]; then
    DESKTOP_DIR="${REAL_HOME}/Desktop"
fi

echo "> Removing user-local Yutani files for ${REAL_USER}..."
run_as_real_user rm -f "${REAL_HOME}/.local/bin/yutani"
run_as_real_user rm -f "${REAL_HOME}/.local/share/applications/${APP_ID}.desktop"
run_as_real_user rm -f "${REAL_HOME}/.local/share/applications/yutani.desktop"
run_as_real_user rm -f "${REAL_HOME}/.local/share/icons/hicolor/scalable/apps/yutani.svg"
run_as_real_user rm -f "${REAL_HOME}/.local/share/icons/hicolor/scalable/apps/${APP_ID}.svg"
for sz in 256 128 64 48; do
    run_as_real_user rm -f "${REAL_HOME}/.local/share/icons/hicolor/${sz}x${sz}/apps/yutani.png"
    run_as_real_user rm -f "${REAL_HOME}/.local/share/icons/hicolor/${sz}x${sz}/apps/${APP_ID}.png"
done
run_as_real_user rm -f "${REAL_HOME}/.local/share/pixmaps/yutani.png"
run_as_real_user rm -f "${REAL_HOME}/.local/share/pixmaps/${APP_ID}.png"
run_as_real_user rm -f "${DESKTOP_DIR}/${APP_ID}.desktop"
run_as_real_user rm -f "${DESKTOP_DIR}/yutani.desktop"
run_as_real_user rm -f "${REAL_HOME}/Desktop/${APP_ID}.desktop"
run_as_real_user rm -f "${REAL_HOME}/Desktop/yutani.desktop"

if [[ -f "/usr/local/bin/yutani" ]] || [[ -f "/usr/share/applications/${APP_ID}.desktop" ]] || [[ -f "/etc/udev/rules.d/60-yutani-colorimeters.rules" ]] || [[ -f "/etc/udev/rules.d/60-yutani-spyder.rules" ]]; then
    echo "> Removing system-wide Yutani files & udev rules..."
    $SUDO_CMD rm -f "/usr/local/bin/yutani"
    $SUDO_CMD rm -f "/usr/share/applications/${APP_ID}.desktop"
    $SUDO_CMD rm -f "/usr/share/applications/yutani.desktop"
    $SUDO_CMD rm -f "/usr/share/icons/hicolor/scalable/apps/yutani.svg"
    $SUDO_CMD rm -f "/usr/share/icons/hicolor/scalable/apps/${APP_ID}.svg"
    for sz in 256 128 64 48; do
        $SUDO_CMD rm -f "/usr/share/icons/hicolor/${sz}x${sz}/apps/yutani.png"
        $SUDO_CMD rm -f "/usr/share/icons/hicolor/${sz}x${sz}/apps/${APP_ID}.png"
    done
    $SUDO_CMD rm -f "/usr/share/pixmaps/yutani.png"
    $SUDO_CMD rm -f "/usr/share/pixmaps/${APP_ID}.png"
    $SUDO_CMD rm -f "/etc/udev/rules.d/60-yutani-colorimeters.rules" "/etc/udev/rules.d/60-yutani-spyder.rules"
    $SUDO_CMD rm -f "/root/.local/bin/yutani" \
                    "/root/.local/share/applications/${APP_ID}.desktop" \
                    "/root/.local/share/applications/yutani.desktop" || true
    if command -v udevadm >/dev/null 2>&1; then
        $SUDO_CMD udevadm control --reload-rules || true
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        $SUDO_CMD update-desktop-database "/usr/share/applications" >/dev/null 2>&1 || true
    fi
fi

run_as_real_user rm -f "${REAL_HOME}/.cache/icon-cache.kcache" || true
if command -v kbuildsycoca6 >/dev/null 2>&1; then
    run_as_real_user kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
elif command -v kbuildsycoca5 >/dev/null 2>&1; then
    run_as_real_user kbuildsycoca5 --noincremental >/dev/null 2>&1 || true
fi

echo "> Yutani uninstalled cleanly. (Generated ICC profiles in ~/.local/share/icc were preserved.)"
