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

//! Native serial CDC-ACM driver for Colorimetry Research instruments
//! (CR-100 / CR-120 colorimeters and CR-250 / CR-300 spectroradiometers).
//!
//! Implements the Colorimetry Research Remote Communication Protocol (v1.36)
//! over POSIX virtual serial ports (`/dev/ttyACM*` on Linux, `/dev/cu.usbmodem*`
//! on macOS) with zero external serial-port crate dependencies.

use std::ffi::CString;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};

use super::spyder::XyzReading;

/// Official USB-IF Vendor ID registered to Colorimetry Research, Inc.
pub const COLORIMETRY_RESEARCH_VID: u16 = 0x2799;

/// Minimum spacing between sequential commands (CR Remote Communication Manual §2.2.2).
const MIN_CMD_INTERVAL: Duration = Duration::from_millis(50);

/// Short timeout used during serial port discovery probes.
const PROBE_TIMEOUT: Duration = Duration::from_millis(350);

/// Standard timeout for fast configuration / query commands.
const CMD_TIMEOUT: Duration = Duration::from_millis(1500);

/// Maximum echoed/blank prefix lines tolerated before giving up on a response.
const MAX_ECHO_SKIP_LINES: usize = 4;

/// Instrument category returned by `RC InstrumentType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrInstrumentType {
    /// `0` — Photometer (luminance only; not supported for full XYZ calibration).
    Photometer,
    /// `1` — Tristimulus colorimeter (CR-100, CR-120).
    Colorimeter,
    /// `2` — Spectroradiometer (CR-250, CR-300).
    Spectroradiometer,
}

impl CrInstrumentType {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim() {
            "0" => Ok(Self::Photometer),
            "1" => Ok(Self::Colorimeter),
            "2" => Ok(Self::Spectroradiometer),
            other => bail!("unrecognised CR InstrumentType '{other}'"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Photometer => "Photometer",
            Self::Colorimeter => "Colorimeter",
            Self::Spectroradiometer => "Spectroradiometer",
        }
    }
}

/// Auto-exposure measurement speed reported by `RS Speed` on CR-250 / CR-300 spectroradiometers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrSpeed {
    Slow,
    Normal,
    Fast,
    Fast2x,
}

impl CrSpeed {
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase();
        match norm.as_str() {
            "0" | "slow" => Some(Self::Slow),
            "1" | "normal" => Some(Self::Normal),
            "2" | "fast" => Some(Self::Fast),
            "3" | "2x fast" | "2xfast" | "fast 2x" => Some(Self::Fast2x),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Slow => "Slow",
            Self::Normal => "Normal",
            Self::Fast => "Fast",
            Self::Fast2x => "2x Fast",
        }
    }

    /// Per-exposure timeout budget matching CR-250 / CR-300 dark-patch integration windows.
    pub fn base_timeout(self) -> Duration {
        match self {
            Self::Slow => Duration::from_secs(75),
            Self::Normal => Duration::from_secs(25),
            Self::Fast => Duration::from_secs(15),
            Self::Fast2x => Duration::from_secs(10),
        }
    }
}

/// Parsed single-line response from a Colorimetry Research instrument.
///
/// Wire format:
/// - Success: `OK:<code>:<command>:<argument>` (code `0` = ok, `> 0` = warning)
/// - Error:   `ER:<code>:<command>:<message>`  (code `< 0` = error)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrResponse {
    pub is_ok: bool,
    pub code: i32,
    pub command: String,
    pub argument: String,
}

/// Typed protocol error so callers can distinguish dark/unmeasurable codes (`-304`, `-305`).
#[derive(Debug)]
enum CrCmdError {
    Device {
        code: i32,
        command: String,
        message: String,
    },
    Transport(anyhow::Error),
}

impl CrCmdError {
    fn into_anyhow(self, cmd: &str) -> anyhow::Error {
        match self {
            Self::Device {
                code,
                command,
                message,
            } => anyhow!("CR command '{cmd}' failed (ER:{code}:{command}: {message})"),
            Self::Transport(e) => e,
        }
    }
}

/// Parse one response line into a [`CrResponse`].
///
/// Strips any leading `>` echo prompt and trailing `\r`/`\n`.
pub fn parse_response_line(raw: &str) -> Result<CrResponse> {
    let trimmed = raw.trim().trim_start_matches('>').trim();
    let mut parts = trimmed.splitn(4, ':');
    let status = parts
        .next()
        .ok_or_else(|| anyhow!("empty CR response line"))?;
    let is_ok = match status {
        "OK" => true,
        "ER" => false,
        other => bail!("unexpected CR status prefix '{other}' in line '{trimmed}'"),
    };
    let code_str = parts
        .next()
        .ok_or_else(|| anyhow!("missing CR response code in '{trimmed}'"))?;
    let code: i32 = code_str
        .trim()
        .parse()
        .with_context(|| format!("invalid CR response code '{code_str}' in '{trimmed}'"))?;
    let command = parts.next().unwrap_or("").trim().to_string();
    let argument = parts.next().unwrap_or("").trim().to_string();

    Ok(CrResponse {
        is_ok,
        code,
        command,
        argument,
    })
}

/// Parse the `"X,Y,Z"` payload returned by `RM XYZ`.
pub fn parse_xyz_argument(arg: &str) -> Result<[f64; 3]> {
    let vals: Vec<f64> = arg
        .split(',')
        .map(|s| {
            s.trim()
                .parse::<f64>()
                .with_context(|| format!("invalid float '{s}' in RM XYZ payload '{arg}'"))
        })
        .collect::<Result<Vec<_>>>()?;

    if vals.len() != 3 {
        bail!(
            "expected 3 comma-separated floats in RM XYZ payload, got {} ('{arg}')",
            vals.len()
        );
    }
    if !vals.iter().all(|v| v.is_finite()) {
        bail!("non-finite XYZ values returned by CR instrument: {vals:?}");
    }
    Ok([vals[0], vals[1], vals[2]])
}

