<p align="center">
  <img src="assets/yutani.svg" alt="Yutani Display Profiler Icon" width="128" height="128" />
</p>

<h1 align="center">Yutani</h1>

<p align="center">
  <strong>A Wayland-native display profiler &amp; 3&times;1024 VCGT ICC generator in Rust.</strong><br/>
  <em>Building Better Colors.</em>
</p>

<p align="center">
  <img alt="Version" src="https://img.shields.io/badge/version-1.0.6-FFB428?style=flat-square&labelColor=0E0C08" />
  <img alt="License" src="https://img.shields.io/badge/license-Apache--2.0-5AEBB8?style=flat-square&labelColor=0E0C08" />
  <img alt="Platform" src="https://img.shields.io/badge/platform-Linux%20%2F%20Wayland-FFB428?style=flat-square&labelColor=0E0C08" />
  <img alt="Language" src="https://img.shields.io/badge/rust-2021-F54B40?style=flat-square&labelColor=0E0C08" />
</p>

---

**Yutani** is a standalone, Wayland-native monitor calibration and ICC profiling tool built in Rust for Linux (with first-class KDE Plasma 6 / KWin and Nobara/Fedora integration). It drives Datacolor SpyderX-family colorimeters directly over USB via `libusb`—with no ArgyllCMS or X11 dependencies—and renders a retro amber CRT terminal interface (`egui` + `wgpu` on Wayland) to measure, calibrate, and verify OLED and IPS displays.

## Features

- **Native USB Colorimeter Driver (`rusb`)**
  - Independently reimplemented Rust protocol for Datacolor **SpyderX**, **SpyderX2**, and **SpyderPro (2024)** over vendor-class bulk USB (see [`docs/protocol-notes.md`](docs/protocol-notes.md)).
  - Asynchronous background worker thread (`SpyderWorker`) keeps the UI responsive during 714 ms+ optical integration reads.
  - **Cap-on dark-current zeroing (`bcal`)** with stray-light rejection and **adaptive dark-patch averaging** (3-sample averaging on shadow patches where raw counts &le; 35).
- **Precision Patch Generation &amp; OLED Protection**
  - **10-bit/12-bit Spatio-Temporal FRC Dithering**: 4&times;4 Bayer spatial + frame-phase-shifted micro-grid inside the 240&times;240 px sensor aperture eliminates 8-bit quantization error on fractional shadow/shoulder stimuli (`2%`, `4%`, `6%`, `8%`, `15%`, `95%`, `98%`).
  - **Windowed 10% APL Mode**: Prevents Auto Brightness Limiter (ABL) luminance drift on self-emissive OLED and QD-OLED panels.
  - **Three Patch Presets**:
    - **14-Patch Fast**: Black, White, R/G/B primaries, and 9 grayscale steps (`10%–90%`).
    - **33-Patch Precision** *(default)*: Dense shadow toe (`2%–8%`), highlight shoulder (`95%`, `98%`), and 4-step separate R/G/B primary sub-ramps (`20%–80%`).
    - **54-Patch Studio**: Full grayscale + R/G/B sub-ramps + primary/secondary saturation sweeps + 9 ColorChecker reference patches.
- **Color Science &amp; 3&times;1024 VCGT LUT Engine (`lcms2`)**
  - **Target Gamuts**: `ITU-R BT.709 / sRGB (D65)`, `Display P3 (D65)`, and `Native Panel Gamut`.
  - **Target EOTFs**: `ITU-R BT.1886` (with black-level compensation and configurable gamma, default &gamma; 2.40), `Pure Power Law` (e.g. &gamma; 2.20 / 2.40 / 2.60), and `IEC 61966-2-1 sRGB` piecewise.
  - **Monotone PCHIP Curve Inversion**: Uses Fritsch&ndash;Carlson monotone cubic Hermite interpolation with safeguarded Newton&ndash;Raphson inversion, D65 white-balance gain scaling, OLED dark-noise floor snapping (`< 0.08 cd/m²` &rarr; `0.0`), power-law shadow-toe synthesis below the colorimeter dark SNR floor, and smoothstep near-black tapering for zero-black OLEDs.
  - **Closed-Loop Multi-Pass Refinement (`Pass 2+`)**: Composes measured post-ICC verification residuals onto the active `vcgt` LUT (with safety clamping, shadow gating, and double-correction protection) while preserving the original uncalibrated panel primaries in `rXYZ/gXYZ/bXYZ`, outputting dated `_PassN.icc` profiles.
  - **Dated ICC Metadata**: Automatically embeds the `YYYY-MM-DD` creation date in generated ICC filenames and profile description tags.
  - **Optional D65-Neutral 3&times;3 CCMX**: Panel spectral compensation matrices for QD-OLED, PFS/KSF W-LED IPS, and RGB OLED emission spectra.
