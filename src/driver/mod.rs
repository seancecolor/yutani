// Copyright 2026 Visitant Media LLC
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Instrument registry and discovery for Yutani.
//!
//! Combines Yutani's native, hardware-verified Datacolor SpyderX/SpyderX2/SpyderPro (2024)
//! driver (`driver::spyder`) with additional colorimeter families provided by the
//! `colorimeter-driver` crate (`https://github.com/swick/colorimeters-rs`).

use std::collections::HashSet;

use anyhow::{Context, Result};
use hidapi::{DeviceInfo, HidApi};

pub mod colorimetry_research;
pub mod session;
pub mod spyder;
pub mod usb;

pub use session::{ColorimeterSession, ColorimeterWorker};
pub use spyder::XyzReading;

/// Vendor ID shared by Datacolor / ColorVision instruments.
pub const DATACOLOR_VID: u16 = 0x085c;

/// Which driver implementation drives a given USB VID:PID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverBackend {
    /// Yutani's hardware-verified native SpyderX / SpyderX2 / SpyderPro (2024) protocol.
    NativeSpyderX,
    /// Native POSIX CDC-ACM serial driver for Colorimetry Research CR-100/120/250/300 probes.
    ColorimetryResearch,
    /// `colorimeter-driver::spyd2` — Datacolor Spyder3 / Spyder4 / Spyder5.
    SpyderLegacy,
    /// `colorimeter-driver::i1disp` — X-Rite ColorMunki Smile / GretagMacbeth i1Display 1 & 2.
    I1Disp,
    /// `colorimeter-driver::huey` — Pantone Huey.
    Huey,
    /// `colorimeter-driver::colorhug` — Hughski ColorHug / ColorHug2.
    ColorHug,
    /// `colorimeter-driver::i1d3` — X-Rite / Calibrite i1Display Pro / ColorMunki Display.
    I1D3,
    /// `colorimeter-driver::dtp92` — X-Rite DTP92 / DTP94.
    Dtp92,
    /// `colorimeter-driver::hcfr` — HCFR colorimeter.
    Hcfr,
}

impl DriverBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::NativeSpyderX => "native (Yutani SpyderX/X2)",
            Self::ColorimetryResearch => "native (Colorimetry Research Serial)",
            Self::SpyderLegacy => "colorimeter-driver (spyd2)",
            Self::I1Disp => "colorimeter-driver (i1disp)",
            Self::Huey => "colorimeter-driver (huey)",
            Self::ColorHug => "colorimeter-driver (colorhug)",
            Self::I1D3 => "colorimeter-driver (i1d3)",
            Self::Dtp92 => "colorimeter-driver (dtp92)",
            Self::Hcfr => "colorimeter-driver (hcfr)",
        }
    }

    pub fn is_native_spyderx(self) -> bool {
        matches!(self, Self::NativeSpyderX)
    }

    pub fn experimental_note(self) -> &'static str {
        match self {
            Self::NativeSpyderX => "hardware-verified native",
            Self::ColorimetryResearch => "experimental (protocol-tested native serial driver)",
            _ => "experimental (emulation-tested via colorimeter-driver)",
        }
    }
}

/// Host bus transport used to discover and communicate with an instrument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstrumentTransport {
    /// Direct USB (`libusb`) or HID (`hidraw`) matched by VID:PID.
    Usb,
    /// USB CDC-ACM virtual serial port (`/dev/ttyACM*`) identified via ASCII protocol.
    SerialCdc,
}

/// Metadata for every colorimeter / spectroradiometer model recognised by Yutani.
#[derive(Clone, Copy, Debug)]
pub struct InstrumentSpec {
    /// Short CLI key (used with `--device <key>`).
    pub key: &'static str,
    pub vid: u16,
    pub pid: u16,
    pub name: &'static str,
    pub backend: DriverBackend,
    pub transport: InstrumentTransport,
    /// True for backends not yet verified on physical hardware.
    pub experimental: bool,
}