/// Map a reported `RC Model` string (e.g. `"CR-100"`, `"CR-300"`) to a canonical Yutani CLI key.
pub fn canonical_key_for_model(model: &str, inst_type: CrInstrumentType) -> &'static str {
    let norm = model.trim().to_ascii_uppercase().replace(['-', ' '], "");
    if norm.contains("CR100") {
        "cr100"
    } else if norm.contains("CR120") {
        "cr120"
    } else if norm.contains("CR250") {
        "cr250"
    } else if norm.contains("CR300") {
        "cr300"
    } else {
        match inst_type {
            CrInstrumentType::Spectroradiometer => "cr300",
            CrInstrumentType::Colorimeter | CrInstrumentType::Photometer => "cr100",
        }
    }
}

/// Low-level line-oriented serial transport abstraction (allows mock unit testing).
pub trait CrTransport: Send {
    fn clear_input(&mut self) -> Result<()>;
    fn write_all(&mut self, data: &[u8]) -> Result<()>;
    fn read_line(&mut self, timeout: Duration) -> Result<String>;
    fn port_label(&self) -> &str;
}

/// POSIX `termios` + `poll` serial transport for Linux (`/dev/ttyACM*`) and macOS (`/dev/cu.usbmodem*`).
pub struct PosixSerialTransport {
    fd: libc::c_int,
    port_path: String,
    read_buf: Vec<u8>,
}

impl PosixSerialTransport {
    /// Open and configure a Colorimetry Research CDC-ACM serial port (115200 8N1, RTS/CTS).
    pub fn open(port_path: &str) -> Result<Self> {
        let c_path = CString::new(port_path)
            .with_context(|| format!("serial port path contains NUL byte: {port_path}"))?;

        let fd = unsafe {
            libc::open(
                c_path.as_ptr(),
                libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            let err = std::io::Error::last_os_error();
            bail!(
                "could not open serial port {port_path}: {err} \
                 (ensure udev rule /etc/udev/rules.d/60-yutani-colorimeters.rules is installed or your user is in the 'dialout' group)"
            );
        }

        let transport = Self {
            fd,
            port_path: port_path.to_string(),
            read_buf: Vec::with_capacity(512),
        };
        transport.configure_termios()?;
        Ok(transport)
    }

    fn configure_termios(&self) -> Result<()> {
        unsafe {
            let mut tio: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(self.fd, &mut tio) != 0 {
                let err = std::io::Error::last_os_error();
                bail!("tcgetattr failed on {}: {err}", self.port_path);
            }

            libc::cfmakeraw(&mut tio);
            // 8N1 + local receiver + hardware flow control (matches CR spec & colour-specio).
            tio.c_cflag &= !(libc::CSIZE | libc::PARENB | libc::CSTOPB);
            tio.c_cflag |= libc::CS8 | libc::CREAD | libc::CLOCAL | libc::CRTSCTS;
            tio.c_cc[libc::VMIN] = 0;
            tio.c_cc[libc::VTIME] = 0;

            if libc::cfsetispeed(&mut tio, libc::B115200) != 0
                || libc::cfsetospeed(&mut tio, libc::B115200) != 0
            {
                let err = std::io::Error::last_os_error();
                bail!("cfsetispeed/cfsetospeed(115200) failed on {}: {err}", self.port_path);
            }

            if libc::tcsetattr(self.fd, libc::TCSANOW, &tio) != 0 {
                let err = std::io::Error::last_os_error();
                bail!("tcsetattr failed on {}: {err}", self.port_path);
            }

            // Assert DTR and RTS so USB CDC-ACM firmware knows a host client is attached.
            let mut modem_bits: libc::c_int = libc::TIOCM_DTR | libc::TIOCM_RTS;
            let _ = libc::ioctl(self.fd, libc::TIOCMBIS as _, &mut modem_bits);

            let _ = libc::tcflush(self.fd, libc::TCIOFLUSH);
        }
        Ok(())
    }

    fn take_buffered_line(&mut self) -> Option<String> {
        if let Some(pos) = self.read_buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = self.read_buf.drain(..=pos).collect();
            let s = String::from_utf8_lossy(&line_bytes)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            return Some(s);
        }
        // Some firmware/echo configurations terminate solely with '\r'.
        if let Some(pos) = self.read_buf.iter().position(|&b| b == b'\r') {
            let line_bytes: Vec<u8> = self.read_buf.drain(..=pos).collect();
            let s = String::from_utf8_lossy(&line_bytes)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            return Some(s);
        }
        None
    }
}

impl Drop for PosixSerialTransport {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe {
                libc::close(self.fd);
            }
            self.fd = -1;
        }
    }
}

impl CrTransport for PosixSerialTransport {
    fn clear_input(&mut self) -> Result<()> {
        self.read_buf.clear();
        unsafe {
            let _ = libc::tcflush(self.fd, libc::TCIFLUSH);
        }
        // Drain any trailing bytes already queued in the kernel tty buffer.
        let mut scratch = [0u8; 256];
        loop {
            let n = unsafe {
                libc::read(
                    self.fd,
                    scratch.as_mut_ptr() as *mut libc::c_void,
                    scratch.len(),
                )
            };
            if n <= 0 {
                break;
            }
        }
        Ok(())
    }

    fn write_all(&mut self, data: &[u8]) -> Result<()> {
        let mut offset = 0;
        let deadline = Instant::now() + Duration::from_secs(2);
        while offset < data.len() {
            let n = unsafe {
                libc::write(
                    self.fd,
                    data[offset..].as_ptr() as *const libc::c_void,
                    data.len() - offset,
                )
            };
            if n > 0 {
                offset += n as usize;
                continue;
            }
            if n < 0 {
                let err = std::io::Error::last_os_error();
                let raw = err.raw_os_error().unwrap_or(0);
                if raw == libc::EINTR {
                    continue;
                }
                if raw == libc::EAGAIN || raw == libc::EWOULDBLOCK {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        bail!("timed out writing to serial port {}", self.port_path);
                    }
                    let mut pfd = libc::pollfd {
                        fd: self.fd,
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    let ms = remaining.as_millis().min(i32::MAX as u128) as libc::c_int;
                    unsafe {
                        libc::poll(&mut pfd, 1, ms);
                    }
                    continue;
                }
                bail!("serial write failed on {}: {err}", self.port_path);
            }
            bail!("serial write returned 0 bytes on {}", self.port_path);
        }
        Ok(())
    }