- **Wayland / KWin Color Management Awareness**
  - Probes per-output KWin ICC state via `kscreen-doctor -o` (and `colormgr`) to warn if an ICC profile is still active before calibration, and guards verification/refinement passes to ensure the target profile is actually loaded.
  - Selectable ICC `rTRC/gTRC/bTRC` modes tailored for KWin Wayland:
    - **sRGB Pass-Through TRC** *(default)*: Writes IEC sRGB into `rTRC/gTRC/bTRC` with KWin sRGB pre-compensation while `vcgt` applies the full target EOTF—guarantees 1:1 shadow pass-through with zero compositor shadow lift in KWin and sRGB-tagged apps.
    - **KWin Direct VCGT**: Parametric &gamma; 2.2 TRC + full target `vcgt`.
    - **Strict Target EOTF TRC**: Writes the target EOTF directly into `rTRC/gTRC/bTRC` so KWin adapts desktop windows onto the reference display curve.
  - One-click installation to `~/.local/share/icc/` and `~/.color/icc/` with automatic `colormgr import-profile` registration, plus native save dialogs (`kdialog` / `zenity`) for `.icc` exports and full diagnostic logs.
- **Live OSD Alignment &amp; Post-ICC Verification**
  - **Live OSD Meter**: Continuous D65 whitepoint and luminance (cd/m&sup2;) deviation bars for tuning monitor hardware brightness and RGB gain controls before profiling.
  - **Post-ICC Verification**: Read-only **19-Patch Fast** (9 grayscale + 5 ColorChecker) or **35-Patch Full** (9 grayscale + 21 saturation &amp; ColorChecker) verification sweeps reporting **CIEDE2000 (&Delta;E00)** chromaticity and luminance accuracy while your profile is active in KWin.
  - **Built-in Telemetry Graphs**: EOTF response curve, CIE 1931 `xy` gamut wireframe, and 3&times;1024 VCGT LUT correction plots.

---

## Supported Hardware

### Colorimeters

| Instrument | USB VID:PID | Protocol | Hardware Verified |
| :--- | :---: | :---: | :---: |
| Datacolor SpyderX | `085c:0a00` | SpyderX | Implemented |
| Datacolor SpyderX2 Elite / Ultra | `085c:0a0a` | SpyderX2 | Verified (FW `5.50`) |
| Datacolor Spyder / SpyderPro (2024) | `085c:0a0b` | SpyderX2 | Verified (FW `6.00`) |

### Built-in Display Presets

Any monitor can be calibrated with Yutani; the built-in display targets configure profile naming, default target luminance, OLED windowed APL behavior, fallback black levels, and optional panel CCMX matrices:

| CLI Key | Display Model | Panel Type | Default Target | Windowed APL |
| :--- | :--- | :--- | :---: | :---: |
| `pa32ucdm` | ASUS ProArt PA32UCDM | 31.5" 4K UHD QD-OLED (240 Hz) | 100 cd/m&sup2; | Enabled |
| `pa279crv` | ASUS ProArt PA279CRV | 27.0" 4K UHD IPS LED (60 Hz) | 120 cd/m&sup2; | Disabled |
| `mq16ahe` | ASUS ZenScreen MQ16AHE | 15.6" FHD Portable OLED (60 Hz) | 100 cd/m&sup2; | Enabled |

---

## Installation

### Nobara / Fedora Linux (Recommended)

The included installer builds the release binary, installs native dependencies via `dnf`, exports multi-size CRT amber icons, sets up the KDE Plasma / FreeDesktop launcher and Desktop shortcut, and installs udev rules for non-root USB access:

```bash
git clone https://github.com/seancecolor/yutani.git
cd yutani
./install-nobara.sh
```

**Installer options:**

```bash
./install-nobara.sh --update               # Pull latest git changes, rebuild, and update in-place
./install-nobara.sh --system               # Install system-wide to /usr/local & /usr/share (default)
./install-nobara.sh --user                 # Install user-local only (~/.local) without sudo
./install-nobara.sh --no-deps              # Skip dnf build dependency checks
./install-nobara.sh --no-udev              # Skip installing /etc/udev/rules.d/60-yutani-spyder.rules
./install-nobara.sh --no-desktop-shortcut  # Do not create a ~/Desktop launcher
./install-nobara.sh --skip-build           # Install existing target/release/yutani without rebuilding
```

To uninstall cleanly (preserving generated ICC profiles in `~/.local/share/icc`):

```bash
./uninstall-nobara.sh
```

### Manual Build (Other Linux Distributions)

#### 1. Install build &amp; runtime dependencies

You will need a Rust toolchain (`cargo` / `rustc`) and the development headers for:
- `libusb-1.0` (`libusb1-devel` / `libusb-1.0-0-dev`)
- `hidapi` (`hidapi-devel` / `libhidapi-dev`)
- `lcms2` (`lcms2-devel` / `liblcms2-dev`)
- `wayland` (`wayland-devel` / `libwayland-dev`)
- `libxkbcommon` (`libxkbcommon-devel` / `libxkbcommon-dev`)
- `EGL` / `wgpu` graphics libraries (`mesa-libEGL-devel` / `libegl1-mesa-dev`)
- `pkg-config` and `libudev` / `systemd-devel`
- Optional runtime utilities: `colord` (`colormgr`), `kdialog` or `zenity` (native file dialogs)

