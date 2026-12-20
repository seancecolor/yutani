// Copyright 2026 Visitant Media LLC — Apache License, Version 2.0 (same terms as mod.rs)

//! Unified colorimeter session & asynchronous worker thread supporting both:
//! - Yutani's hardware-verified native Datacolor SpyderX / SpyderX2 / SpyderPro (2024) driver
//! - Multi-vendor colorimeters via the `colorimeter-driver` crate
//!   (`https://github.com/swick/colorimeters-rs`): Spyder3/4/5, i1Display Pro (i1d3),
//!   ColorMunki Smile, i1Display 1/2, Huey, ColorHug/ColorHug2, DTP92/DTP94, and HCFR.

use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use anyhow::{anyhow, bail, Context, Result};
use colorimeter_driver::transport::RusbTransport;
use colorimeter_driver::Colorimeter;
use rusb::{Context as LibUsb, UsbContext};

use super::colorimetry_research::{self, CrSession};
use super::spyder::{CmdSet, SpyderSession, XyzReading};
use super::{instrument_by_key, known_instrument, DriverBackend, InstrumentSpec};

/// Thread-safe snapshot of an opened colorimeter's capabilities and calibration metadata.
#[derive(Clone, Debug)]
pub struct InstrumentMetadata {
    pub key: &'static str,
    pub vid_pid: (u16, u16),
    pub model_name: String,
    pub protocol_name: String,
    pub backend: DriverBackend,
    pub firmware_version: String,
    pub serial_number: String,
    pub integration_ms: u16,
    pub matrix: [[f64; 3]; 3],
    pub secondary_matrix: [[f64; 3]; 3],
    pub setup_off: [f64; 3],
    pub secondary_setup_off: [f64; 3],
    pub has_matrix: bool,
    pub has_secondary_matrix: bool,
    pub has_raw_counts: bool,
    pub supports_dark_cal: bool,
    pub experimental: bool,
}

/// Active colorimeter session backed by Yutani's native SpyderX driver,
/// Yutani's native Colorimetry Research CDC-ACM serial driver, or a `colorimeter-driver` backend.
pub enum ColorimeterSession {
    NativeSpyder(SpyderSession),
    ColorimetryResearch(CrSession),
    External {
        meta: InstrumentMetadata,
        device: Box<dyn Colorimeter>,
    },
}