    fn read_line(&mut self, timeout: Duration) -> Result<String> {
        if let Some(line) = self.take_buffered_line() {
            return Ok(line);
        }

        let deadline = Instant::now() + timeout;
        let mut chunk = [0u8; 256];

        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                bail!(
                    "timed out waiting for CR response on {} after {:.2}s",
                    self.port_path,
                    timeout.as_secs_f64()
                );
            }

            let mut pfd = libc::pollfd {
                fd: self.fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ms = remaining.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
            let rc = unsafe { libc::poll(&mut pfd, 1, ms) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                bail!("serial poll failed on {}: {err}", self.port_path);
            }
            if rc == 0 {
                bail!(
                    "timed out waiting for CR response on {} after {:.2}s",
                    self.port_path,
                    timeout.as_secs_f64()
                );
            }
            if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0
                && (pfd.revents & libc::POLLIN) == 0
            {
                bail!("serial port {} disconnected", self.port_path);
            }

            let n = unsafe {
                libc::read(
                    self.fd,
                    chunk.as_mut_ptr() as *mut libc::c_void,
                    chunk.len(),
                )
            };
            if n > 0 {
                self.read_buf.extend_from_slice(&chunk[..n as usize]);
                if let Some(line) = self.take_buffered_line() {
                    return Ok(line);
                }
            } else if n < 0 {
                let err = std::io::Error::last_os_error();
                let raw = err.raw_os_error().unwrap_or(0);
                if raw == libc::EINTR || raw == libc::EAGAIN || raw == libc::EWOULDBLOCK {
                    continue;
                }
                bail!("serial read failed on {}: {err}", self.port_path);
            } else {
                bail!("serial port {} closed (EOF)", self.port_path);
            }
        }
    }

    fn port_label(&self) -> &str {
        &self.port_path
    }
}

/// Candidate serial port discovered on the host OS before protocol probing.
#[derive(Clone, Debug)]
pub struct CrSerialCandidate {
    pub port_path: String,
    pub vid_pid: Option<(u16, u16)>,
    pub usb_manufacturer: Option<String>,
    pub usb_product: Option<String>,
}

impl CrSerialCandidate {
    fn is_likely_cr(&self) -> bool {
        if self.vid_pid.map(|(v, _)| v) == Some(COLORIMETRY_RESEARCH_VID) {
            return true;
        }
        if let Some(ref m) = self.usb_manufacturer {
            if m.to_ascii_lowercase().contains("colorimetry") {
                return true;
            }
        }
        if let Some(ref p) = self.usb_product {
            let low = p.to_ascii_lowercase();
            if low.contains("colorimetry")
                || low.contains("cr-100")
                || low.contains("cr-120")
                || low.contains("cr-250")
                || low.contains("cr-300")
            {
                return true;
            }
        }
        false
    }
}

