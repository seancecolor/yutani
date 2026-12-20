<p align="center">
  <img src="assets/yutani.svg" alt="Yutani Display Profiler Icon" width="128" height="128" />
</p>

<h1 align="center">Yutani</h1>

<p align="center">
  <strong>A Wayland-native display profiler &amp; 3&times;1024 VCGT ICC generator in Rust.</strong><br/>
  <em>Building Better Colors.</em><br/>
  <a href="https://yutanisite-production.up.railway.app"><strong>Website &amp; Downloads</strong></a> &middot;
  <a href="https://github.com/seancecolor/yutani/releases/latest"><strong>Latest Release (v1.1.1)</strong></a>
</p>

<p align="center">
  <img alt="Version" src="https://img.shields.io/badge/version-1.1.1-FFB428?style=flat-square&labelColor=0E0C08" />
  <img alt="License" src="https://img.shields.io/badge/license-Apache--2.0-5AEBB8?style=flat-square&labelColor=0E0C08" />
  <img alt="Platform" src="https://img.shields.io/badge/platform-Linux%20%2F%20Wayland-FFB428?style=flat-square&labelColor=0E0C08" />
  <img alt="Language" src="https://img.shields.io/badge/rust-2021-F54B40?style=flat-square&labelColor=0E0C08" />
</p>

---

**Yutani** is a standalone, Wayland-native monitor calibration and ICC profiling tool built in Rust for Linux (with first-class KDE Plasma 6 / KWin and Nobara/Fedora integration). It drives USB colorimeters directly via `libusb` as a self-contained Rust binary with built-in USB drivers; combining Yutani's hardware-verified native Datacolor SpyderX/SpyderX2/SpyderPro (2024) driver with multi-vendor colorimeter drivers from [`swick/colorimeters-rs`](https://github.com/swick/colorimeters-rs) and renders a retro amber CRT terminal interface (`egui` + `wgpu` on Wayland) to measure, calibrate, and verify OLED and IPS displays.

## Features