impl ColorimeterSession {
    /// Discover and open a supported USB or serial CDC-ACM colorimeter/spectroradiometer.
    ///
    /// When `filter_key` is `None`, prefers Yutani's native SpyderX/X2/Pro driver
    /// if multiple instruments are connected, otherwise opens the first recognised
    /// USB or Colorimetry Research serial instrument found.
    pub fn open(filter_key: Option<&str>) -> Result<Self> {
        // Explicit Colorimetry Research key (`cr`, `cr100`, `cr-100`, `cr300`, ...) or `/dev/ttyACM*` path.
        if let Some(key) = filter_key {
            if colorimetry_research::is_cr_device_arg(key) {
                let normalized = if key.starts_with("/dev/") || key.eq_ignore_ascii_case("cr") {
                    key
                } else {
                    instrument_by_key(key).map(|s| s.key).unwrap_or(key)
                };
                let cr = CrSession::open_matching(Some(normalized))?;
                return Ok(Self::ColorimetryResearch(cr));
            }
        }

        let wanted_spec = if let Some(key) = filter_key {
            let Some(spec) = instrument_by_key(key) else {
                let keys: Vec<&str> = super::KNOWN_INSTRUMENTS.iter().map(|s| s.key).collect();
                bail!(
                    "unknown device key '{key}'. Supported keys: {} (or a serial path like /dev/ttyACM0)",
                    keys.join(", ")
                );
            };
            Some(spec)
        } else {
            None
        };

        let ctx = LibUsb::new().context("could not initialise libusb")?;
        let devices = ctx.devices().context("could not enumerate USB bus")?;

        let mut candidates: Vec<(&'static InstrumentSpec, rusb::Device<LibUsb>)> = Vec::new();
        for device in devices.iter() {
            let desc = match device.device_descriptor() {
                Ok(d) => d,
                Err(_) => continue,
            };
            let (vid, pid) = (desc.vendor_id(), desc.product_id());
            let Some(spec) = known_instrument(vid, pid) else {
                continue;
            };
            if let Some(wanted) = wanted_spec {
                if spec.key != wanted.key {
                    continue;
                }
            }
            candidates.push((spec, device));
        }

        if candidates.is_empty() {
            if let Some(wanted) = wanted_spec {
                bail!(
                    "{} ({:04x}:{:04x}) not found on USB bus — run `yutani detect` to inspect connected devices",
                    wanted.name,
                    wanted.vid,
                    wanted.pid
                );
            }
            // Fall back to Colorimetry Research CDC-ACM serial instruments (`/dev/ttyACM*`).
            match CrSession::open_matching(None) {
                Ok(cr) => return Ok(Self::ColorimetryResearch(cr)),
                Err(cr_err) if colorimetry_research::has_likely_cr_serial_port() => {
                    return Err(cr_err);
                }
                Err(_) => {}
            }
            bail!(
                "no recognised colorimeter found — run `yutani detect` to check USB/serial permissions and supported devices"
            );
        }

        // Prefer hardware-verified native SpyderX-family instruments when auto-selecting.
        candidates.sort_by_key(|(spec, _)| if spec.backend.is_native_spyderx() { 0 } else { 1 });

        let (spec, usb_dev) = candidates.into_iter().next().unwrap();
        Self::open_matched(spec, &usb_dev)
    }

    fn open_matched(
        spec: &'static InstrumentSpec,
        usb_dev: &rusb::Device<LibUsb>,
    ) -> Result<Self> {
        if spec.backend == DriverBackend::NativeSpyderX {
            let session =
                SpyderSession::open_usb_device(usb_dev, (spec.vid, spec.pid), spec.name)?;
            return Ok(Self::NativeSpyder(session));
        }

        let transport = Box::new(RusbTransport::open(usb_dev).map_err(|e| {
            anyhow!(
                "could not open {} ({:04x}:{:04x}): {e} \
                 (ensure /etc/udev/rules.d/60-yutani-colorimeters.rules is installed and replug the meter)",
                spec.name,
                spec.vid,
                spec.pid
            )
        })?);

        let mut meta = InstrumentMetadata {
            key: spec.key,
            vid_pid: (spec.vid, spec.pid),
            model_name: spec.name.to_string(),
            protocol_name: spec.backend.label().to_string(),
            backend: spec.backend,
            firmware_version: String::from("—"),
            serial_number: String::from("—"),
            integration_ms: 0,
            matrix: [[0.0; 3]; 3],
            secondary_matrix: [[0.0; 3]; 3],
            setup_off: [0.0; 3],
            secondary_setup_off: [0.0; 3],
            has_matrix: false,
            has_secondary_matrix: false,
            has_raw_counts: false,
            supports_dark_cal: false,
            experimental: spec.experimental,
        };

        let device: Box<dyn Colorimeter> = match spec.backend {
            DriverBackend::NativeSpyderX | DriverBackend::ColorimetryResearch => unreachable!(),
            DriverBackend::SpyderLegacy => {
                let d = colorimeter_driver::spyd2::Spyd2Device::open(transport)
                    .map_err(|e| anyhow!("{} init failed: {e}", spec.name))?;
                meta.protocol_name = format!("{:?} (spyd2)", d.device_type);
                meta.firmware_version = format!("HW rev {}", d.hwver);
                if !d.serial.is_empty() {
                    meta.serial_number = d.serial.clone();
                }
                meta.integration_ms = 500;
                Box::new(d)
            }
            DriverBackend::I1Disp => {
                let mut d = colorimeter_driver::i1disp::I1DispDevice::open(transport)
                    .map_err(|e| anyhow!("{} init failed: {e}", spec.name))?;
                d.set_integration_time(1.0)
                    .map_err(|e| anyhow!("{} set_integration_time failed: {e}", spec.name))?;
                meta.protocol_name = format!("{:?} (i1disp)", d.device_type);
                meta.serial_number = format!("{}", d.regs.serial_number);
                meta.integration_ms = 1000;
                meta.matrix = d.regs.lcd_matrix;
                meta.setup_off = d.regs.dark_current;
                meta.has_matrix = true;
                Box::new(d)
            }
            DriverBackend::Huey => {
                let mut d = colorimeter_driver::huey::HueyDevice::open(transport)
                    .map_err(|e| anyhow!("{} init failed: {e}", spec.name))?;
                d.set_integration_time(1.0)
                    .map_err(|e| anyhow!("{} set_integration_time failed: {e}", spec.name))?;
                meta.protocol_name = String::from("Huey HID");
                meta.serial_number = format!("{}", d.regs.serial_number);
                meta.integration_ms = 1000;
                meta.matrix = d.regs.lcd_matrix;
                meta.setup_off = d.regs.dark_current;
                meta.has_matrix = true;
                Box::new(d)
            }
            DriverBackend::ColorHug => {
                let d = colorimeter_driver::colorhug::ColorHugDevice::open(transport)
                    .map_err(|e| anyhow!("{} init failed: {e}", spec.name))?;
                meta.protocol_name = String::from("ColorHug HID");
                meta.firmware_version = format!("{}.{}.{}", d.fw_major, d.fw_minor, d.fw_micro);
                meta.serial_number = format!("{}", d.serial);
                Box::new(d)
            }
            DriverBackend::I1D3 => {
                let mut d = colorimeter_driver::i1d3::I1D3Device::open(transport).map_err(|e| {
                    match e {
                        colorimeter_driver::i1d3::DriverError::Locked => anyhow!(
                            "{} reported LOCKED: the upstream colorimeter-driver i1d3 backend does not yet implement OEM challenge-response unlocking for real hardware",
                            spec.name
                        ),
                        other => anyhow!("{} init failed: {other}", spec.name),
                    }
                })?;
                // 200 ms balances low-light SNR while avoiding u16 edge-count overflow on bright panels.
                d.set_integration_time(0.2);
                if !d.product_name.is_empty() {
                    meta.model_name = d.product_name.clone();
                }
                meta.protocol_name = String::from("i1d3 HID (experimental)");
                if !d.firmware_version.is_empty() {
                    meta.firmware_version = d.firmware_version.clone();
                }
                if !d.serial.is_empty() {
                    meta.serial_number = d.serial.clone();
                }
                meta.integration_ms = 200;
                Box::new(d)
            }
            DriverBackend::Dtp92 => {
                let d = colorimeter_driver::dtp92::Dtp92Device::open(transport)
                    .map_err(|e| anyhow!("{} init failed: {e}", spec.name))?;
                meta.protocol_name = format!("{:?} ASCII-USB", d.device_type);
                Box::new(d)
            }
            DriverBackend::Hcfr => {
                let d = colorimeter_driver::hcfr::HcfrDevice::open(transport)
                    .map_err(|e| anyhow!("{} init failed: {e}", spec.name))?;
                meta.protocol_name = String::from("HCFR Bulk-USB");
                meta.firmware_version =
                    format!("v{}.{}", d.firmware_version.0, d.firmware_version.1);
                Box::new(d)
            }
        };

        tracing::info!(
            "initialised {} ({:04x}:{:04x}, {}) FW={} SN={} int={}ms [experimental={}]",
            meta.model_name,
            meta.vid_pid.0,
            meta.vid_pid.1,
            meta.protocol_name,
            meta.firmware_version,
            meta.serial_number,
            meta.integration_ms,
            meta.experimental
        );

        Ok(Self::External { meta, device })
    }

    /// Return a thread-safe metadata snapshot for this session.
    pub fn metadata(&self) -> InstrumentMetadata {
        match self {
            Self::NativeSpyder(s) => InstrumentMetadata {
                key: match s.vid_pid.1 {
                    0x0a00 => "spyderx",
                    0x0a0a => "spyderx2",
                    _ => "spyderpro",
                },
                vid_pid: s.vid_pid,
                model_name: s.model_name.to_string(),
                protocol_name: s.cmd_set.name().to_string(),
                backend: DriverBackend::NativeSpyderX,
                firmware_version: s.firmware_version.clone(),
                serial_number: s.serial_number.clone(),
                integration_ms: s.integration_ms,
                matrix: s.matrix,
                secondary_matrix: s.secondary_matrix,
                setup_off: s.setup_off,
                secondary_setup_off: s.secondary_setup_off,
                has_matrix: true,
                has_secondary_matrix: s.cmd_set == CmdSet::SpyderX2,
                has_raw_counts: true,
                supports_dark_cal: true,
                experimental: false,
            },
            Self::ColorimetryResearch(cr) => InstrumentMetadata {
                key: cr.key,
                vid_pid: cr.vid_pid,
                model_name: cr.model_name.clone(),
                protocol_name: cr.protocol_summary(),
                backend: DriverBackend::ColorimetryResearch,
                firmware_version: cr.firmware_version.clone(),
                serial_number: cr.serial_number.clone(),
                integration_ms: 0,
                matrix: [[0.0; 3]; 3],
                secondary_matrix: [[0.0; 3]; 3],
                setup_off: [0.0; 3],
                secondary_setup_off: [0.0; 3],
                has_matrix: false,
                has_secondary_matrix: false,
                has_raw_counts: false,
                supports_dark_cal: false,
                experimental: true,
            },
            Self::External { meta, .. } => meta.clone(),
        }
    }

    /// Perform cap-on dark-current zeroing (`bcal`). Only supported on SpyderX-family sensors.
    pub fn calibrate_black(&mut self) -> Result<[f64; 3]> {
        match self {
            Self::NativeSpyder(s) => s.calibrate_black(),
            Self::ColorimetryResearch(cr) => bail!(
                "Dark-current zeroing (bcal) is only required on SpyderX-family instruments; {} handles dark compensation internally",
                cr.model_name
            ),
            Self::External { meta, .. } => bail!(
                "Dark-current zeroing (bcal) is only required on SpyderX-family instruments; {} handles dark compensation internally",
                meta.model_name
            ),
        }
    }

    /// Take a single CIE 1931 XYZ measurement in cd/m².
    pub fn measure(&mut self) -> Result<XyzReading> {
        match self {
            Self::NativeSpyder(s) => s.measure(),
            Self::ColorimetryResearch(cr) => cr.measure(),
            Self::External { meta, device } => {
                let xyz = device
                    .measure_xyz()
                    .map_err(|e| anyhow!("{} measurement failed: {e}", meta.model_name))?;
                if !xyz[0].is_finite() || !xyz[1].is_finite() || !xyz[2].is_finite() {
                    bail!("{} returned non-finite XYZ reading: {xyz:?}", meta.model_name);
                }
                Ok(XyzReading {
                    x: xyz[0].max(0.0),
                    y: xyz[1].max(0.0),
                    z: xyz[2].max(0.0),
                    raw_counts: [0; 3],
                    secondary_raw_counts: [0; 3],
                    secondary_xyz: [0.0; 3],
                    net_counts: [0.0; 3],
                    sample_count: 1,
                })
            }
        }
    }

    /// Take an optical CIE XYZ measurement, automatically averaging 3 consecutive reads on
    /// dark / shadow-toe patches when `dark_averaging` is enabled.
    pub fn measure_adaptive(&mut self, dark_averaging: bool) -> Result<XyzReading> {
        match self {
            Self::NativeSpyder(s) => s.measure_adaptive(dark_averaging),
            Self::ColorimetryResearch(cr) => cr.measure_adaptive(dark_averaging),
            Self::External { .. } => {
                let first = self.measure()?;
                // For generic XYZ colorimeters, average 3 samples below 1.5 cd/m² to reduce shadow noise.
                if !dark_averaging || first.y > 1.5 {
                    return Ok(first);
                }
                const EXTRA_SAMPLES: usize = 2;
                let total = 1 + EXTRA_SAMPLES;
                let mut sum_x = first.x;
                let mut sum_y = first.y;
                let mut sum_z = first.z;
                for _ in 0..EXTRA_SAMPLES {
                    let r = self.measure()?;
                    sum_x += r.x;
                    sum_y += r.y;
                    sum_z += r.z;
                }
                let inv = 1.0 / (total as f64);
                Ok(XyzReading {
                    x: sum_x * inv,
                    y: sum_y * inv,
                    z: sum_z * inv,
                    sample_count: total,
                    ..first
                })
            }
        }
    }

    /// CLI diagnostic probe: uses Yutani's full raw-frame hex dump for SpyderX-family
    /// devices, and runs an init + metadata + live sample probe for all other colorimeters.
    pub fn probe(filter_key: Option<&str>) -> Result<()> {
        // Check if the targeted / auto-selected device is a NativeSpyderX so we preserve
        // the full raw hex-dump probe output for SpyderX / SpyderX2 / SpyderPro.
        let use_native_spyder_probe = if let Some(key) = filter_key {
            instrument_by_key(key)
                .map(|s| s.backend.is_native_spyderx())
                .unwrap_or(false)
        } else {
            let ctx = LibUsb::new().context("could not initialise libusb")?;
            ctx.devices()
                .ok()
                .map(|devs| {
                    devs.iter().any(|d| {
                        d.device_descriptor()
                            .ok()
                            .and_then(|desc| known_instrument(desc.vendor_id(), desc.product_id()))
                            .map(|spec| spec.backend.is_native_spyderx())
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        };

        if use_native_spyder_probe {
            return super::spyder::probe();
        }

        let mut session = Self::open(filter_key)?;
        let meta = session.metadata();
        println!(
            "── probing {} ({:04x}:{:04x}) via {} ──",
            meta.model_name, meta.vid_pid.0, meta.vid_pid.1, meta.protocol_name
        );
        println!("  Firmware / HW : {}", meta.firmware_version);
        println!("  Serial        : {}", meta.serial_number);
        if meta.integration_ms > 0 {
            println!("  Integration   : {} ms", meta.integration_ms);
        }
        if meta.experimental {
            println!("  Status        : {}", meta.backend.experimental_note());
        }
        if let Self::ColorimetryResearch(ref cr) = session {
            println!("  Serial Port   : {}", cr.port_path);
            println!("  Type          : {}", cr.instrument_type.label());
            if let Some(ref ap) = cr.aperture {
                println!("  Aperture      : {ap}");
            }
            if let Some(speed) = cr.speed {
                println!("  Speed         : {}", speed.label());
            }
            if let Some(ref calib) = cr.user_calib_summary {
                println!("  Calibration   : {calib}");
            }
            if let Some(ref filters) = cr.active_filters {
                println!("  Active Filter : {filters}");
            }
        }
        if meta.has_matrix {
            println!("  Factory 3x3 Matrix (sensor -> XYZ):");
            for (lbl, row) in ["X", "Y", "Z"].iter().zip(meta.matrix.iter()) {
                println!("    {lbl}: [{:+.8}, {:+.8}, {:+.8}]", row[0], row[1], row[2]);
            }
        }
        println!();
        println!("Taking sample measurement...");
        let reading = session.measure()?;
        let (cx, cy, lum) = reading.to_xyy();
        println!(
            "Sample Reading: XYZ=({:.4}, {:.4}, {:.4}) | xyY=({:.4}, {:.4}, {:.3} cd/m²)",
            reading.x, reading.y, reading.z, cx, cy, lum
        );
        Ok(())
    }
}

enum WorkerCmd {
    Measure { token: u64, dark_averaging: bool },
    CalibrateBlack,
}

enum WorkerReply {
    Measured {
        token: u64,
        result: Result<XyzReading, String>,
    },
    BlackCalibrated(Result<[f64; 3], String>),
}

/// Non-blocking handle to a dedicated background thread owning a [`ColorimeterSession`].
/// Keeps the Wayland / `egui` UI responsive at full frame rate during blocking USB reads.
pub struct ColorimeterWorker {
    cmd_tx: Sender<WorkerCmd>,
    reply_rx: Receiver<WorkerReply>,
    in_flight: bool,
    next_token: u64,
    active_token: Option<u64>,
    pub key: &'static str,
    pub vid_pid: (u16, u16),
    pub model_name: String,
    pub protocol_name: String,
    pub backend: DriverBackend,
    pub firmware_version: String,
    pub serial_number: String,
    pub integration_ms: u16,
    pub matrix: [[f64; 3]; 3],
    pub secondary_matrix: [[f64; 3]; 3],
    pub setup_off: [f64; 3],
    pub secondary_setup_off: [f64; 3],
    pub has_matrix: bool,
    pub has_secondary_matrix: bool,
    pub has_raw_counts: bool,
    pub supports_dark_cal: bool,
    pub experimental: bool,
    pub black_off: [f64; 3],
    pub black_calibrated: bool,
}

impl ColorimeterWorker {
    /// Open the first available supported [`ColorimeterSession`] on a dedicated background thread.
    pub fn spawn() -> Result<Self> {
        Self::spawn_with_filter(None)
    }

    /// Open a specific (or auto-selected) [`ColorimeterSession`] on a dedicated background thread.
    pub fn spawn_with_filter(filter_key: Option<String>) -> Result<Self> {
        let (init_tx, init_rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (reply_tx, reply_rx) = mpsc::channel::<WorkerReply>();

        thread::spawn(move || {
            let mut session = match ColorimeterSession::open(filter_key.as_deref()) {
                Ok(s) => {
                    let meta = s.metadata();
                    let _ = init_tx.send(Ok(meta));
                    s
                }
                Err(e) => {
                    let _ = init_tx.send(Err(format!("{e:#}")));
                    return;
                }
            };

            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    WorkerCmd::Measure {
                        token,
                        dark_averaging,
                    } => {
                        let result = session
                            .measure_adaptive(dark_averaging)
                            .map_err(|e| format!("{e:#}"));
                        let _ = reply_tx.send(WorkerReply::Measured { token, result });
                    }
                    WorkerCmd::CalibrateBlack => {
                        let res = session.calibrate_black().map_err(|e| format!("{e:#}"));
                        let _ = reply_tx.send(WorkerReply::BlackCalibrated(res));
                    }
                }
            }
        });

        let meta = init_rx
            .recv()
            .context("sensor worker thread terminated unexpectedly")?
            .map_err(|e| anyhow!("{e}"))?;

        Ok(Self {
            cmd_tx,
            reply_rx,
            in_flight: false,
            next_token: 0,
            active_token: None,
            key: meta.key,
            vid_pid: meta.vid_pid,
            model_name: meta.model_name,
            protocol_name: meta.protocol_name,
            backend: meta.backend,
            firmware_version: meta.firmware_version,
            serial_number: meta.serial_number,
            integration_ms: meta.integration_ms,
            matrix: meta.matrix,
            secondary_matrix: meta.secondary_matrix,
            setup_off: meta.setup_off,
            secondary_setup_off: meta.secondary_setup_off,
            has_matrix: meta.has_matrix,
            has_secondary_matrix: meta.has_secondary_matrix,
            has_raw_counts: meta.has_raw_counts,
            supports_dark_cal: meta.supports_dark_cal,
            experimental: meta.experimental,
            black_off: [0.0; 3],
            black_calibrated: false,
        })
    }

    pub fn is_busy(&self) -> bool {
        self.in_flight
    }

    /// Invalidate any in-flight optical read from a previous UI screen and discard
    /// already-queued replies so subsequent patch measurements never consume stale data.
    pub fn cancel_pending(&mut self) {
        self.active_token = None;
        self.drain_stale();
    }

    /// Non-blocking drain of any completed replies belonging to canceled requests.
    pub fn drain_stale(&mut self) {
        if self.active_token.is_some() {
            return;
        }
        while let Ok(reply) = self.reply_rx.try_recv() {
            match reply {
                WorkerReply::Measured { .. } => {
                    self.in_flight = false;
                }
                WorkerReply::BlackCalibrated(res) => {
                    self.in_flight = false;
                    if let Ok(bcal) = res {
                        self.black_off = bcal;
                        self.black_calibrated = true;
                    }
                }
            }
        }
    }

    /// Trigger a non-blocking optical measurement on the worker thread.
    pub fn request_measure(&mut self, dark_averaging: bool) -> bool {
        if self.active_token.is_none() {
            self.drain_stale();
        }
        if self.in_flight {
            return false;
        }
        self.next_token = self.next_token.wrapping_add(1);
        let token = self.next_token;
        if self
            .cmd_tx
            .send(WorkerCmd::Measure {
                token,
                dark_averaging,
            })
            .is_ok()
        {
            self.in_flight = true;
            self.active_token = Some(token);
            true
        } else {
            false
        }
    }

    /// Poll for a completed optical measurement without blocking the UI thread.
    pub fn poll_measure(&mut self) -> Option<Result<XyzReading, String>> {
        if !self.in_flight {
            return None;
        }
        match self.reply_rx.try_recv() {
            Ok(WorkerReply::Measured { token, result }) => {
                self.in_flight = false;
                if self.active_token == Some(token) {
                    self.active_token = None;
                    Some(result)
                } else {
                    None
                }
            }
            Ok(WorkerReply::BlackCalibrated(res)) => {
                self.in_flight = false;
                if let Ok(bcal) = res {
                    self.black_off = bcal;
                    self.black_calibrated = true;
                }
                None
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.in_flight = false;
                self.active_token = None;
                Some(Err(String::from("Colorimeter worker thread disconnected")))
            }
        }
    }

    /// Perform dark-current zeroing (`bcal`) on the worker thread.
    pub fn calibrate_black_sync(&mut self) -> Result<[f64; 3], String> {
        if !self.supports_dark_cal {
            return Err(format!(
                "Dark-current zeroing (bcal) is only needed on SpyderX-family instruments; {} handles dark offset internally",
                self.model_name
            ));
        }
        if self.in_flight {
            let _ = self.reply_rx.recv();
            self.in_flight = false;
            self.active_token = None;
        }
        self.cmd_tx
            .send(WorkerCmd::CalibrateBlack)
            .map_err(|_| String::from("Colorimeter worker thread disconnected"))?;
        match self.reply_rx.recv() {
            Ok(WorkerReply::BlackCalibrated(res)) => {
                if let Ok(bcal) = res {
                    self.black_off = bcal;
                    self.black_calibrated = true;
                }
                res
            }
            Ok(WorkerReply::Measured { .. }) => Err(String::from("unexpected worker reply")),
            Err(_) => Err(String::from("Colorimeter worker thread disconnected")),
        }
    }
}