/// All USB colorimeters recognised by Yutani.
///
/// Native SpyderX-family instruments are listed first so they remain the default
/// if multiple instruments are connected simultaneously.
pub const KNOWN_INSTRUMENTS: &[InstrumentSpec] = &[
    // --- Native Yutani SpyderX / SpyderX2 / SpyderPro (2024) ---
    InstrumentSpec {
        key: "spyderx",
        vid: 0x085c,
        pid: 0x0a00,
        name: "Datacolor SpyderX",
        backend: DriverBackend::NativeSpyderX,
        transport: InstrumentTransport::Usb,
        experimental: false,
    },
    InstrumentSpec {
        key: "spyderx2",
        vid: 0x085c,
        pid: 0x0a0a,
        name: "Datacolor SpyderX2",
        backend: DriverBackend::NativeSpyderX,
        transport: InstrumentTransport::Usb,
        experimental: false,
    },
    InstrumentSpec {
        key: "spyderpro",
        vid: 0x085c,
        pid: 0x0a0b,
        name: "Datacolor SpyderPro (2024)",
        backend: DriverBackend::NativeSpyderX,
        transport: InstrumentTransport::Usb,
        experimental: false,
    },
    // --- Colorimetry Research (CR-100 / CR-120 / CR-250 / CR-300) via native CDC-ACM Serial ---
    InstrumentSpec {
        key: "cr100",
        vid: colorimetry_research::COLORIMETRY_RESEARCH_VID,
        pid: 0x0000,
        name: "Colorimetry Research CR-100",
        backend: DriverBackend::ColorimetryResearch,
        transport: InstrumentTransport::SerialCdc,
        experimental: true,
    },
    InstrumentSpec {
        key: "cr120",
        vid: colorimetry_research::COLORIMETRY_RESEARCH_VID,
        pid: 0x0000,
        name: "Colorimetry Research CR-120",
        backend: DriverBackend::ColorimetryResearch,
        transport: InstrumentTransport::SerialCdc,
        experimental: true,
    },
    InstrumentSpec {
        key: "cr250",
        vid: colorimetry_research::COLORIMETRY_RESEARCH_VID,
        pid: 0x0000,
        name: "Colorimetry Research CR-250",
        backend: DriverBackend::ColorimetryResearch,
        transport: InstrumentTransport::SerialCdc,
        experimental: true,
    },
    InstrumentSpec {
        key: "cr300",
        vid: colorimetry_research::COLORIMETRY_RESEARCH_VID,
        pid: 0x0000,
        name: "Colorimetry Research CR-300",
        backend: DriverBackend::ColorimetryResearch,
        transport: InstrumentTransport::SerialCdc,
        experimental: true,
    },
    // --- Datacolor Legacy (Spyder3 / Spyder4 / Spyder5) via colorimeter-driver ---
    InstrumentSpec {
        key: "spyder3",
        vid: 0x085c,
        pid: 0x0300,
        name: "Datacolor Spyder3",
        backend: DriverBackend::SpyderLegacy,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    InstrumentSpec {
        key: "spyder4",
        vid: 0x085c,
        pid: 0x0400,
        name: "Datacolor Spyder4",
        backend: DriverBackend::SpyderLegacy,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    InstrumentSpec {
        key: "spyder5",
        vid: 0x085c,
        pid: 0x0500,
        name: "Datacolor Spyder5",
        backend: DriverBackend::SpyderLegacy,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    // --- X-Rite / Calibrite / GretagMacbeth / Pantone ---
    InstrumentSpec {
        key: "i1d3",
        vid: 0x0765,
        pid: 0x5020,
        name: "X-Rite / Calibrite i1Display Pro (i1d3)",
        backend: DriverBackend::I1D3,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    InstrumentSpec {
        key: "i1d3-hl",
        vid: 0x0765,
        pid: 0x5021,
        name: "Calibrite Display Pro / Plus HL (i1d3)",
        backend: DriverBackend::I1D3,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    InstrumentSpec {
        key: "smile",
        vid: 0x0765,
        pid: 0x6003,
        name: "X-Rite ColorMunki Smile",
        backend: DriverBackend::I1Disp,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    InstrumentSpec {
        key: "i1d2",
        vid: 0x0971,
        pid: 0x2003,
        name: "GretagMacbeth i1Display 1 / 2",
        backend: DriverBackend::I1Disp,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    InstrumentSpec {
        key: "monaco",
        vid: 0x0670,
        pid: 0x0001,
        name: "Sequel Imaging MonacoOPTIX",
        backend: DriverBackend::I1Disp,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    InstrumentSpec {
        key: "huey",
        vid: 0x0971,
        pid: 0x2005,
        name: "Pantone Huey",
        backend: DriverBackend::Huey,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    InstrumentSpec {
        key: "dtp92",
        vid: 0x0765,
        pid: 0xd092,
        name: "X-Rite DTP92",
        backend: DriverBackend::Dtp92,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    InstrumentSpec {
        key: "dtp94",
        vid: 0x0765,
        pid: 0xd094,
        name: "X-Rite DTP94",
        backend: DriverBackend::Dtp92,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    // --- Hughski ColorHug ---
    InstrumentSpec {
        key: "colorhug",
        vid: 0x273f,
        pid: 0x1001,
        name: "Hughski ColorHug",
        backend: DriverBackend::ColorHug,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    InstrumentSpec {
        key: "colorhug2",
        vid: 0x273f,
        pid: 0x1004,
        name: "Hughski ColorHug2",
        backend: DriverBackend::ColorHug,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
    // --- HCFR ---
    InstrumentSpec {
        key: "hcfr",
        vid: 0x04db,
        pid: 0x005b,
        name: "HCFR Colorimeter",
        backend: DriverBackend::Hcfr,
        transport: InstrumentTransport::Usb,
        experimental: true,
    },
];

/// Look up full instrument metadata for a USB VID/PID pair.
pub fn known_instrument(vid: u16, pid: u16) -> Option<&'static InstrumentSpec> {
    KNOWN_INSTRUMENTS
        .iter()
        .find(|spec| spec.transport == InstrumentTransport::Usb && spec.vid == vid && spec.pid == pid)
}

/// Look up an instrument spec by its CLI key (case-insensitive, with common aliases).
pub fn instrument_by_key(key: &str) -> Option<&'static InstrumentSpec> {
    let k = key.trim().to_ascii_lowercase();
    let canonical = match k.as_str() {
        "spydx2" => "spyderx2",
        "spyder2024" => "spyderpro",
        "spyd2" => "spyder3",
        "cr-100" => "cr100",
        "cr-120" => "cr120",
        "cr-250" => "cr250",
        "cr-300" => "cr300",
        other => other,
    };
    KNOWN_INSTRUMENTS.iter().find(|spec| spec.key == canonical)
}

/// Look up a friendly name for a VID/PID pair, if we know it.
pub fn known_model(vid: u16, pid: u16) -> Option<&'static str> {
    known_instrument(vid, pid).map(|spec| spec.name)
}

/// A flattened view of one HID device, for uniform printing.
struct Summary<'a> {
    vid: u16,
    pid: u16,
    manufacturer: Option<&'a str>,
    product: Option<&'a str>,
    serial: Option<&'a str>,
    path: String,
    model: Option<&'static str>,
}

impl<'a> Summary<'a> {
    fn from_info(info: &'a DeviceInfo) -> Self {
        Self {
            vid: info.vendor_id(),
            pid: info.product_id(),
            manufacturer: info.manufacturer_string(),
            product: info.product_string(),
            serial: info.serial_number(),
            path: info.path().to_string_lossy().into_owned(),
            model: known_model(info.vendor_id(), info.product_id()),
        }
    }

    fn is_known(&self) -> bool {
        self.model.is_some()
    }

    fn print(&self) {
        println!("  {} [HID]", self.model.unwrap_or("unrecognised HID device"));
        println!("    VID:PID       {:04x}:{:04x}", self.vid, self.pid);
        println!("    Manufacturer  {}", self.manufacturer.unwrap_or("—"));
        println!("    Product       {}", self.product.unwrap_or("—"));
        println!("    Serial        {}", self.serial.unwrap_or("—"));
        println!("    hidraw path   {}", self.path);
        println!();
    }
}

/// Enumerate instruments across USB (`libusb`) and HID (`hidraw`) transports.
pub fn detect(list_all: bool) -> Result<()> {
    println!("Yutani {} — instrument detection", env!("CARGO_PKG_VERSION"));
    println!();

    // Sweep 1: libusb bus scan — covers ALL supported colorimeters (both vendor-class
    // bulk devices like SpyderX/DTP92/HCFR and HID devices like i1d3/Huey/ColorHug).
    let usb_found_vid_pids = usb::detect_usb()?;
    let seen_on_usb: HashSet<(u16, u16)> = usb_found_vid_pids.iter().copied().collect();
    let mut found = usb_found_vid_pids.len();

    // Sweep 2: HID enumeration — prints any known HID meter not already shown by libusb
    // (rare) or dumps all HID devices when `--all` is requested.
    if let Ok(api) = HidApi::new().context("could not initialise hidapi") {
        for info in api.device_list() {
            let summary = Summary::from_info(&info);
            let already_listed = seen_on_usb.contains(&(summary.vid, summary.pid));
            if summary.is_known() && !already_listed {
                found += 1;
                summary.print();
            } else if list_all {
                summary.print();
            }
        }
    }

    // Sweep 3: USB CDC-ACM serial scan — covers Colorimetry Research CR-100/120/250/300 probes.
    found += colorimetry_research::detect_serial();

    if found == 0 {
        println!("No recognised colorimeter found.");
        println!();
        println!("Supported colorimeters ({} models):", KNOWN_INSTRUMENTS.len());
        for spec in KNOWN_INSTRUMENTS {
            let tag = if spec.experimental {
                " [experimental]"
            } else {
                " [verified]"
            };
            let id_col = match spec.transport {
                InstrumentTransport::Usb => format!("{:04x}:{:04x}", spec.vid, spec.pid),
                InstrumentTransport::SerialCdc => format!("{:04x}:cdc ", spec.vid),
            };
            println!(
                "  • {:<10} {}  {}{}",
                spec.key, id_col, spec.name, tag
            );
        }
        println!();
        println!("Checklist:");
        println!("  • Meter plugged directly into the machine, not through an unpowered hub?");
        println!("  • Does `lsusb` list your colorimeter's VID:PID (or `/dev/ttyACM*` for CR-100/CR-300)?");
        println!("  • Udev rule installed (/etc/udev/rules.d/60-yutani-colorimeters.rules) and meter replugged?");
        println!("  • Run `yutani detect --all` to dump every HID device.");
    } else {
        println!("Found {found} recognised instrument(s).");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_has_unique_keys_and_vid_pids() {
        let mut keys = HashSet::new();
        let mut vid_pids = HashSet::new();
        for spec in KNOWN_INSTRUMENTS {
            assert!(keys.insert(spec.key), "duplicate key: {}", spec.key);
            if spec.transport == InstrumentTransport::Usb {
                assert!(
                    vid_pids.insert((spec.vid, spec.pid)),
                    "duplicate VID:PID {:04x}:{:04x}",
                    spec.vid,
                    spec.pid
                );
            }
        }
    }

    #[test]
    fn spyderx_family_uses_native_driver_and_legacy_uses_spyd2() {
        for pid in [0x0a00u16, 0x0a0a, 0x0a0b] {
            let spec = known_instrument(DATACOLOR_VID, pid).expect("SpyderX-family PID missing");
            assert_eq!(spec.backend, DriverBackend::NativeSpyderX);
            assert!(!spec.experimental);
        }
        for pid in [0x0300u16, 0x0400, 0x0500] {
            let spec = known_instrument(DATACOLOR_VID, pid).expect("Spyder3/4/5 PID missing");
            assert_eq!(spec.backend, DriverBackend::SpyderLegacy);
            assert!(spec.experimental);
        }
    }

    #[test]
    fn key_lookup_supports_aliases_and_case_insensitivity() {
        assert_eq!(instrument_by_key("SPYDERPRO").unwrap().pid, 0x0a0b);
        assert_eq!(instrument_by_key("spyder2024").unwrap().pid, 0x0a0b);
        assert_eq!(instrument_by_key("spydx2").unwrap().pid, 0x0a0a);
        assert_eq!(instrument_by_key("spyd2").unwrap().pid, 0x0300);
        assert_eq!(instrument_by_key("colorhug2").unwrap().vid, 0x273f);
        assert_eq!(instrument_by_key("i1d3-hl").unwrap().pid, 0x5021);
        assert_eq!(instrument_by_key("monaco").unwrap().vid, 0x0670);
        assert_eq!(instrument_by_key("cr100").unwrap().backend, DriverBackend::ColorimetryResearch);
        assert_eq!(instrument_by_key("cr-100").unwrap().key, "cr100");
        assert_eq!(instrument_by_key("CR-300").unwrap().key, "cr300");
        assert_eq!(instrument_by_key("cr250").unwrap().transport, InstrumentTransport::SerialCdc);
        assert!(instrument_by_key("nonexistent").is_none());
    }
}