/// Inspect `/sys/class/tty/<tty_name>/device` (Linux) for the parent USB device's VID/PID and strings.
fn inspect_linux_tty_usb(tty_name: &str) -> (Option<(u16, u16)>, Option<String>, Option<String>) {
    let start = PathBuf::from("/sys/class/tty")
        .join(tty_name)
        .join("device");
    let Ok(mut cur) = fs::canonicalize(&start) else {
        return (None, None, None);
    };

    for _ in 0..4 {
        let vid_path = cur.join("idVendor");
        let pid_path = cur.join("idProduct");
        if vid_path.is_file() && pid_path.is_file() {
            let vid = fs::read_to_string(&vid_path)
                .ok()
                .and_then(|s| u16::from_str_radix(s.trim(), 16).ok());
            let pid = fs::read_to_string(&pid_path)
                .ok()
                .and_then(|s| u16::from_str_radix(s.trim(), 16).ok());
            let mfr = fs::read_to_string(cur.join("manufacturer"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let prod = fs::read_to_string(cur.join("product"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            return (vid.zip(pid), mfr, prod);
        }
        if !cur.pop() {
            break;
        }
    }
    (None, None, None)
}

/// Enumerate candidate CDC-ACM / USB serial ports on this system.
///
/// On Linux, scans all `/dev/ttyACM*` ports plus any `/dev/ttyUSB*` port whose
/// sysfs USB metadata identifies Colorimetry Research. Ports matching VID `2799`
/// or manufacturer `"Colorimetry"` are prioritised first.
pub fn enumerate_serial_candidates() -> Vec<CrSerialCandidate> {
    let mut candidates = Vec::new();
    let Ok(entries) = fs::read_dir("/dev") else {
        return candidates;
    };

    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy();

        #[cfg(target_os = "macos")]
        let is_candidate = name.starts_with("cu.usbmodem");

        #[cfg(not(target_os = "macos"))]
        let is_candidate = name.starts_with("ttyACM") || name.starts_with("ttyUSB");

        if !is_candidate {
            continue;
        }

        let port_path = format!("/dev/{name}");
        let (vid_pid, usb_manufacturer, usb_product) = inspect_linux_tty_usb(&name);
        let cand = CrSerialCandidate {
            port_path,
            vid_pid,
            usb_manufacturer,
            usb_product,
        };

        // On Linux, only probe `/dev/ttyUSB*` if USB metadata matches Colorimetry Research,
        // avoiding probing unrelated FTDI/CP210x serial adapters.
        if name.starts_with("ttyUSB") && !cand.is_likely_cr() {
            continue;
        }

        candidates.push(cand);
    }

    candidates.sort_by(|a, b| {
        b.is_likely_cr()
            .cmp(&a.is_likely_cr())
            .then_with(|| a.port_path.cmp(&b.port_path))
    });
    candidates
}

/// Active Colorimetry Research measurement session (CR-100 / CR-120 / CR-250 / CR-300).
pub struct CrSession {
    transport: Box<dyn CrTransport>,
    last_cmd_at: Option<Instant>,
    pub key: &'static str,
    pub vid_pid: (u16, u16),
    pub port_path: String,
    pub model_name: String,
    pub instrument_type: CrInstrumentType,
    pub firmware_version: String,
    pub serial_number: String,
    pub speed: Option<CrSpeed>,
    pub exposure_multiplier: u32,
    pub aperture: Option<String>,
    pub user_calib_summary: Option<String>,
    pub active_filters: Option<String>,
}

impl CrSession {
    /// Open a specific serial device path (e.g. `"/dev/ttyACM0"`).
    pub fn open_port(port_path: &str) -> Result<Self> {
        let tty_name = Path::new(port_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let (vid_pid, _, _) = inspect_linux_tty_usb(tty_name);
        let transport = Box::new(PosixSerialTransport::open(port_path)?);
        Self::open_with_transport(
            transport,
            vid_pid.unwrap_or((COLORIMETRY_RESEARCH_VID, 0x0000)),
            true,
        )
    }

    /// Scan candidate serial ports and open the first matching Colorimetry Research instrument.
    ///
    /// `filter_key` may be `None` (any CR probe), `"cr"` (any CR probe), `"cr100"`,
    /// `"cr120"`, `"cr250"`, `"cr300"`, or an explicit `/dev/...` path.
    pub fn open_matching(filter_key: Option<&str>) -> Result<Self> {
        if let Some(key) = filter_key {
            if key.starts_with("/dev/") {
                return Self::open_port(key);
            }
        }

        let wanted = filter_key.map(|k| k.trim().to_ascii_lowercase());
        let candidates = enumerate_serial_candidates();
        if candidates.is_empty() {
            bail!(
                "no USB CDC-ACM serial ports found (/dev/ttyACM*) — check USB cable and `dmesg | grep ttyACM`"
            );
        }

        let mut last_err: Option<anyhow::Error> = None;
        for cand in candidates {
            let transport = match PosixSerialTransport::open(&cand.port_path) {
                Ok(t) => Box::new(t),
                Err(e) => {
                    tracing::debug!("skipping {}: {e:#}", cand.port_path);
                    last_err = Some(e);
                    continue;
                }
            };

            let session = match Self::open_with_transport(
                transport,
                cand.vid_pid.unwrap_or((COLORIMETRY_RESEARCH_VID, 0x0000)),
                true,
            ) {
                Ok(s) => s,
                Err(e) => {
                    tracing::debug!("{} is not a matching CR probe: {e:#}", cand.port_path);
                    continue;
                }
            };

            if let Some(ref want) = wanted {
                if want != "cr" && session.key != want.as_str() {
                    tracing::debug!(
                        "skipping {} ({}) on {} while looking for '{}'",
                        session.model_name,
                        session.key,
                        session.port_path,
                        want
                    );
                    continue;
                }
            }

            return Ok(session);
        }

        if let Some(want) = wanted {
            if let Some(err) = last_err {
                bail!("Colorimetry Research instrument '{want}' not found ({err:#})");
            }
            bail!(
                "Colorimetry Research instrument '{want}' not found on any /dev/ttyACM* port — run `yutani detect` to inspect connected devices"
            );
        }

        if let Some(err) = last_err {
            bail!("no Colorimetry Research instrument found ({err:#})");
        }
        bail!("no Colorimetry Research instrument found on /dev/ttyACM*")
    }

    /// Initialise a session over any [`CrTransport`] (used by both real hardware and unit tests).
    ///
    /// When `enforce_pacing` is `false`, skips the 50ms inter-command sleep (for fast unit tests).
    pub fn open_with_transport(
        transport: Box<dyn CrTransport>,
        vid_pid: (u16, u16),
        enforce_pacing: bool,
    ) -> Result<Self> {
        let port_path = transport.port_label().to_string();
        let mut session = Self {
            transport,
            last_cmd_at: None,
            key: "cr100",
            vid_pid,
            port_path,
            model_name: String::from("Colorimetry Research"),
            instrument_type: CrInstrumentType::Colorimeter,
            firmware_version: String::from("—"),
            serial_number: String::from("—"),
            speed: None,
            exposure_multiplier: 1,
            aperture: None,
            user_calib_summary: None,
            active_filters: None,
        };

        // 1. Identify instrument type with a short discovery timeout.
        let (type_resp, saw_echo) = session
            .send_raw_command("RC InstrumentType", PROBE_TIMEOUT, enforce_pacing)
            .map_err(|e| e.into_anyhow("RC InstrumentType"))?;

        // If the terminal ECHO toggle was left ON (e.g. from `screen`), turn it OFF now.
        if saw_echo {
            tracing::info!("CR probe on {} had ECHO enabled; disabling ECHO", session.port_path);
            let _ = session.send_raw_command("E", PROBE_TIMEOUT, enforce_pacing);
        }

        let inst_type = CrInstrumentType::parse(&type_resp.argument)?;
        if inst_type == CrInstrumentType::Photometer {
            bail!(
                "Colorimetry Research device on {} is a Photometer (InstrumentType=0); Yutani requires tristimulus XYZ output (CR-100 / CR-250 / CR-300)",
                session.port_path
            );
        }
        session.instrument_type = inst_type;

        // 2. Query model, serial number, and firmware version.
        let model_raw = session
            .send_command("RC Model", CMD_TIMEOUT, enforce_pacing)?
            .argument;
        session.key = canonical_key_for_model(&model_raw, inst_type);
        session.model_name = if model_raw.is_empty() {
            format!("Colorimetry Research {}", session.key.to_ascii_uppercase())
        } else {
            format!("Colorimetry Research {model_raw}")
        };

        if let Ok(resp) = session.send_command("RC ID", CMD_TIMEOUT, enforce_pacing) {
            if !resp.argument.is_empty() {
                session.serial_number = resp.argument;
            }
        }
        if let Ok(resp) = session.send_command("RC Firmware", CMD_TIMEOUT, enforce_pacing) {
            if !resp.argument.is_empty() {
                session.firmware_version = resp.argument;
            }
        }

        // 3. Configure safe auto-exposure measurement mode WITHOUT calling `SM Reset`,
        //    so any user-stored CR-100 matrix/match calibration or CR-300 speed preference stays intact.
        let _ = session.send_command("SM Mode 0", CMD_TIMEOUT, enforce_pacing);
        let _ = session.send_command("SM ExposureMode 0", CMD_TIMEOUT, enforce_pacing);

        if let Ok(resp) = session.send_command("RS ExposureX", CMD_TIMEOUT, enforce_pacing) {
            if let Ok(n) = resp.argument.trim().parse::<u32>() {
                session.exposure_multiplier = n.clamp(1, 50);
            }
        }

        if let Ok(resp) = session.send_command("RS Aperture", CMD_TIMEOUT, enforce_pacing) {
            if !resp.argument.is_empty() {
                session.aperture = Some(resp.argument);
            }
        }

        match inst_type {
            CrInstrumentType::Colorimeter => {
                let _ = session.send_command("SM RangeMode 0", CMD_TIMEOUT, enforce_pacing);
                session.user_calib_summary = session.query_user_calib_summary(enforce_pacing);
                if let Ok(resp) = session.send_command("RS Filter", CMD_TIMEOUT, enforce_pacing) {
                    let f = resp.argument.trim();
                    if !f.is_empty() && !f.eq_ignore_ascii_case("none") {
                        session.active_filters = Some(f.to_string());
                        tracing::warn!(
                            "{} has active optical filter(s): {}",
                            session.model_name,
                            f
                        );
                    }
                }
            }
            CrInstrumentType::Spectroradiometer => {
                if let Ok(resp) = session.send_command("RS Speed", CMD_TIMEOUT, enforce_pacing) {
                    session.speed = CrSpeed::parse(&resp.argument);
                }
            }
            CrInstrumentType::Photometer => unreachable!(),
        }

        tracing::info!(
            "initialised {} on {} ({:04x}:{:04x}) FW={} SN={} type={:?} speed={:?} expX={} calib={:?}",
            session.model_name,
            session.port_path,
            session.vid_pid.0,
            session.vid_pid.1,
            session.firmware_version,
            session.serial_number,
            session.instrument_type,
            session.speed,
            session.exposure_multiplier,
            session.user_calib_summary
        );

        Ok(session)
    }

    fn query_user_calib_summary(&mut self, enforce_pacing: bool) -> Option<String> {
        let mode_resp = self
            .send_command("RS UserCalibMode", CMD_TIMEOUT, enforce_pacing)
            .ok()?;
        let mode = mode_resp.argument.trim();
        if mode.is_empty() || mode.eq_ignore_ascii_case("none") || mode.eq_ignore_ascii_case("disabled") {
            return Some(String::from("None (factory matrix)"));
        }

        if mode.to_ascii_lowercase().contains("matrix") {
            let mat_id = self
                .send_command("RS Matrix", CMD_TIMEOUT, enforce_pacing)
                .ok()
                .map(|r| r.argument)
                .unwrap_or_default();
            if !mat_id.is_empty() {
                if let Ok((_, lines)) =
                    self.send_multiline_command("RC Matrix", CMD_TIMEOUT, enforce_pacing)
                {
                    for line in lines {
                        // Format: `<id>,<name>,...`
                        let mut cols = line.splitn(3, ',');
                        if let (Some(id), Some(name)) = (cols.next(), cols.next()) {
                            if id.trim() == mat_id.trim() {
                                return Some(format!("Matrix #{mat_id} ({})", name.trim()));
                            }
                        }
                    }
                }
                return Some(format!("Matrix #{mat_id}"));
            }
        } else if mode.to_ascii_lowercase().contains("match") {
            let match_id = self
                .send_command("RS Match", CMD_TIMEOUT, enforce_pacing)
                .ok()
                .map(|r| r.argument)
                .unwrap_or_default();
            if !match_id.is_empty() {
                if let Ok((_, lines)) =
                    self.send_multiline_command("RC Match", CMD_TIMEOUT, enforce_pacing)
                {
                    for line in lines {
                        let mut cols = line.splitn(3, ',');
                        if let (Some(id), Some(name)) = (cols.next(), cols.next()) {
                            if id.trim() == match_id.trim() {
                                return Some(format!("Match #{match_id} ({})", name.trim()));
                            }
                        }
                    }
                }
                return Some(format!("Match #{match_id}"));
            }
        }

        Some(mode.to_string())
    }

    fn pace(&mut self, enforce_pacing: bool) {
        if !enforce_pacing {
            return;
        }
        if let Some(last) = self.last_cmd_at {
            let elapsed = last.elapsed();
            if elapsed < MIN_CMD_INTERVAL {
                thread::sleep(MIN_CMD_INTERVAL - elapsed);
            }
        }
    }

    fn send_raw_command(
        &mut self,
        cmd: &str,
        timeout: Duration,
        enforce_pacing: bool,
    ) -> std::result::Result<(CrResponse, bool), CrCmdError> {
        self.pace(enforce_pacing);
        self.transport
            .clear_input()
            .map_err(CrCmdError::Transport)?;

        let wire = format!("{cmd}\n");
        self.transport
            .write_all(wire.as_bytes())
            .map_err(CrCmdError::Transport)?;
        self.last_cmd_at = Some(Instant::now());

        let mut saw_echo = false;
        for _ in 0..=MAX_ECHO_SKIP_LINES {
            let line = self
                .transport
                .read_line(timeout)
                .map_err(CrCmdError::Transport)?;
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed == ">" {
                if trimmed == ">" {
                    saw_echo = true;
                }
                continue;
            }
            if trimmed.trim_start_matches('>').trim() == cmd {
                saw_echo = true;
                continue;
            }

            if trimmed.starts_with('>') {
                saw_echo = true;
            }

            let resp = parse_response_line(trimmed).map_err(CrCmdError::Transport)?;
            if !resp.is_ok {
                return Err(CrCmdError::Device {
                    code: resp.code,
                    command: resp.command,
                    message: resp.argument,
                });
            }
            if resp.code > 0 {
                tracing::warn!(
                    "CR warning on '{cmd}': OK:{}:{}:{}",
                    resp.code,
                    resp.command,
                    resp.argument
                );
            }
            return Ok((resp, saw_echo));
        }

        Err(CrCmdError::Transport(anyhow!(
            "exceeded echo skip limit waiting for CR response to '{cmd}' on {}",
            self.port_path
        )))
    }

    fn send_command(
        &mut self,
        cmd: &str,
        timeout: Duration,
        enforce_pacing: bool,
    ) -> Result<CrResponse> {
        self.send_raw_command(cmd, timeout, enforce_pacing)
            .map(|(r, _)| r)
            .map_err(|e| e.into_anyhow(cmd))
    }

    fn send_multiline_command(
        &mut self,
        cmd: &str,
        timeout: Duration,
        enforce_pacing: bool,
    ) -> Result<(CrResponse, Vec<String>)> {
        let header = self.send_command(cmd, timeout, enforce_pacing)?;
        let count: usize = header.argument.trim().parse().unwrap_or(0);
        let mut lines = Vec::with_capacity(count);
        for _ in 0..count {
            let line = self.transport.read_line(Duration::from_millis(500))?;
            lines.push(line);
        }
        Ok((header, lines))
    }

    /// Compute the measurement timeout based on instrument type, speed, and exposure multiplier.
    pub fn measure_timeout(&self) -> Duration {
        let base = match self.instrument_type {
            CrInstrumentType::Spectroradiometer => {
                self.speed.unwrap_or(CrSpeed::Normal).base_timeout()
            }
            CrInstrumentType::Colorimeter | CrInstrumentType::Photometer => {
                Duration::from_secs(15)
            }
        };
        let mult = self.exposure_multiplier.clamp(1, 50);
        base.saturating_mul(mult).min(Duration::from_secs(180))
    }

    /// Human-readable protocol summary for UI and diagnostic logs.
    pub fn protocol_summary(&self) -> String {
        let mut parts = vec![format!(
            "CR Serial ({}, {})",
            self.instrument_type.label(),
            self.port_path
        )];
        if let Some(speed) = self.speed {
            parts.push(format!("Speed={}", speed.label()));
        }
        if let Some(ref calib) = self.user_calib_summary {
            parts.push(format!("Calib={calib}"));
        }
        parts.join(" // ")
    }

    /// Trigger a measurement (`M`) and fetch CIE 1931 2° tristimulus XYZ (`RM XYZ`) in cd/m².
    pub fn measure(&mut self) -> Result<XyzReading> {
        self.measure_inner(true)
    }

    fn measure_inner(&mut self, enforce_pacing: bool) -> Result<XyzReading> {
        let timeout = self.measure_timeout();
        match self.send_raw_command("M", timeout, enforce_pacing) {
            Ok(_) => {}
            // Error -304 (too low for range) / -305 (too low or unmeasurable) occur on
            // zero-emission OLED black patches; return 0.0 cd/m² rather than aborting sweeps.
            Err(CrCmdError::Device {
                code: -304 | -305,
                message,
                ..
            }) => {
                tracing::debug!(
                    "{} reported unmeasurably dark patch ({}); returning 0.0 cd/m²",
                    self.model_name,
                    message
                );
                return Ok(XyzReading {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    raw_counts: [0; 3],
                    secondary_raw_counts: [0; 3],
                    secondary_xyz: [0.0; 3],
                    net_counts: [0.0; 3],
                    sample_count: 1,
                });
            }
            Err(e) => return Err(e.into_anyhow("M")),
        }

        let xyz_resp = self.send_command("RM XYZ", CMD_TIMEOUT, enforce_pacing)?;
        let xyz = parse_xyz_argument(&xyz_resp.argument)?;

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

    /// Adaptive optical measurement.
    ///
    /// - On spectroradiometers (CR-250 / CR-300), auto-exposure already integrates deeply on
    ///   low-luminance patches, so a single measurement is returned to avoid multi-minute waits.
    /// - On colorimeters (CR-100 / CR-120), averages 3 samples below 0.5 cd/m² when
    ///   `dark_averaging` is enabled (skipping extra reads on pure-black `0.0` readings).
    pub fn measure_adaptive(&mut self, dark_averaging: bool) -> Result<XyzReading> {
        self.measure_adaptive_inner(dark_averaging, true)
    }

    fn measure_adaptive_inner(
        &mut self,
        dark_averaging: bool,
        enforce_pacing: bool,
    ) -> Result<XyzReading> {
        let first = self.measure_inner(enforce_pacing)?;
        if !dark_averaging
            || self.instrument_type == CrInstrumentType::Spectroradiometer
            || first.y <= 0.0
            || first.y > 0.5
        {
            return Ok(first);
        }

        const EXTRA_SAMPLES: usize = 2;
        let total = 1 + EXTRA_SAMPLES;
        let mut sum_x = first.x;
        let mut sum_y = first.y;
        let mut sum_z = first.z;
        for _ in 0..EXTRA_SAMPLES {
            let r = self.measure_inner(enforce_pacing)?;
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

/// Scan CDC-ACM serial ports for connected Colorimetry Research probes and print details.
///
/// Returns the number of recognised CR instruments discovered.
pub fn detect_serial() -> usize {
    let candidates = enumerate_serial_candidates();
    let mut found = 0usize;

    for cand in candidates {
        let transport = match PosixSerialTransport::open(&cand.port_path) {
            Ok(t) => Box::new(t),
            Err(e) => {
                // Only warn loudly if USB metadata confirms this is a Colorimetry Research probe.
                if cand.is_likely_cr() {
                    println!("  Colorimetry Research probe (permission / port error)");
                    println!("    Serial port   {}", cand.port_path);
                    if let Some((v, p)) = cand.vid_pid {
                        println!("    VID:PID       {v:04x}:{p:04x}");
                    }
                    println!("    Error         {e:#}");
                    println!();
                }
                continue;
            }
        };

        let Ok(session) = CrSession::open_with_transport(
            transport,
            cand.vid_pid.unwrap_or((COLORIMETRY_RESEARCH_VID, 0x0000)),
            true,
        ) else {
            continue;
        };

        found += 1;
        println!("  {} [Serial CDC-ACM]", session.model_name);
        println!("    CLI key       {}", session.key);
        println!("    Serial port   {}", session.port_path);
        if let Some((v, p)) = cand.vid_pid {
            println!("    VID:PID       {v:04x}:{p:04x}");
        } else {
            println!("    VID:PID       {:04x}:???? (serial)", session.vid_pid.0);
        }
        println!(
            "    Driver        native (Colorimetry Research Serial) [experimental (protocol-tested)]"
        );
        println!("    Type          {}", session.instrument_type.label());
        println!("    Firmware      {}", session.firmware_version);
        println!("    Serial        {}", session.serial_number);
        if let Some(ref ap) = session.aperture {
            println!("    Aperture      {ap}");
        }
        if let Some(speed) = session.speed {
            println!("    Speed         {}", speed.label());
        }
        if let Some(ref calib) = session.user_calib_summary {
            println!("    Calibration   {calib}");
        }
        if let Some(ref filters) = session.active_filters {
            println!("    Filters       {filters}");
        }
        println!();
    }

    found
}

/// Non-intrusive check for whether any Colorimetry Research serial candidate exists on the bus.
pub fn has_likely_cr_serial_port() -> bool {
    enumerate_serial_candidates()
        .iter()
        .any(|c| c.is_likely_cr())
}

/// Helper to check whether a CLI `--device` string targets a Colorimetry Research instrument.
pub fn is_cr_device_arg(arg: &str) -> bool {
    if arg.starts_with("/dev/") {
        return true;
    }
    matches!(
        arg.trim().to_ascii_lowercase().as_str(),
        "cr" | "cr100" | "cr-100" | "cr120" | "cr-120" | "cr250" | "cr-250" | "cr300" | "cr-300"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct MockCrTransport {
        port: String,
        sent: Vec<String>,
        responses: VecDeque<Vec<String>>,
    }

    impl MockCrTransport {
        fn new(responses: Vec<Vec<&str>>) -> Self {
            Self {
                port: String::from("/dev/ttyACM0"),
                sent: Vec::new(),
                responses: responses
                    .into_iter()
                    .map(|group| group.into_iter().map(String::from).collect())
                    .collect(),
            }
        }
    }

    impl CrTransport for MockCrTransport {
        fn clear_input(&mut self) -> Result<()> {
            Ok(())
        }

        fn write_all(&mut self, data: &[u8]) -> Result<()> {
            let cmd = String::from_utf8_lossy(data)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            self.sent.push(cmd);
            Ok(())
        }

        fn read_line(&mut self, _timeout: Duration) -> Result<String> {
            while let Some(front) = self.responses.front_mut() {
                if !front.is_empty() {
                    return Ok(front.remove(0));
                }
                self.responses.pop_front();
            }
            bail!("MockCrTransport ran out of canned responses")
        }

        fn port_label(&self) -> &str {
            &self.port
        }
    }

    #[test]
    fn parses_ok_warning_and_error_responses() {
        let ok = parse_response_line("OK:0:RM XYZ:1.737e+00,1.685e+00,1.830e+00\r\n").unwrap();
        assert!(ok.is_ok);
        assert_eq!(ok.code, 0);
        assert_eq!(ok.command, "RM XYZ");
        assert_eq!(ok.argument, "1.737e+00,1.685e+00,1.830e+00");

        let warn = parse_response_line("OK:100:M:Light intensity too low for automatic sync").unwrap();
        assert!(warn.is_ok);
        assert_eq!(warn.code, 100);

        let err = parse_response_line("ER:-305:M:Light intensity too low or unmeasurable").unwrap();
        assert!(!err.is_ok);
        assert_eq!(err.code, -305);
        assert_eq!(err.argument, "Light intensity too low or unmeasurable");

        // Preserves colons inside payload/message.
        let with_colon = parse_response_line("ER:-554:SM Aperture:Invalid argument:-1").unwrap();
        assert_eq!(with_colon.argument, "Invalid argument:-1");

        // Strips stray echo prompt prefix.
        let prompted = parse_response_line(">OK:0:RC Model:CR-300").unwrap();
        assert_eq!(prompted.argument, "CR-300");
    }

    #[test]
    fn parses_scientific_xyz_payload() {
        let xyz = parse_xyz_argument("9.5047e+01, 1.0000e+02, 1.0888e+02").unwrap();
        assert!((xyz[0] - 95.047).abs() < 1e-6);
        assert!((xyz[1] - 100.0).abs() < 1e-6);
        assert!((xyz[2] - 108.88).abs() < 1e-6);

        assert!(parse_xyz_argument("1.0,2.0").is_err());
        assert!(parse_xyz_argument("NaN,1.0,1.0").is_err());
    }

    #[test]
    fn cr100_init_preserves_matrix_and_handles_dark_patch_and_warnings() {
        let mock = MockCrTransport::new(vec![
            vec!["OK:0:RC InstrumentType:1"],
            vec!["OK:0:RC Model:CR-100"],
            vec!["OK:0:RC ID:A00102"],
            vec!["OK:0:RC Firmware:1.36"],
            vec!["OK:0:SM Mode:No errors"],
            vec!["OK:0:ExposureMode:No errors"],
            vec!["OK:0:RS ExposureX:1"],
            vec!["OK:0:RS Aperture:5 deg"],
            vec!["OK:0:RangeMode:No errors"],
            vec!["OK:0:RS UserCalibMode:Matrix"],
            vec!["OK:0:RS Matrix:2"],
            vec![
                "OK:0:RC Matrix:2",
                "1,LG WOLED",
                "2,Sony BVM-HX310",
            ],
            vec!["OK:0:RS Filter:None"],
            // Measurement 1: normal bright patch with sync warning 101
            vec!["OK:101:M:Cannot sync to constant light source"],
            vec!["OK:0:RM XYZ:9.5047e+01,1.0000e+02,1.0888e+02"],
            // Measurement 2: OLED black patch -> ER:-305 -> graceful 0.0 cd/m²
            vec!["ER:-305:M:Light intensity too low or unmeasurable"],
        ]);

        let mut session =
            CrSession::open_with_transport(Box::new(mock), (COLORIMETRY_RESEARCH_VID, 0x0001), false)
                .unwrap();

        assert_eq!(session.key, "cr100");
        assert_eq!(session.model_name, "Colorimetry Research CR-100");
        assert_eq!(session.instrument_type, CrInstrumentType::Colorimeter);
        assert_eq!(session.serial_number, "A00102");
        assert_eq!(session.firmware_version, "1.36");
        assert_eq!(
            session.user_calib_summary.as_deref(),
            Some("Matrix #2 (Sony BVM-HX310)")
        );

        let r1 = session.measure_inner(false).unwrap();
        assert!((r1.y - 100.0).abs() < 1e-6);
        assert_eq!(r1.sample_count, 1);

        let r2 = session.measure_inner(false).unwrap();
        assert_eq!(r2.x, 0.0);
        assert_eq!(r2.y, 0.0);
        assert_eq!(r2.z, 0.0);
    }

    #[test]
    fn cr300_init_and_single_sample_adaptive_measure() {
        let mock = MockCrTransport::new(vec![
            // Simulate ECHO accidentally left ON during first command
            vec![">RC InstrumentType", "OK:0:RC InstrumentType:2"],
            vec!["OK:0:E:No errors"],
            vec!["OK:0:RC Model:CR-300"],
            vec!["OK:0:RC ID:S00420"],
            vec!["OK:0:RC Firmware:1.36"],
            vec!["OK:0:SM Mode:No errors"],
            vec!["OK:0:ExposureMode:No errors"],
            vec!["OK:0:RS ExposureX:2"],
            vec!["OK:0:RS Aperture:2 deg"],
            vec!["OK:0:RS Speed:Fast"],
            // Dark shadow patch (0.12 cd/m²): CR-300 should NOT do 3x software averaging
            vec!["OK:0:M:No errors"],
            vec!["OK:0:RM XYZ:1.14e-01,1.20e-01,1.30e-01"],
        ]);

        let mut session =
            CrSession::open_with_transport(Box::new(mock), (COLORIMETRY_RESEARCH_VID, 0x0002), false)
                .unwrap();

        assert_eq!(session.key, "cr300");
        assert_eq!(session.model_name, "Colorimetry Research CR-300");
        assert_eq!(session.instrument_type, CrInstrumentType::Spectroradiometer);
        assert_eq!(session.speed, Some(CrSpeed::Fast));
        assert_eq!(session.exposure_multiplier, 2);
        assert_eq!(session.measure_timeout(), Duration::from_secs(30));

        let r = session.measure_adaptive_inner(true, false).unwrap();
        assert!((r.y - 0.12).abs() < 1e-6);
        assert_eq!(r.sample_count, 1);
    }

    #[test]
    fn cr100_dark_averaging_averages_three_samples_below_half_nit() {
        let mock = MockCrTransport::new(vec![
            vec!["OK:0:RC InstrumentType:1"],
            vec!["OK:0:RC Model:CR-100"],
            vec!["OK:0:RC ID:A00999"],
            vec!["OK:0:RC Firmware:1.36"],
            vec!["OK:0:SM Mode:No errors"],
            vec!["OK:0:ExposureMode:No errors"],
            vec!["OK:0:RS ExposureX:1"],
            vec!["OK:0:RS Aperture:5 deg"],
            vec!["OK:0:RangeMode:No errors"],
            vec!["OK:0:RS UserCalibMode:None"],
            vec!["OK:0:RS Filter:None"],
            // 3 dark samples at ~0.20 cd/m²
            vec!["OK:0:M:No errors"],
            vec!["OK:0:RM XYZ:0.18,0.19,0.21"],
            vec!["OK:0:M:No errors"],
            vec!["OK:0:RM XYZ:0.20,0.20,0.22"],
            vec!["OK:0:M:No errors"],
            vec!["OK:0:RM XYZ:0.22,0.21,0.23"],
        ]);

        let mut session =
            CrSession::open_with_transport(Box::new(mock), (COLORIMETRY_RESEARCH_VID, 0x0001), false)
                .unwrap();

        let r = session.measure_adaptive_inner(true, false).unwrap();
        assert_eq!(r.sample_count, 3);
        assert!((r.x - 0.20).abs() < 1e-6);
        assert!((r.y - 0.20).abs() < 1e-6);
        assert!((r.z - 0.22).abs() < 1e-6);
    }

    #[test]
    fn rejects_photometer_and_maps_model_keys() {
        assert_eq!(
            canonical_key_for_model("CR-100", CrInstrumentType::Colorimeter),
            "cr100"
        );
        assert_eq!(
            canonical_key_for_model("CR-120", CrInstrumentType::Colorimeter),
            "cr120"
        );
        assert_eq!(
            canonical_key_for_model("CR-250", CrInstrumentType::Spectroradiometer),
            "cr250"
        );
        assert_eq!(
            canonical_key_for_model("CR-300", CrInstrumentType::Spectroradiometer),
            "cr300"
        );

        let mock = MockCrTransport::new(vec![vec!["OK:0:RC InstrumentType:0"]]);
        let res = CrSession::open_with_transport(Box::new(mock), (COLORIMETRY_RESEARCH_VID, 0), false);
        assert!(res.is_err());
    }
}
