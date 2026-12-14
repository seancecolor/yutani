%global debug_package %{nil}

Name:           yutani
Version:        %{yutani_version}
Release:        1%{?dist}
Summary:        Wayland-native display profiler and 3x1024 VCGT ICC generator
License:        Apache-2.0
URL:            https://github.com/seancecolor/yutani
Recommends:     colord

%description
Yutani is a standalone, Wayland-native monitor calibration and 3x1024 VCGT ICC
profiling tool written in Rust for Linux. It drives USB/HID colorimeters
directly over libusb with no ArgyllCMS or X11 dependencies, and includes 24
built-in colorist display presets, Linux DRM EDID monitor auto-detection, live
OSD whitepoint alignment, CIEDE2000 post-ICC verification, and closed-loop
multi-pass VCGT refinement.

%install
install -Dm0755 %{_sourcedir}/yutani %{buildroot}%{_bindir}/yutani
install -Dm0644 %{_sourcedir}/yutani.calibration.desktop %{buildroot}%{_datadir}/applications/yutani.calibration.desktop
install -Dm0644 %{_sourcedir}/yutani.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/yutani.svg
install -Dm0644 %{_sourcedir}/yutani.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/yutani.calibration.svg
install -Dm0644 %{_sourcedir}/60-yutani-colorimeters.rules %{buildroot}%{_udevrulesdir}/60-yutani-colorimeters.rules

for sz in 256 128 64 48; do
    install -Dm0644 %{_sourcedir}/yutani-${sz}.png %{buildroot}%{_datadir}/icons/hicolor/${sz}x${sz}/apps/yutani.png
    install -Dm0644 %{_sourcedir}/yutani-${sz}.png %{buildroot}%{_datadir}/icons/hicolor/${sz}x${sz}/apps/yutani.calibration.png
done

%post
if command -v udevadm >/dev/null 2>&1; then
    udevadm control --reload-rules >/dev/null 2>&1 || true
    udevadm trigger --subsystem-match=usb --subsystem-match=hidraw >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database %{_datadir}/applications >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t %{_datadir}/icons/hicolor >/dev/null 2>&1 || true
fi

%postun
if command -v udevadm >/dev/null 2>&1; then
    udevadm control --reload-rules >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database %{_datadir}/applications >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t %{_datadir}/icons/hicolor >/dev/null 2>&1 || true
fi

%files
%{_bindir}/yutani
%{_datadir}/applications/yutani.calibration.desktop
%{_datadir}/icons/hicolor/scalable/apps/yutani.svg
%{_datadir}/icons/hicolor/scalable/apps/yutani.calibration.svg
%{_datadir}/icons/hicolor/*/apps/yutani.png
%{_datadir}/icons/hicolor/*/apps/yutani.calibration.png
%{_udevrulesdir}/60-yutani-colorimeters.rules
