// Copyright 2026 Visitant Media LLC — Apache License, Version 2.0 (same terms as mod.rs)

//! Discovery of USB colorimeter instruments via `libusb` (`rusb`).

use anyhow::{Context as _, Result};
use rusb::{Context as LibUsb, UsbContext};

use super::{known_instrument, DATACOLOR_VID};

/// Scan the USB bus for all recognised colorimeter instruments (plus any
/// unrecognised Datacolor `085c:*` devices for diagnostic visibility).
///
/// Returns the `(vid, pid)` pairs found.
pub fn detect_usb() -> Result<Vec<(u16, u16)>> {
    let ctx = LibUsb::new().context("could not initialise libusb")?;

    let mut found = Vec::new();

    for device in ctx.devices()?.iter() {
        let desc = match device.device_descriptor() {
            Ok(d) => d,
            Err(_) => continue,
        };
        let vid = desc.vendor_id();
        let pid = desc.product_id();

        let spec = known_instrument(vid, pid);
        if spec.is_none() && vid != DATACOLOR_VID {
            continue;
        }

        found.push((vid, pid));

        let (model, key, backend_desc, status_tag) = match spec {
            Some(s) => (
                s.name,
                s.key,
                s.backend.label(),
                if s.experimental {
                    "experimental (emulation-tested)"
                } else {
                    "hardware-verified"
                },
            ),
            None => (
                "unknown Datacolor instrument",
                "unknown",
                "unrecognised",
                "unsupported PID",
            ),
        };

        println!("  {model}");
        println!("    CLI key       {key}");
        println!("    VID:PID       {vid:04x}:{pid:04x}");
        println!("    Driver        {backend_desc} [{status_tag}]");
        println!(
            "    USB bus/dev   {:03}/{:03}",
            device.bus_number(),
            device.address()
        );

        // Dump interface layout. Reading descriptors does not require
        // claiming the interface, so this is safe without opening it.
        let config = device
            .active_config_descriptor()
            .or_else(|_| device.config_descriptor(0));
        if let Ok(cfg) = config {
            for iface in cfg.interfaces() {
                for i in iface.descriptors() {
                    println!(
                        "    Interface {} class {:#04x}, {} endpoints",
                        iface.number(),
                        i.class_code(),
                        i.num_endpoints()
                    );
                    for ep in i.endpoint_descriptors() {
                        println!("      EP {:#04x} ({:?})", ep.address(), ep.direction());
                    }
                }
            }
        } else {
            println!("    (descriptors unavailable — check udev permissions)");
        }
        println!();
    }

    Ok(found)
}