- **Native &amp; Multi-Vendor USB Colorimeter Drivers (`rusb` + `colorimeter-driver`)**
  - **Hardware-Verified Native Driver**: Independently reimplemented Rust protocol for Datacolor **SpyderX**, **SpyderX2**, and **SpyderPro (2024)** over vendor-class bulk USB (see [`docs/protocol-notes.md`](docs/protocol-notes.md)).
  - **Expanded Multi-Vendor Support** *(via [`colorimeter-driver`](https://github.com/swick/colorimeters-rs), emulation-tested / experimental)*: Datacolor **Spyder3 / Spyder4 / Spyder5**, X-Rite **ColorMunki Smile**, **DTP92 / DTP94**, **i1Display Pro (i1d3)**, GretagMacbeth **i1Display 1 / 2**, Pantone **Huey**, Hughski **ColorHug / ColorHug2**, and **HCFR**.
  - Asynchronous background worker thread (`ColorimeterWorker`) keeps the UI responsive during long optical integration reads.
  - **Cap-on dark-current zeroing (`bcal`)** with stray-light rejection on SpyderX-family meters and **adaptive dark-patch averaging** (3-sample averaging on shadow patches).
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
- **Wayland Color Management (`wp_color_manager_v1`) &amp; KWin Integration**
  - **Native `wp_color_manager_v1` Patch Subsurface (`32-bit` `wp_single_pixel_buffer_v1` + `wp_viewporter`)**: Renders measurement patches on a dedicated child `wl_subsurface` (avoiding Mesa/Vulkan WSI `surface_exists` collisions) with true 32-bit UNORM per-channel stimulus and live `wp_color_management_surface_feedback_v1` output colorimetry telemetry:
    - **Calibration &amp; OSD Alignment Pass-Through**: Tags the patch surface with the output's current preferred `wp_image_description_v1` so the compositor executes a natural 1:1 pass-through without special bypass code paths.
    - **Parametric End-to-End Verification**: Tags post-ICC verification patches with a parametric `wp_image_description_v1` (`Rec.709` / `Display P3` + `BT.1886` / `Pure Power` / `sRGB`) in `Strict Target EOTF` or `Force Parametric Verify` mode to validate the compositor's real color-managed transform, with automatic fallback to output pass-through or `egui` 4&times;4 Bayer FRC dithering on older compositors.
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

### Colorimeters &amp; Spectroradiometers

| Instrument | CLI Key | Transport / ID | Driver Backend | Status |
| :--- | :---: | :---: | :--- | :--- |
| Datacolor SpyderX | `spyderx` | `085c:0a00` | Native Yutani (`spyder`) | Implemented |
| Datacolor SpyderX2 Elite / Ultra | `spyderx2` | `085c:0a0a` | Native Yutani (`spyder`) | **Verified (FW `5.50`)** |
| Datacolor Spyder / SpyderPro (2024) | `spyderpro` | `085c:0a0b` | Native Yutani (`spyder`) | **Verified (FW `6.00`)** |
| Colorimetry Research CR-100 | `cr100` | `2799` CDC-ACM (`/dev/ttyACM*`) | Native Yutani (`colorimetry_research`) | Experimental *(protocol-tested)* |
| Colorimetry Research CR-120 | `cr120` | `2799` CDC-ACM (`/dev/ttyACM*`) | Native Yutani (`colorimetry_research`) | Experimental *(protocol-tested)* |
| Colorimetry Research CR-250 | `cr250` | `2799` CDC-ACM (`/dev/ttyACM*`) | Native Yutani (`colorimetry_research`) | Experimental *(protocol-tested)* |
| Colorimetry Research CR-300 | `cr300` | `2799` CDC-ACM (`/dev/ttyACM*`) | Native Yutani (`colorimetry_research`) | Experimental *(protocol-tested)* |
| Datacolor Spyder3 | `spyder3` | `085c:0300` | `colorimeter-driver` (`spyd2`) | Experimental (emulation-tested) |
| Datacolor Spyder4 | `spyder4` | `085c:0400` | `colorimeter-driver` (`spyd2`) | Experimental (emulation-tested) |
| Datacolor Spyder5 | `spyder5` | `085c:0500` | `colorimeter-driver` (`spyd2`) | Experimental (emulation-tested) |
| X-Rite ColorMunki Smile | `smile` | `0765:6003` | `colorimeter-driver` (`i1disp`) | Experimental (emulation-tested) |
| GretagMacbeth i1Display 1 / 2 | `i1d2` | `0971:2003` | `colorimeter-driver` (`i1disp`) | Experimental (emulation-tested) |
| Sequel Imaging MonacoOPTIX | `monaco` | `0670:0001` | `colorimeter-driver` (`i1disp`) | Experimental (emulation-tested) |
| Pantone Huey | `huey` | `0971:2005` | `colorimeter-driver` (`huey`) | Experimental (emulation-tested) |
| Hughski ColorHug | `colorhug` | `273f:1001` | `colorimeter-driver` (`colorhug`) | Experimental (emulation-tested) |
| Hughski ColorHug2 | `colorhug2` | `273f:1004` | `colorimeter-driver` (`colorhug`) | Experimental (emulation-tested) |
| X-Rite DTP92 | `dtp92` | `0765:d092` | `colorimeter-driver` (`dtp92`) | Experimental (emulation-tested) |
| X-Rite DTP94 | `dtp94` | `0765:d094` | `colorimeter-driver` (`dtp92`) | Experimental (emulation-tested) |
| HCFR Colorimeter | `hcfr` | `04db:005b` | `colorimeter-driver` (`hcfr`) | Experimental (emulation-tested) |
| X-Rite / Calibrite i1Display Pro | `i1d3` | `0765:5020` | `colorimeter-driver` (`i1d3`) | Experimental *(unlocked units only)* |
| Calibrite Display Pro / Plus HL | `i1d3-hl` | `0765:5021` | `colorimeter-driver` (`i1d3`) | Experimental *(unlocked units only)* |

> **Notes on experimental drivers:**
> - **Colorimetry Research (CR-100 / CR-120 / CR-250 / CR-300):** Native POSIX USB CDC-ACM serial driver implementing the CR Remote Communication Protocol (v1.36) over `/dev/ttyACM*` (`115200 8N1`, RTS/CTS). Preserves onboard CR-100 Matrix/Match calibrations and CR-300 Speed settings (never issues `SM Reset`), handles OLED unmeasurable-black codes (`-304`/`-305`) gracefully, and supports explicit `--device cr100`, `--device cr300`, or `--device /dev/ttyACM0` selection. Validated with protocol mock tests; awaiting physical hardware verification.
> - All `colorimeter-driver` backends are provided by the upstream [`swick/colorimeters-rs`](https://github.com/swick/colorimeters-rs) crate and were validated against its ArgyllCMS emulator test suite rather than physical hardware; real-world feedback and bug reports are welcome.
> - **i1Display Pro / Calibrite (`i1d3`) caveat:** Upstream `colorimeter-driver` does not yet implement the OEM challenge-response unlock sequence, so retail units that power up locked will report `LOCKED` until upstream adds unlock support.
> - Built-in panel CCMX matrices are tuned for SpyderX-family sensors and are automatically disabled for other meters in CLI mode (and off by default in GUI mode).

### Built-in Display Presets (24 Presets + EDID Auto-Detect &amp; Custom Names)

Any monitor can be calibrated with Yutani. The built-in presets configure default target luminance, OLED 10% windowed APL behavior, fallback black floors, and optional SpyderX-family panel-tech CCMX matrices. Use **`[ DETECT EDID ]`** in the GUI (or enter a **Custom Name** / CLI `--name`) to tag ICC profiles with your exact monitor model:

| Category | CLI Key | Display / Panel Preset | Panel Tech | Default Target | Windowed APL |
| :--- | :--- | :--- | :--- | :---: | :---: |
| **ASUS** | `pa32ucdm` | ASUS ProArt PA32UCDM | QD-OLED | 100 cd/m&sup2; | Enabled |
| **ASUS** | `pa32ucg` | ASUS ProArt PA32UCG / PA32UCX | Mini-LED QDEF | 100 cd/m&sup2; | Disabled |
| **ASUS** | `pa279crv` | ASUS ProArt PA279CRV | PFS W-LED IPS | 120 cd/m&sup2; | Disabled |
| **ASUS** | `mq16ahe` | ASUS ZenScreen MQ16AHE | RGB OLED | 100 cd/m&sup2; | Enabled |
| **Flanders Scientific** | `xmp310` | Flanders Scientific XMP310 | QD-OLED | 100 cd/m&sup2; | Enabled |
| **Flanders Scientific** | `dm242` | Flanders Scientific DM241 / DM242 | PFS W-LED IPS | 100 cd/m&sup2; | Disabled |
| **Flanders Scientific** | `dm220` | Flanders Scientific DM220 | RGB OLED | 100 cd/m&sup2; | Enabled |
| **LG** | `lg-oled` | LG OLED C2 / C3 / C4 / G4 | WOLED | 100 cd/m&sup2; | Enabled |
| **LG** | `32ep950` | LG UltraFine 32EP950 / 27EP950 | RGB OLED (JOLED) | 100 cd/m&sup2; | Enabled |
| **Sony** | `bvm-hx310` | Sony BVM-HX310 / HX3110 | Dual-Layer LCD | 100 cd/m&sup2; | Disabled |
| **Sony** | `pvm-x2400` | Sony PVM-X2400 | PFS W-LED IPS | 100 cd/m&sup2; | Disabled |
| **EIZO** | `cg319x` | EIZO ColorEdge CG319X / CG3100X | PFS W-LED IPS | 100 cd/m&sup2; | Disabled |
| **EIZO** | `cg2700x` | EIZO ColorEdge CG2700X / CS2740 | PFS W-LED IPS | 100 cd/m&sup2; | Disabled |
| **Apple** | `xdr` | Apple Pro Display XDR | Mini-LED QDEF | 100 cd/m&sup2; | Disabled |
| **Apple** | `studio-display` | Apple Studio Display | PFS W-LED IPS | 120 cd/m&sup2; | Disabled |
| **Dell** | `up3221q` | Dell UltraSharp UP3221Q | Mini-LED QDEF | 100 cd/m&sup2; | Disabled |
| **Dell** | `u3223qe` | Dell UltraSharp U2723QE / U3223QE | IPS Black (~2000:1) | 120 cd/m&sup2; | Disabled |
| **BenQ** | `sw272u` | BenQ PhotoVue SW272U / PD3220U | PFS W-LED IPS | 120 cd/m&sup2; | Disabled |
| **Generic** | `generic-qdoled` | Generic QD-OLED Display | QD-OLED | 100 cd/m&sup2; | Enabled |
| **Generic** | `generic-woled` | Generic WOLED Display | WOLED | 100 cd/m&sup2; | Enabled |
| **Generic** | `generic-oled` | Generic RGB OLED Display | RGB OLED | 100 cd/m&sup2; | Enabled |
| **Generic** | `generic-wide-ips` | Generic Wide-Gamut IPS (PFS/KSF) | PFS W-LED IPS | 120 cd/m&sup2; | Disabled |
| **Generic** | `generic-miniled` | Generic Mini-LED / QDEF LCD | Mini-LED QDEF | 100 cd/m&sup2; | Disabled |
| **Generic** | `generic-ips` | Generic Standard W-LED IPS | Standard W-LED IPS | 120 cd/m&sup2; | Disabled |

---

## Installation

### Pre-Built Packages (Recommended — Rocky, Fedora, Nobara, Ubuntu, Debian, Arch, openSUSE)

Download the latest release from [**GitHub Releases**](https://github.com/seancecolor/yutani/releases/latest):

#### Rocky Linux 9 / 10, AlmaLinux, Fedora, Nobara, &amp; openSUSE (`.rpm`)
Installs `/usr/bin/yutani`, icons, desktop launcher, and USB/HID colorimeter udev rules automatically:

```bash
sudo dnf install ./yutani-*-1.el9.x86_64.rpm
# (or on openSUSE: sudo zypper install ./yutani-*-1.el9.x86_64.rpm)
```

#### Ubuntu 22.04 / 24.04 / 26.04, Kubuntu, Pop!_OS, &amp; Debian 12 / 13 (`.deb`)
```bash
sudo apt install ./yutani_*_amd64.deb
```

#### Universal Linux `x86_64` Archive (Arch, CachyOS, Bazzite/Aurora, NixOS, or any Wayland distro)
Built on Rocky Linux 9 (`glibc 2.34`) for broad compatibility across modern Wayland distributions:

```bash
tar -xzf yutani-v1.1.1-linux-x86_64.tar.gz
cd yutani-v1.1.1-linux-x86_64
./install.sh          # System-wide (/usr/local/bin + udev rules)
# or for immutable distros (Bazzite / Aurora / Silverblue):
./install.sh --user   # User-local (~/.local/bin, no sudo required)
```

Unplug and replug your colorimeter after installing udev rules.

### Build from Source on Nobara / Fedora Linux

The included Nobara/Fedora installer builds the release binary from source, installs native dependencies via `dnf`, exports multi-size CRT amber icons, sets up the KDE Plasma / FreeDesktop launcher and Desktop shortcut, and installs udev rules for non-root USB access:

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
./install-nobara.sh --no-udev              # Skip installing /etc/udev/rules.d/60-yutani-colorimeters.rules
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

Grant non-root desktop session access (`uaccess`) to supported USB/HID colorimeters:

```bash
sudo install -m 0644 assets/60-yutani-colorimeters.rules /etc/udev/rules.d/60-yutani-colorimeters.rules
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=usb --subsystem-match=hidraw
```

Unplug and replug your colorimeter after installing the rule.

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

# List all 24 built-in display presets and connected DRM EDID monitors
yutani displays

# Probe the connected colorimeter (full hex dump on SpyderX-family; metadata + sample on others)
yutani probe
yutani probe --device colorhug

# Take a spot measurement and generate a baseline ICC profile
yutani calibrate \
  --display pa32ucdm \
  --gamut rec709 \
  --gamma 2.4

# Use a generic panel-tech preset with a custom monitor name
yutani calibrate --display generic-qdoled --name "MSI MPG 321URX" --gamut rec709 --gamma 2.4

# Target a specific colorimeter when multiple instruments are connected
yutani calibrate --device smile --display xmp310 --gamut p3 --gamma 2.2 --pure-power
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
│   ├── 60-yutani-colorimeters.rules # udev rules for all supported USB/HID colorimeters
│   ├── yutani.calibration.desktop  # FreeDesktop / KDE Plasma application launcher
│   └── yutani.svg                  # Scalable CRT amber & CIE gamut icon
├── docs/
│   └── protocol-notes.md           # SpyderX / SpyderX2 / SpyderPro USB protocol documentation
├── src/
│   ├── main.rs                     # CLI entry point (clap) and GUI dispatch
│   ├── gui.rs                      # Retro CRT amber egui/wgpu UI, FRC patch renderer, graphs & workflows
│   ├── icc.rs                      # BT.1886/EOTF math, PCHIP 3x1024 VCGT solver, CIEDE2000 & lcms2 writer
│   ├── wayland_cm.rs               # Native wp_color_manager_v1 + 32-bit single-pixel subsurface patch pipeline
│   └── driver/
│       ├── mod.rs                  # Multi-vendor instrument registry and USB/HID detection
│       ├── usb.rs                  # libusb bus discovery for all supported VID:PIDs
│       ├── spyder.rs               # Native hardware-verified SpyderX / SpyderX2 / SpyderPro driver
│       └── session.rs              # Unified ColorimeterSession & async ColorimeterWorker (native + colorimeter-driver)
├── install.sh                      # Universal Linux installer (Rocky, Fedora, Ubuntu, Debian, Arch, Bazzite)
├── install-nobara.sh               # Automated Nobara / Fedora source build & updater
├── uninstall-nobara.sh             # Clean uninstaller (preserves ICC profiles)
├── packaging/
│   └── rpm/yutani.spec             # Cross-RPM spec (Rocky 9/10, Fedora, Nobara, openSUSE)
└── .github/workflows/
    └── release.yml                 # Automated Rocky 9 (.tar.gz + .rpm) & Ubuntu 22.04 (.deb) CI releases
```

---

## Protocol Notes &amp; Attribution

- Yutani's native SpyderX-family USB driver (`src/driver/spyder.rs`) is an independent Rust reimplementation documented in [`docs/protocol-notes.md`](docs/protocol-notes.md), informed by publicly documented reverse-engineering notes from the [PsyCalibrator](https://github.com/yangzhangpsy/PsyCalibrator) project and corroborated directly against SpyderX2 (`085c:0a0a`) and SpyderPro 2024 (`085c:0a0b`) hardware.
- Additional multi-vendor colorimeter backends (Spyder3/4/5, ColorMunki Smile, i1Display 1/2, Huey, ColorHug/ColorHug2, DTP92/DTP94, HCFR, and experimental i1d3) are integrated via an external Cargo dependency on [`swick/colorimeters-rs`](https://github.com/swick/colorimeters-rs) (`colorimeter-driver`). Note that upstream `colorimeters-rs` does not currently specify a license file in its repository.

## License

Yutani's own source code is licensed under the **Apache License, Version 2.0**. Copyright &copy; 2026 Visitant Media LLC.