#### 2. Install USB udev rules

Grant non-root desktop session access (`uaccess`) to Datacolor Spyder instruments:

```bash
sudo install -m 0644 assets/60-yutani-spyder.rules /etc/udev/rules.d/60-yutani-spyder.rules
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=usb --attr-match=idVendor=085c
```

Unplug and replug your Spyder colorimeter after installing the rule.

#### 3. Build and run

```bash
cargo build --release
./target/release/yutani
```

---

## Usage

### GUI Mode

Launch **Yutani Display Profiler** from your application launcher or run `yutani` with no arguments:

```bash
yutani
```

#### Recommended Wayland / KDE Plasma Workflow

1. **Disable any active ICC profile**: Open KDE *System Settings &rarr; Display &amp; Monitor* and set **Color Profile** to `None` before measuring (Yutani checks `kscreen-doctor -o` and warns you if a profile is still active).
2. **Warm up the panel**: Allow the display to stabilize for 20&ndash;30 minutes.
3. **Zero dark current (optional)**: Keep the Spyder's lens cap closed and run dark-current calibration (`bcal`) from the console.
4. **Align hardware OSD**: Open **Live OSD Alignment** and adjust your monitor's brightness and RGB gain controls until luminance hits your target (e.g. `100 cd/m²`) and D65 balance bars center.
5. **Run calibration**: Choose your display target, gamut, EOTF, TRC mode, and patch preset (`33-Patch Precision` or `54-Patch Studio`), place the Spyder on the placement reticle, and start the measurement sweep.
6. **Install &amp; activate profile**: Click **Install ICC** in the report screen (installs to `~/.local/share/icc/` and registers with `colord`), then select the new `.icc` profile in KDE *Display &amp; Monitor*.
7. **Verify post-ICC accuracy &amp; refine (optional)**: With the new profile active in KWin, run **Verify Active ICC** (`19-Patch Fast` or `35-Patch Full`) to measure real-world grayscale and ColorChecker **&Delta;E00**, and optionally generate a closed-loop **Pass 2** refinement profile (`_Pass2.icc`) directly from the measured residuals.

### CLI Mode

Yutani also provides diagnostic and spot-profiling subcommands:

```bash
# Scan USB and HID buses for supported colorimeters
yutani detect
yutani detect --all

# Run a full init -> factory_cal -> setup -> measure handshake and hex dump
yutani probe

# Take a spot measurement and generate a baseline ICC profile
yutani calibrate \
  --display pa32ucdm \
  --gamut rec709 \
  --gamma 2.4

# Use pure power-law gamma or IEC sRGB curve, or disable CCMX
yutani calibrate --display pa279crv --gamut p3 --gamma 2.2 --pure-power
yutani calibrate --display mq16ahe --gamut rec709 --srgb --no-ccmx

# Export the built-in Yutani CRT icon as a standalone PNG
yutani export-icon --output yutani-256.png --size 256
```

Set `RUST_LOG=yutani=debug` to enable verbose driver and calibration logging.

---

## Repository Layout

```text
yutani/
├── assets/
│   ├── 60-yutani-spyder.rules      # udev rules for SpyderX / SpyderX2 / SpyderPro (085c)
│   ├── yutani.calibration.desktop  # FreeDesktop / KDE Plasma application launcher
│   └── yutani.svg                  # Scalable CRT amber & CIE gamut icon
├── docs/
│   └── protocol-notes.md           # SpyderX / SpyderX2 / SpyderPro USB protocol documentation
├── src/
│   ├── main.rs                     # CLI entry point (clap) and GUI dispatch
│   ├── gui.rs                      # MU-TH-UR 6000 egui/wgpu UI, FRC patch renderer, graphs & workflows
│   ├── icc.rs                      # BT.1886/EOTF math, PCHIP 3x1024 VCGT solver, CIEDE2000 & lcms2 writer
│   └── driver/
│       ├── mod.rs                  # Device registry and HID/USB detection
│       ├── usb.rs                  # Vendor-class libusb discovery
│       └── spyder.rs               # SpyderX-family protocol driver & async SpyderWorker
├── install-nobara.sh               # Automated Nobara / Fedora installer & updater
└── uninstall-nobara.sh             # Clean uninstaller (preserves ICC profiles)
```

---

## Protocol Notes &amp; Attribution

Yutani's SpyderX-family USB driver is an independent Rust reimplementation documented in [`docs/protocol-notes.md`](docs/protocol-notes.md), informed by publicly documented reverse-engineering notes from the [PsyCalibrator](https://github.com/yangzhangpsy/PsyCalibrator) project and corroborated directly against SpyderX2 (`085c:0a0a`) and SpyderPro 2024 (`085c:0a0b`) hardware. Yutani contains no code from third-party calibration tools.

## License

Licensed under the **Apache License, Version 2.0**. Copyright &copy; 2026 Visitant Media LLC.
