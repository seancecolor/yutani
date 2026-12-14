// Copyright 2026 Visitant Media LLC
// Yutani - Building Better Color profiles

mod driver;
mod gui;
mod icc;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "yutani", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Scan USB and HID buses for supported colorimeters
    Detect {
        #[arg(long)]
        all: bool,
    },
    /// Probe a connected colorimeter and take a diagnostic sample reading
    Probe {
        /// Optional device key (e.g. spyderx2, spyderpro, spyder5, i1d2, smile, huey, colorhug, i1d3, dtp94, hcfr)
        #[arg(long)]
        device: Option<String>,
    },
    /// Take a spot measurement and generate a baseline ICC profile
    Calibrate {
        /// Optional colorimeter key (defaults to first detected instrument)
        #[arg(long)]
        device: Option<String>,
        /// Display model target (pa32ucdm, pa279crv, mq16ahe)
        #[arg(short, long, default_value = "pa32ucdm")]
        display: String,
        /// Target color gamut space (rec709, p3, native)
        #[arg(long, default_value = "rec709")]
        gamut: String,
        /// Target gamma exponent (e.g. 2.4, 2.2, 2.6)
        #[arg(short, long, default_value_t = 2.4)]
        gamma: f64,
        /// Use pure power-law gamma instead of BT.1886 black-level compensation
        #[arg(long)]
        pure_power: bool,
        /// Use IEC 61966-2-1 sRGB piecewise curve
        #[arg(long)]
        srgb: bool,
        /// Disable panel-specific 3x3 CCMX spectral colorimeter compensation
        #[arg(long)]
        no_ccmx: bool,
    },
    /// Export the Yutani application icon as a standalone PNG file
    ExportIcon {
        /// Destination PNG path
        #[arg(short, long)]
        output: std::path::PathBuf,
        /// Square icon dimension in pixels (e.g. 256, 128, 64, 48)
        #[arg(short, long, default_value_t = 256)]
        size: u32,
    },
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "yutani=info".into()),
        )
        .init();

    let cli = Cli::parse();

    if let Some(cmd) = cli.command {
        match cmd {
            Command::Detect { all } => driver::detect(all)?,
            Command::Probe { device } => driver::ColorimeterSession::probe(device.as_deref())?,
            Command::Calibrate {
                device,
                display,
                gamut,
                gamma,
                pure_power,
                srgb,
                no_ccmx,
            } => {
                let target_display = icc::DisplayTarget::from_cli_str(&display);
                let target_gamut = icc::ColorGamut::from_cli_str(&gamut);
                let eotf = if srgb {
                    icc::EotfConfig::Srgb
                } else if pure_power {
                    icc::EotfConfig::PurePower { gamma }
                } else {
                    icc::EotfConfig::Bt1886 { gamma }
                };
                println!(
                    "Starting CLI spot measurement & profile generation for {} [{}] ({})...",
                    target_display.full_name(),
                    target_gamut.display_label(),
                    eotf.display_label()
                );
                match driver::ColorimeterSession::open(device.as_deref()) {
                    Ok(mut session) => {
                        let meta = session.metadata();
                        let apply_ccmx = !no_ccmx && meta.backend.is_native_spyderx();
                        let raw_reading = session.measure_adaptive(true)?;
                        let reading = if apply_ccmx {
                            raw_reading.apply_ccmx(target_display.ccmx_matrix())
                        } else {
                            raw_reading
                        };
                        let (x, y, lum) = reading.to_xyy();
                        let ccmx_label = if apply_ccmx {
                            target_display.ccmx_label()
                        } else if no_ccmx {
                            "OFF"
                        } else {
                            "OFF (built-in CCMX is SpyderX-only)"
                        };
                        println!(
                            "Instrument: {} ({:04x}:{:04x}, {})",
                            meta.model_name, meta.vid_pid.0, meta.vid_pid.1, meta.protocol_name
                        );
                        println!(
                            "Measured current screen: {:.3} cd/m² (CIE xy = {:.4}, {:.4}, samples = {}, CCMX = {})",
                            lum,
                            x,
                            y,
                            reading.sample_count,
                            ccmx_label
                        );
                        let white_lum = if lum > 5.0 {
                            lum
                        } else {
                            target_display.default_target_nits()
                        };
                        icc::generate_bt1886_profile_with_eotf(
                            target_display,
                            target_gamut,
                            white_lum,
                            target_display.fallback_black_nits(),
                            eotf,
                        );
                    }
                    Err(e) => {
                        println!(
                            "Sensor unavailable ({e:#}); generating baseline profile for {}...",
                            target_display.full_name()
                        );
                        icc::generate_bt1886_profile_with_eotf(
                            target_display,
                            target_gamut,
                            target_display.default_target_nits(),
                            target_display.fallback_black_nits(),
                            eotf,
                        );
                    }
                }
            }
            Command::ExportIcon { output, size } => {
                gui::export_yutani_png_icon(&output, size)?;
                println!(
                    "Exported {}x{} Yutani PNG icon to {}",
                    size,
                    size,
                    output.display()
                );
            }
        }
    } else {
        gui::run_gui().map_err(|e| anyhow::anyhow!("GUI error: {e}"))?;
    }

    Ok(())
}
