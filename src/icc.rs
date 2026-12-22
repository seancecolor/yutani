use std::path::{Path, PathBuf};
use anyhow::{Context, Result};
use lcms2::{
    CIExyY, CIExyYTRIPLE, Locale, Profile, Tag, TagSignature, ToneCurve, ToneCurveRef, MLU,
};

use crate::driver::spyder::XyzReading;

/// Underlying panel emitter / backlight technology governing APL behavior,
/// black-floor expectations, and optional SpyderX-family spectral CCMX compensation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelTech {
    /// Samsung Quantum-Dot OLED (narrow-band RGB emission, true zero black, ABL-sensitive).
    QdOled,
    /// LG WRBG / WOLED (white subpixel + color filters, true zero black, ABL-sensitive).
    Woled,
    /// Direct RGB / JOLED / Tandem OLED (true zero black, ABL-sensitive).
    RgbOled,
    /// Wide-gamut PFS/KSF phosphor W-LED IPS (~1000:1–1500:1 contrast).
    PfsWledIps,
    /// High-contrast IPS Black (~2000:1 native contrast, PFS W-LED backlight).
    IpsBlack,
    /// Mini-LED / Quantum-Dot Enhancement Film (QDEF) LCD with local dimming.
    MiniLedQdef,
    /// Dual-layer reference LCD (e.g. Sony BVM-HX310/HX3110; near-OLED black floor without ABL).
    DualLayerLcd,
    /// Standard sRGB W-LED IPS (~1000:1 contrast).
    StandardWledIps,
}

impl PanelTech {
    pub fn is_oled(self) -> bool {
        matches!(self, Self::QdOled | Self::Woled | Self::RgbOled)
    }

    pub fn fallback_black_nits(self) -> f64 {
        match self {
            Self::QdOled | Self::Woled | Self::RgbOled => 0.0005,
            Self::DualLayerLcd => 0.001,
            Self::MiniLedQdef => 0.02,
            Self::IpsBlack => 0.05,
            Self::PfsWledIps | Self::StandardWledIps => 0.10,
        }
    }

    /// 3x3 Colorimeter Correction Matrix (CCMX) compensating for SpyderX2 / SpyderPro
    /// filter metameric shift on common panel emission spectra.
    /// Row-normalized to preserve CIE D65 whitepoint (`[0.95047, 1.00000, 1.08883]`) without tinting.
    pub fn ccmx_matrix(self) -> [[f64; 3]; 3] {
        match self {
            // QD-OLED (narrow-band Quantum-Dot RGB)
            Self::QdOled => [
                [1.0032, -0.0020, -0.0010],
                [0.0012, 0.9990, -0.0001],
                [-0.0006, -0.0018, 1.0022],
            ],
            // LG WOLED / WRBG OLED
            Self::Woled => [
                [1.0022, -0.0014, -0.0006],
                [0.0009, 0.9992, -0.0001],
                [-0.0004, -0.0011, 1.0014],
            ],
            // Direct RGB / JOLED OLED
            Self::RgbOled => [
                [1.0026, -0.0016, -0.0008],
                [0.0010, 0.9991, -0.0001],
                [-0.0005, -0.0014, 1.0017],
            ],
            // Wide-gamut PFS/KSF phosphor W-LED IPS & IPS Black
            Self::PfsWledIps | Self::IpsBlack => [
                [1.0020, -0.0013, -0.0006],
                [0.0008, 0.9993, -0.0001],
                [-0.0004, -0.0010, 1.0013],
            ],
            // Mini-LED / QDEF Quantum-Dot LCD & Dual-Layer Reference LCD
            Self::MiniLedQdef | Self::DualLayerLcd => [
                [1.0025, -0.0015, -0.0008],
                [0.0009, 0.9992, -0.0001],
                [-0.0005, -0.0013, 1.0016],
            ],
            // Standard sRGB W-LED IPS
            Self::StandardWledIps => [
                [1.0010, -0.0006, -0.0003],
                [0.0004, 0.9997, -0.0001],
                [-0.0002, -0.0005, 1.0006],
            ],
        }
    }

    pub fn ccmx_label(self) -> &'static str {
        match self {
            Self::QdOled => "QD-OLED 3x3 CCMX (Narrow-Band Quantum Dot Spectral Compensation)",
            Self::Woled => "WOLED 3x3 CCMX (LG WRBG OLED Spectral Compensation)",
            Self::RgbOled => "RGB-OLED 3x3 CCMX (Emissive RGB OLED Spectral Compensation)",
            Self::PfsWledIps => "PFS W-LED 3x3 CCMX (Wide-Gamut IPS Spectral Compensation)",
            Self::IpsBlack => "IPS Black 3x3 CCMX (PFS W-LED 2000:1 IPS Spectral Compensation)",
            Self::MiniLedQdef => "Mini-LED QDEF 3x3 CCMX (Quantum-Dot LCD Spectral Compensation)",
            Self::DualLayerLcd => "Dual-Layer LCD 3x3 CCMX (Reference Mastering LCD Compensation)",
            Self::StandardWledIps => "Standard W-LED 3x3 CCMX (sRGB IPS Spectral Compensation)",
        }
    }
}

/// Built-in display presets for common colorist/grading monitors plus generic panel-tech fallbacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DisplayTarget {
    // --- ASUS ProArt & ZenScreen ---
    /// ASUS ProArt PA32UCDM — 31.5" 4K UHD 240Hz QD-OLED reference monitor.
    #[default]
    Pa32Ucdm,
    /// ASUS ProArt PA32UCG / PA32UCX — 32" 4K Mini-LED HDR reference monitor.
    Pa32Ucg,
    /// ASUS ProArt PA279CRV — 27" 4K UHD IPS LED monitor (~1000:1 contrast).
    Pa279Crv,
    /// ASUS ZenScreen MQ16AHE — 15.6" FHD Portable OLED monitor.
    Mq16Ahe,

    // --- Flanders Scientific (FSI) ---
    /// Flanders Scientific XMP310 — 31.5" 4K QD-OLED mastering monitor.
    FsiXmp310,
    /// Flanders Scientific DM241 / DM242 — 24" FHD broadcast reference IPS.
    FsiDm242,
    /// Flanders Scientific DM220 — 21.6" FHD RGB OLED broadcast monitor.
    FsiDm220,

    // --- LG OLED & UltraFine ---
    /// LG OLED C2 / C3 / C4 / G4 — 4K WOLED client/grading TV.
    LgOledC,
    /// LG UltraFine 32EP950 / 27EP950 — 27"/31.5" 4K JOLED RGB OLED reference monitor.
    Lg32Ep950,

    // --- Sony Professional ---
    /// Sony BVM-HX310 / HX3110 — 31" 4K Dual-Layer LCD mastering monitor.
    SonyBvmHx310,
    /// Sony PVM-X2400 — 24" 4K Trimaster IPS grading monitor.
    SonyPvmX2400,

    // --- EIZO ColorEdge ---
    /// EIZO ColorEdge CG319X / CG3100X — 31.1" DCI-4K Wide-Gamut IPS.
    EizoCg319X,
    /// EIZO ColorEdge CG2700X / CS2740 — 27" 4K Wide-Gamut IPS.
    EizoCg2700X,

    // --- Apple ---
    /// Apple Pro Display XDR — 32" 6K Mini-LED Retina reference display.
    AppleProXdr,
    /// Apple Studio Display — 27" 5K P3 W-LED IPS display.
    AppleStudioDisplay,

    // --- Dell UltraSharp ---
    /// Dell UltraSharp UP3221Q — 31.5" 4K Mini-LED PremierColor monitor.
    DellUp3221Q,
    /// Dell UltraSharp U2723QE / U3223QE — 4K IPS Black (~2000:1) monitor.
    DellU3223Qe,

    // --- BenQ ---
    /// BenQ PhotoVue SW272U / PD3220U — 4K Wide-Gamut IPS monitor.
    BenqSw272U,

    // --- Generic Panel-Tech Presets (for any unlisted monitor) ---
    GenericQdOled,
    GenericWoled,
    GenericRgbOled,
    GenericWideIps,
    GenericMiniLed,
    GenericStandardIps,
}

impl DisplayTarget {
    pub const ALL: &'static [DisplayTarget] = &[
        // ASUS
        DisplayTarget::Pa32Ucdm,
        DisplayTarget::Pa32Ucg,
        DisplayTarget::Pa279Crv,
        DisplayTarget::Mq16Ahe,
        // Flanders Scientific
        DisplayTarget::FsiXmp310,
        DisplayTarget::FsiDm242,
        DisplayTarget::FsiDm220,
        // LG
        DisplayTarget::LgOledC,
        DisplayTarget::Lg32Ep950,
        // Sony
        DisplayTarget::SonyBvmHx310,
        DisplayTarget::SonyPvmX2400,
        // EIZO
        DisplayTarget::EizoCg319X,
        DisplayTarget::EizoCg2700X,
        // Apple
        DisplayTarget::AppleProXdr,
        DisplayTarget::AppleStudioDisplay,
        // Dell
        DisplayTarget::DellUp3221Q,
        DisplayTarget::DellU3223Qe,
        // BenQ
        DisplayTarget::BenqSw272U,
        // Generic Panel-Tech Fallbacks
        DisplayTarget::GenericQdOled,
        DisplayTarget::GenericWoled,
        DisplayTarget::GenericRgbOled,
        DisplayTarget::GenericWideIps,
        DisplayTarget::GenericMiniLed,
        DisplayTarget::GenericStandardIps,
    ];

    pub fn category(self) -> &'static str {
        match self {
            Self::Pa32Ucdm | Self::Pa32Ucg | Self::Pa279Crv | Self::Mq16Ahe => {
                "ASUS ProArt / ZenScreen"
            }
            Self::FsiXmp310 | Self::FsiDm242 | Self::FsiDm220 => "Flanders Scientific",
            Self::LgOledC | Self::Lg32Ep950 => "LG OLED / UltraFine",
            Self::SonyBvmHx310 | Self::SonyPvmX2400 => "Sony Professional",
            Self::EizoCg319X | Self::EizoCg2700X => "EIZO ColorEdge",
            Self::AppleProXdr | Self::AppleStudioDisplay => "Apple",
            Self::DellUp3221Q | Self::DellU3223Qe => "Dell UltraSharp",
            Self::BenqSw272U => "BenQ PhotoVue / DesignVue",
            Self::GenericQdOled
            | Self::GenericWoled
            | Self::GenericRgbOled
            | Self::GenericWideIps
            | Self::GenericMiniLed
            | Self::GenericStandardIps => "Generic Panel Tech (Any Monitor)",
        }
    }

    pub fn cli_key(self) -> &'static str {
        match self {
            Self::Pa32Ucdm => "pa32ucdm",
            Self::Pa32Ucg => "pa32ucg",
            Self::Pa279Crv => "pa279crv",
            Self::Mq16Ahe => "mq16ahe",
            Self::FsiXmp310 => "xmp310",
            Self::FsiDm242 => "dm242",
            Self::FsiDm220 => "dm220",
            Self::LgOledC => "lg-oled",
            Self::Lg32Ep950 => "32ep950",
            Self::SonyBvmHx310 => "bvm-hx310",
            Self::SonyPvmX2400 => "pvm-x2400",
            Self::EizoCg319X => "cg319x",
            Self::EizoCg2700X => "cg2700x",
            Self::AppleProXdr => "xdr",
            Self::AppleStudioDisplay => "studio-display",
            Self::DellUp3221Q => "up3221q",
            Self::DellU3223Qe => "u3223qe",
            Self::BenqSw272U => "sw272u",
            Self::GenericQdOled => "generic-qdoled",
            Self::GenericWoled => "generic-woled",
            Self::GenericRgbOled => "generic-oled",
            Self::GenericWideIps => "generic-wide-ips",
            Self::GenericMiniLed => "generic-miniled",
            Self::GenericStandardIps => "generic-ips",
        }
    }

    pub fn from_cli_str(s: &str) -> Self {
        let key = s.trim().to_ascii_lowercase();
        match key.as_str() {
            "pa32ucdm" | "32ucdm" => Self::Pa32Ucdm,
            "pa32ucg" | "pa32ucx" | "32ucg" => Self::Pa32Ucg,
            "pa279crv" | "279" | "pa279" => Self::Pa279Crv,
            "mq16ahe" | "mq16" | "zenscreen" => Self::Mq16Ahe,
            "xmp310" | "fsi-xmp310" | "flanders-xmp310" => Self::FsiXmp310,
            "dm242" | "dm241" | "dm240" | "fsi-dm242" => Self::FsiDm242,
            "dm220" | "fsi-dm220" => Self::FsiDm220,
            "lg-oled" | "lgoled" | "c2" | "c3" | "c4" | "g3" | "g4" => Self::LgOledC,
            "32ep950" | "lg-32ep950" | "27ep950" | "lg-27ep950" => Self::Lg32Ep950,
            "bvm-hx310" | "hx310" | "hx3110" | "bvm-hx3110" => Self::SonyBvmHx310,
            "pvm-x2400" | "pvm-x1800" | "pvm-x3200" | "x2400" => Self::SonyPvmX2400,
            "cg319x" | "cg3100x" | "eizo-cg319x" => Self::EizoCg319X,
            "cg2700x" | "cg2700s" | "cs2740" | "eizo-cg2700x" => Self::EizoCg2700X,
            "xdr" | "pro-xdr" | "pro-display-xdr" => Self::AppleProXdr,
            "studio-display" | "studio" => Self::AppleStudioDisplay,
            "up3221q" | "dell-up3221q" => Self::DellUp3221Q,
            "u3223qe" | "u2723qe" | "u2725qe" | "ips-black" => Self::DellU3223Qe,
            "sw272u" | "sw321c" | "pd3220u" | "benq" => Self::BenqSw272U,
            "generic-qdoled" | "qdoled" | "qd-oled" => Self::GenericQdOled,
            "generic-woled" | "woled" => Self::GenericWoled,
            "generic-oled" | "oled" | "rgb-oled" => Self::GenericRgbOled,
            "generic-wide-ips" | "wide-ips" | "pfs-ips" => Self::GenericWideIps,
            "generic-miniled" | "miniled" | "mini-led" => Self::GenericMiniLed,
            "generic-ips" | "ips" | "srgb-ips" => Self::GenericStandardIps,
            _ => Self::Pa32Ucdm,
        }
    }

    /// Best-effort match of a Linux EDID monitor name string to a built-in display preset.
    pub fn try_match_edid_name(edid_name: &str) -> Option<Self> {
        let u = edid_name.trim().to_ascii_uppercase();
        if u.contains("PA32UCDM") {
            Some(Self::Pa32Ucdm)
        } else if u.contains("PA32UCG") || u.contains("PA32UCX") {
            Some(Self::Pa32Ucg)
        } else if u.contains("PA279CRV") {
            Some(Self::Pa279Crv)
        } else if u.contains("MQ16AHE") {
            Some(Self::Mq16Ahe)
        } else if u.contains("XMP310") {
            Some(Self::FsiXmp310)
        } else if u.contains("DM241") || u.contains("DM242") || u.contains("DM240") {
            Some(Self::FsiDm242)
        } else if u.contains("DM220") {
            Some(Self::FsiDm220)
        } else if u.contains("32EP950") || u.contains("27EP950") {
            Some(Self::Lg32Ep950)
        } else if u.contains("LG TV") || u.contains("OLED42C") || u.contains("OLED48C")
            || u.contains("OLED55C") || u.contains("OLED65C") || u.contains("OLED55G")
            || u.contains("OLED65G")
        {
            Some(Self::LgOledC)
        } else if u.contains("HX310") || u.contains("HX3110") {
            Some(Self::SonyBvmHx310)
        } else if u.contains("PVM-X") || u.contains("PVMX") {
            Some(Self::SonyPvmX2400)
        } else if u.contains("CG319X") || u.contains("CG3100X") {
            Some(Self::EizoCg319X)
        } else if u.contains("CG2700") || u.contains("CS2740") {
            Some(Self::EizoCg2700X)
        } else if u.contains("PRO DISPLAY XDR") {
            Some(Self::AppleProXdr)
        } else if u.contains("STUDIO DISPLAY") {
            Some(Self::AppleStudioDisplay)
        } else if u.contains("UP3221Q") {
            Some(Self::DellUp3221Q)
        } else if u.contains("U3223QE") || u.contains("U2723QE") || u.contains("U2725QE") {
            Some(Self::DellU3223Qe)
        } else if u.contains("SW272U") || u.contains("SW321C") || u.contains("PD3220U") {
            Some(Self::BenqSw272U)
        } else {
            None
        }
    }

    pub fn panel_tech(self) -> PanelTech {
        match self {
            Self::Pa32Ucdm | Self::FsiXmp310 | Self::GenericQdOled => PanelTech::QdOled,
            Self::LgOledC | Self::GenericWoled => PanelTech::Woled,
            Self::Mq16Ahe | Self::FsiDm220 | Self::Lg32Ep950 | Self::GenericRgbOled => {
                PanelTech::RgbOled
            }
            Self::Pa32Ucg | Self::AppleProXdr | Self::DellUp3221Q | Self::GenericMiniLed => {
                PanelTech::MiniLedQdef
            }
            Self::SonyBvmHx310 => PanelTech::DualLayerLcd,
            Self::DellU3223Qe => PanelTech::IpsBlack,
            Self::Pa279Crv
            | Self::FsiDm242
            | Self::SonyPvmX2400
            | Self::EizoCg319X
            | Self::EizoCg2700X
            | Self::AppleStudioDisplay
            | Self::BenqSw272U
            | Self::GenericWideIps => PanelTech::PfsWledIps,
            Self::GenericStandardIps => PanelTech::StandardWledIps,
        }
    }

    pub fn short_code(self) -> &'static str {
        match self {
            Self::Pa32Ucdm => "PA32UCDM",
            Self::Pa32Ucg => "PA32UCG",
            Self::Pa279Crv => "PA279CRV",
            Self::Mq16Ahe => "MQ16AHE",
            Self::FsiXmp310 => "FSI_XMP310",
            Self::FsiDm242 => "FSI_DM242",
            Self::FsiDm220 => "FSI_DM220",
            Self::LgOledC => "LG_OLED",
            Self::Lg32Ep950 => "LG_32EP950",
            Self::SonyBvmHx310 => "SONY_BVM_HX310",
            Self::SonyPvmX2400 => "SONY_PVM_X2400",
            Self::EizoCg319X => "EIZO_CG319X",
            Self::EizoCg2700X => "EIZO_CG2700X",
            Self::AppleProXdr => "Apple_ProXDR",
            Self::AppleStudioDisplay => "Apple_StudioDisplay",
            Self::DellUp3221Q => "Dell_UP3221Q",
            Self::DellU3223Qe => "Dell_U3223QE",
            Self::BenqSw272U => "BenQ_SW272U",
            Self::GenericQdOled => "QDOLED",
            Self::GenericWoled => "WOLED",
            Self::GenericRgbOled => "OLED",
            Self::GenericWideIps => "WideIPS",
            Self::GenericMiniLed => "MiniLED",
            Self::GenericStandardIps => "IPS",
        }
    }

    pub fn full_name(self) -> &'static str {
        match self {
            Self::Pa32Ucdm => "ASUS ProArt PA32UCDM",
            Self::Pa32Ucg => "ASUS ProArt PA32UCG / PA32UCX",
            Self::Pa279Crv => "ASUS ProArt PA279CRV",
            Self::Mq16Ahe => "ASUS ZenScreen MQ16AHE",
            Self::FsiXmp310 => "Flanders Scientific XMP310",
            Self::FsiDm242 => "Flanders Scientific DM241 / DM242",
            Self::FsiDm220 => "Flanders Scientific DM220",
            Self::LgOledC => "LG OLED C2 / C3 / C4 / G4",
            Self::Lg32Ep950 => "LG UltraFine 32EP950 / 27EP950",
            Self::SonyBvmHx310 => "Sony BVM-HX310 / HX3110",
            Self::SonyPvmX2400 => "Sony PVM-X2400",
            Self::EizoCg319X => "EIZO ColorEdge CG319X / CG3100X",
            Self::EizoCg2700X => "EIZO ColorEdge CG2700X / CS2740",
            Self::AppleProXdr => "Apple Pro Display XDR",
            Self::AppleStudioDisplay => "Apple Studio Display",
            Self::DellUp3221Q => "Dell UltraSharp UP3221Q",
            Self::DellU3223Qe => "Dell UltraSharp U2723QE / U3223QE",
            Self::BenqSw272U => "BenQ PhotoVue SW272U / PD3220U",
            Self::GenericQdOled => "Generic QD-OLED Display",
            Self::GenericWoled => "Generic WOLED Display",
            Self::GenericRgbOled => "Generic RGB OLED Display",
            Self::GenericWideIps => "Generic Wide-Gamut IPS (PFS/KSF)",
            Self::GenericMiniLed => "Generic Mini-LED / QDEF LCD",
            Self::GenericStandardIps => "Generic Standard W-LED IPS",
        }
    }

    pub fn panel_spec(self) -> &'static str {
        match self {
            Self::Pa32Ucdm => "31.5\" 4K UHD QD-OLED (240Hz // True Zero-Black)",
            Self::Pa32Ucg => "32.0\" 4K UHD Mini-LED HDR (1152-Zone QDEF)",
            Self::Pa279Crv => "27.0\" 4K UHD IPS LED (60Hz // ~1000:1 Backlit)",
            Self::Mq16Ahe => "15.6\" FHD Portable OLED (60Hz // True Zero-Black)",
            Self::FsiXmp310 => "31.5\" 4K QD-OLED Mastering (True Zero-Black)",
            Self::FsiDm242 => "24.0\" FHD 10-Bit Broadcast IPS (PFS W-LED)",
            Self::FsiDm220 => "21.6\" FHD RGB OLED Reference (True Zero-Black)",
            Self::LgOledC => "4K WRBG WOLED Reference / Client TV (True Zero-Black)",
            Self::Lg32Ep950 => "27\"/31.5\" 4K JOLED RGB OLED (True Zero-Black)",
            Self::SonyBvmHx310 => "31.0\" 4K Dual-Layer Trimaster LCD (0.001 cd/m² Black)",
            Self::SonyPvmX2400 => "24.0\" 4K Trimaster IPS Grading Monitor",
            Self::EizoCg319X => "31.1\" DCI-4K Wide-Gamut IPS (~1500:1 Contrast)",
            Self::EizoCg2700X => "27.0\" 4K UHD Wide-Gamut IPS (PFS W-LED)",
            Self::AppleProXdr => "32.0\" 6K Mini-LED Retina XDR (576-Zone Local Dimming)",
            Self::AppleStudioDisplay => "27.0\" 5K Retina P3 W-LED IPS (~1200:1 Contrast)",
            Self::DellUp3221Q => "31.5\" 4K Mini-LED PremierColor (2000-Zone Local Dimming)",
            Self::DellU3223Qe => "27\"/32\" 4K IPS Black (~2000:1 Native Contrast)",
            Self::BenqSw272U => "27\"/32\" 4K Wide-Gamut P3/AdobeRGB IPS",
            Self::GenericQdOled => "Self-Emissive QD-OLED (10% Windowed APL // Zero-Black)",
            Self::GenericWoled => "Self-Emissive LG WOLED / WRBG (10% Windowed APL // Zero-Black)",
            Self::GenericRgbOled => "Self-Emissive RGB / Tandem OLED (10% Windowed APL // Zero-Black)",
            Self::GenericWideIps => "Wide-Gamut P3/AdobeRGB IPS (PFS/KSF W-LED Backlight)",
            Self::GenericMiniLed => "Mini-LED / Quantum-Dot LCD (Local Dimming Backlight)",
            Self::GenericStandardIps => "Standard sRGB W-LED IPS (~1000:1 Contrast)",
        }
    }

    pub fn button_label(self) -> &'static str {
        match self {
            Self::Pa32Ucdm => "ASUS ProArt PA32UCDM (32\" QD-OLED)",
            Self::Pa32Ucg => "ASUS ProArt PA32UCG / UCX (32\" Mini-LED)",
            Self::Pa279Crv => "ASUS ProArt PA279CRV (27\" 4K IPS)",
            Self::Mq16Ahe => "ASUS ZenScreen MQ16AHE (16\" RGB OLED)",
            Self::FsiXmp310 => "Flanders Scientific XMP310 (31.5\" QD-OLED)",
            Self::FsiDm242 => "Flanders Scientific DM241 / DM242 (24\" IPS)",
            Self::FsiDm220 => "Flanders Scientific DM220 (21.6\" RGB OLED)",
            Self::LgOledC => "LG OLED C2 / C3 / C4 / G4 (WOLED)",
            Self::Lg32Ep950 => "LG UltraFine 32EP950 / 27EP950 (RGB OLED)",
            Self::SonyBvmHx310 => "Sony BVM-HX310 / HX3110 (Dual-Layer LCD)",
            Self::SonyPvmX2400 => "Sony PVM-X2400 (24\" Trimaster IPS)",
            Self::EizoCg319X => "EIZO ColorEdge CG319X / CG3100X (31\" IPS)",
            Self::EizoCg2700X => "EIZO ColorEdge CG2700X / CS2740 (27\" IPS)",
            Self::AppleProXdr => "Apple Pro Display XDR (32\" Mini-LED)",
            Self::AppleStudioDisplay => "Apple Studio Display (27\" 5K IPS)",
            Self::DellUp3221Q => "Dell UltraSharp UP3221Q (32\" Mini-LED)",
            Self::DellU3223Qe => "Dell UltraSharp U2723QE / U3223QE (IPS Black)",
            Self::BenqSw272U => "BenQ PhotoVue SW272U / PD3220U (4K IPS)",
            Self::GenericQdOled => "Generic QD-OLED (Any Monitor)",
            Self::GenericWoled => "Generic WOLED (Any Monitor)",
            Self::GenericRgbOled => "Generic RGB OLED (Any Monitor)",
            Self::GenericWideIps => "Generic Wide-Gamut IPS (PFS/KSF)",
            Self::GenericMiniLed => "Generic Mini-LED / QDEF LCD",
            Self::GenericStandardIps => "Generic Standard W-LED IPS",
        }
    }

    pub fn default_target_nits(self) -> f64 {
        match self {
            Self::Pa279Crv
            | Self::AppleStudioDisplay
            | Self::DellU3223Qe
            | Self::BenqSw272U
            | Self::GenericWideIps
            | Self::GenericStandardIps => 120.0,
            _ => 100.0,
        }
    }

    pub fn fallback_black_nits(self) -> f64 {
        self.panel_tech().fallback_black_nits()
    }

    /// Returns `true` for self-emissive OLED / QD-OLED / WOLED panels that benefit from
    /// 10% windowed APL-stabilized patch rendering to avoid Auto Brightness Limiter (ABL).
    pub fn is_oled(self) -> bool {
        self.panel_tech().is_oled()
    }

    /// 3x3 Colorimeter Correction Matrix (CCMX) compensating for SpyderX2 / SpyderPro
    /// filter metameric shift on this preset's panel technology.
    pub fn ccmx_matrix(self) -> [[f64; 3]; 3] {
        self.panel_tech().ccmx_matrix()
    }

    pub fn ccmx_label(self) -> &'static str {
        self.panel_tech().ccmx_label()
    }

    /// Filename-safe short code, preferring `custom_name` when provided.
    pub fn effective_short_code(self, custom_name: Option<&str>) -> String {
        if let Some(raw) = custom_name {
            let sanitized = sanitize_profile_token(raw);
            if !sanitized.is_empty() {
                return sanitized;
            }
        }
        self.short_code().to_string()
    }

    /// Human-readable display name for ICC `ProfileDescriptionTag` and UI headers,
    /// preferring `custom_name` when provided (with control characters stripped).
    pub fn effective_full_name(self, custom_name: Option<&str>) -> String {
        if let Some(raw) = custom_name {
            let cleaned: String = raw
                .chars()
                .filter(|c| !c.is_control())
                .collect::<String>()
                .trim()
                .chars()
                .take(80)
                .collect();
            if !cleaned.is_empty() {
                return cleaned;
            }
        }
        self.full_name().to_string()
    }
}

/// Sanitize a user-entered or EDID monitor name into a clean, cross-platform ICC filename token.
pub fn sanitize_profile_token(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_sep = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace() || ch == '/') && !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out.chars().take(40).collect()
}

/// A connected Linux DRM monitor discovered directly from kernel EDID blobs.
#[derive(Clone, Debug)]
pub struct DetectedEdidMonitor {
    pub connector: String,
    pub manufacturer_id: String,
    pub model_name: String,
    pub matched_preset: Option<DisplayTarget>,
}

/// Parse the 3-letter PNP manufacturer ID and 0xFC Monitor Name descriptor from a raw EDID block.
pub fn parse_edid_monitor_info(edid: &[u8]) -> Option<(String, String)> {
    const HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
    if edid.len() < 128 || edid[..8] != HEADER {
        return None;
    }

    let mfg_raw = u16::from_be_bytes([edid[8], edid[9]]);
    let c1 = (((mfg_raw >> 10) & 0x1F) as u8).saturating_add(b'A' - 1);
    let c2 = (((mfg_raw >> 5) & 0x1F) as u8).saturating_add(b'A' - 1);
    let c3 = ((mfg_raw & 0x1F) as u8).saturating_add(b'A' - 1);
    let manufacturer_id: String = [c1, c2, c3]
        .iter()
        .map(|&b| if b.is_ascii_uppercase() { b as char } else { '?' })
        .collect();

    let mut model_name = String::new();
    for offset in [54usize, 72, 90, 108] {
        let desc = &edid[offset..offset + 18];
        if desc[0] == 0x00 && desc[1] == 0x00 && desc[2] == 0x00 && desc[3] == 0xFC && desc[4] == 0x00
        {
            let text = String::from_utf8_lossy(&desc[5..18]);
            let cleaned = text.trim_matches(|c: char| c == '\n' || c == '\r' || c == '\0' || c.is_whitespace());
            if !cleaned.is_empty() {
                model_name = cleaned.to_string();
                break;
            }
        }
    }

    if model_name.is_empty() {
        return None;
    }
    Some((manufacturer_id, model_name))
}

/// Scan `/sys/class/drm/card*-*/` for connected monitors and parse their EDID model names.
pub fn detect_connected_edid_monitors() -> Vec<DetectedEdidMonitor> {
    let mut results = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return results;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("card") || !name.contains('-') {
            continue;
        }
        let status = std::fs::read_to_string(path.join("status")).unwrap_or_default();
        if status.trim() != "connected" {
            continue;
        }
        let Ok(edid) = std::fs::read(path.join("edid")) else {
            continue;
        };
        if let Some((manufacturer_id, model_name)) = parse_edid_monitor_info(&edid) {
            let connector = name
                .split_once('-')
                .map(|(_, rest)| rest.to_string())
                .unwrap_or(name);
            let matched_preset = DisplayTarget::try_match_edid_name(&model_name);
            results.push(DetectedEdidMonitor {
                connector,
                manufacturer_id,
                model_name,
                matched_preset,
            });
        }
    }

    results.sort_by(|a, b| a.connector.cmp(&b.connector));
    results
}

/// Target color gamut space for calibration and ICC profile primary metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorGamut {
    /// ITU-R BT.709 / sRGB standard gamut (D65 whitepoint).
    #[default]
    Rec709,
    /// Display P3 / P3-D65 wide color gamut (DCI-P3 primaries with D65 whitepoint).
    DisplayP3,
    /// Native panel gamut (uses measured R, G, B primary chromaticities directly).
    Native,
}

impl ColorGamut {
    pub const ALL: [ColorGamut; 3] = [
        ColorGamut::Rec709,
        ColorGamut::DisplayP3,
        ColorGamut::Native,
    ];

    pub fn from_cli_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "p3" | "displayp3" | "display-p3" | "dcip3" | "dci-p3" => Self::DisplayP3,
            "native" | "wide" | "panel" => Self::Native,
            _ => Self::Rec709,
        }
    }

    pub fn short_code(self) -> &'static str {
        match self {
            Self::Rec709 => "Rec709",
            Self::DisplayP3 => "P3",
            Self::Native => "Native",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::Rec709 => "ITU-R BT.709 / sRGB (D65)",
            Self::DisplayP3 => "Display P3 / P3-D65 Wide Gamut",
            Self::Native => "Native Panel Gamut (D65 White)",
        }
    }

    pub fn button_label(self) -> &'static str {
        match self {
            Self::Rec709 => " [ REC.709 / sRGB ] ",
            Self::DisplayP3 => " [ DISPLAY P3 (D65) ] ",
            Self::Native => " [ NATIVE WIDE GAMUT ] ",
        }
    }

    /// Reference CIE 1931 `(x, y)` coordinates for Red, Green, Blue primaries of this target space.
    /// For `Native`, returns P3-D65 as the reference comparison triangle on charts.
    pub fn reference_primaries_xy(self) -> [(f64, f64); 3] {
        match self {
            Self::Rec709 => [(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)],
            Self::DisplayP3 | Self::Native => [(0.680, 0.320), (0.265, 0.690), (0.150, 0.060)],
        }
    }

    /// Reference `CIExyYTRIPLE` for `lcms2` profile construction.
    pub fn lcms_primaries(self) -> CIExyYTRIPLE {
        match self {
            Self::Rec709 => CIExyYTRIPLE {
                Red: CIExyY { x: 0.640, y: 0.330, Y: 0.2126 },
                Green: CIExyY { x: 0.300, y: 0.600, Y: 0.7152 },
                Blue: CIExyY { x: 0.150, y: 0.060, Y: 0.0722 },
            },
            Self::DisplayP3 | Self::Native => CIExyYTRIPLE {
                Red: CIExyY { x: 0.680, y: 0.320, Y: 0.22897 },
                Green: CIExyY { x: 0.265, y: 0.690, Y: 0.69174 },
                Blue: CIExyY { x: 0.150, y: 0.060, Y: 0.07929 },
            },
        }
    }
}

/// Electro-Optical Transfer Function (EOTF) / Gamma mode for calibration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EotfConfig {
    /// ITU-R BT.1886 black-level compensated power law (standard γ = 2.40, or custom γ).
    Bt1886 { gamma: f64 },
    /// Pure power-law gamma curve `L_norm = V^gamma` (e.g. 2.20, 2.40, 2.60).
    PurePower { gamma: f64 },
    /// IEC 61966-2-1 sRGB piecewise transfer function.
    Srgb,
}

impl Default for EotfConfig {
    fn default() -> Self {
        Self::Bt1886 { gamma: 2.4 }
    }
}

impl EotfConfig {
    pub fn gamma_value(self) -> f64 {
        match self {
            Self::Bt1886 { gamma } | Self::PurePower { gamma } => gamma,
            Self::Srgb => 2.2,
        }
    }

    pub fn display_label(self) -> String {
        match self {
            Self::Bt1886 { gamma } => {
                format!("ITU-R BT.1886 (γ = {gamma:.2} + Black Level Compensation)")
            }
            Self::PurePower { gamma } => format!("Pure Power Law (γ = {gamma:.2})"),
            Self::Srgb => String::from("IEC 61966-2-1 sRGB Piecewise (~γ 2.20)"),
        }
    }

    pub fn filename_for_named(
        self,
        target: DisplayTarget,
        custom_name: Option<&str>,
        gamut: ColorGamut,
    ) -> String {
        let model = target.effective_short_code(custom_name);
        let g_code = gamut.short_code();
        let date = current_date_stamp();
        match self {
            Self::Bt1886 { gamma } => {
                if (gamma - 2.4).abs() < 0.005 {
                    format!("Yutani_{model}_{g_code}_BT1886_{date}.icc")
                } else {
                    format!("Yutani_{model}_{g_code}_BT1886_G{gamma:.2}_{date}.icc")
                }
            }
            Self::PurePower { gamma } => {
                format!("Yutani_{model}_{g_code}_Gamma_{gamma:.2}_{date}.icc")
            }
            Self::Srgb => format!("Yutani_{model}_{g_code}_sRGB_{date}.icc"),
        }
    }
}

/// Return the local calendar date as `YYYY-MM-DD` (cached for 60 seconds so GUI frames never
/// spawn subprocesses per frame), falling back to a UTC epoch calculation if `date` is unavailable.
pub fn current_date_stamp() -> String {
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, String)>> =
        std::sync::Mutex::new(None);

    if let Ok(guard) = CACHE.lock() {
        if let Some((ts, ref cached)) = *guard {
            if ts.elapsed().as_secs() < 60 {
                return cached.clone();
            }
        }
    }

    let stamp = ["/usr/bin/date", "/bin/date"]
        .iter()
        .find_map(|bin| {
            std::process::Command::new(bin)
                .arg("+%Y-%m-%d")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-')
        })
        .unwrap_or_else(|| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let days = (secs / 86_400) as i64;
            let z = days + 719_468;
            let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
            let doe = (z - era * 146_097) as u64;
            let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
            let y = (yoe as i64) + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            let year = y + if m <= 2 { 1 } else { 0 };
            format!("{year:04}-{m:02}-{d:02}")
        });

    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((std::time::Instant::now(), stamp.clone()));
    }
    stamp
}

/// A measured saturation sweep or ColorChecker verification patch.
#[derive(Clone, Debug)]
pub struct VerificationPatchReading {
    pub label: &'static str,
    /// Normalized `[R, G, B]` stimulus in `[0.0, 1.0]`.
    pub stimulus_rgb: [f64; 3],
    pub reading: XyzReading,
}

/// Complete set of patch measurements captured during a calibration run.
#[derive(Clone, Debug)]
pub struct CalibrationMeasurements {
    pub black: XyzReading,
    pub white: XyzReading,
    pub red: XyzReading,
    pub green: XyzReading,
    pub blue: XyzReading,
    /// `(stimulus_0_to_1, reading)` pairs across the grayscale ramp.
    pub grayscale: Vec<(f64, XyzReading)>,
    /// Optional separate per-channel R, G, B primary sub-ramps `(stimulus_0_to_1, reading)`.
    pub primary_ramps: [Vec<(f64, XyzReading)>; 3],
    /// Optional saturation sweep & ColorChecker verification patches.
    pub verification: Vec<VerificationPatchReading>,
}

/// Compute BT.1886 parameters `(a, b)` for a given white/black luminance (cd/m²) and gamma.
pub fn bt1886_params(white_lum: f64, black_lum: f64, gamma: f64) -> (f64, f64) {
    let g = gamma.clamp(1.0, 4.0);
    let lw = white_lum.max(1.0);
    let lb = black_lum.clamp(0.0, lw * 0.2);
    let lw_pow = lw.powf(1.0 / g);
    let lb_pow = lb.powf(1.0 / g);
    let denom = (lw_pow - lb_pow).max(1e-6);
    let a = denom.powf(g);
    let b = lb_pow / denom;
    (a, b)
}

/// Evaluate target luminance (in cd/m²) at input signal `v` in `[0.0, 1.0]` for the chosen EOTF.
pub fn eotf_target_luminance(
    v: f64,
    white_lum: f64,
    black_lum: f64,
    eotf: EotfConfig,
) -> f64 {
    let v = v.clamp(0.0, 1.0);
    let lw = white_lum.max(1.0);
    let lb = black_lum.clamp(0.0, lw * 0.2);
    match eotf {
        EotfConfig::Bt1886 { gamma } => {
            let g = gamma.clamp(1.0, 4.0);
            let (a, b) = bt1886_params(lw, lb, g);
            let v_plus_b = (v + b).max(0.0);
            a * v_plus_b.powf(g)
        }
        EotfConfig::PurePower { gamma } => {
            let g = gamma.clamp(1.0, 4.0);
            lb + (lw - lb) * v.powf(g)
        }
        EotfConfig::Srgb => {
            let lin = if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            };
            lb + (lw - lb) * lin
        }
    }
}

/// Build the 1024-point 16-bit Tone Reproduction Curve for the selected EOTF.
fn build_eotf_lut(white_lum: f64, black_lum: f64, eotf: EotfConfig) -> Vec<u16> {
    let lw = white_lum.max(1.0);
    let lb = black_lum.clamp(0.0, lw * 0.2);
    let span = (lw - lb).max(1e-6);

    let mut curve_data = Vec::with_capacity(1024);
    for i in 0..1024 {
        let v = i as f64 / 1023.0;
        let l = eotf_target_luminance(v, lw, lb, eotf);
        let l_norm = (l - lb) / span;
        let u16_val = (l_norm.clamp(0.0, 1.0) * 65535.0).round() as u16;
        curve_data.push(u16_val);
    }
    curve_data
}

/// Controls how the ICC profile's `rTRC / gTRC / bTRC` tags interact with KWin Wayland's
/// SDR desktop compositor pipeline (`γ = 2.2` desktop surfaces).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IccTrcMode {
    /// Writes the IEC 61966-2-1 sRGB piecewise curve into `rTRC / gTRC / bTRC` while `vcgt`
    /// calibrates the panel to your chosen Target EOTF (e.g. BT.1886 γ 2.40 or Pure γ 2.20).
    /// Guarantees exact 1:1 shadow pass-through (`1->1, 2->2, 4->4, 8->8`) in KWin Wayland
    /// and sRGB-tagged apps like Okular/browsers with zero compositor shadow lift.
    #[default]
    KwinDirectSrgb,
    /// Writes exact parametric `γ = 2.20` (`ToneCurve::new(2.2)`) into `rTRC / gTRC / bTRC`
    /// while the 3x1024 `vcgt` LUT calibrates the physical panel to your chosen Target EOTF.
    /// Matches Windows Spyder `.icm` profiles (note: sRGB-tagged apps like Okular will still
    /// apply sRGB-piecewise -> γ 2.2 shadow lift on codes 1..16).
    KwinDirectVcgt,
    /// Writes the chosen Target EOTF into `rTRC / gTRC / bTRC` (parametric gamma for pure-power
    /// and zero-black OLED BT.1886; 1024-entry table for lifted-black BT.1886 or sRGB).
    /// KWin will adapt sRGB/2.2 desktop windows onto a γ 2.40 reference display.
    StrictTargetEotf,
}

impl IccTrcMode {
    pub const ALL: [IccTrcMode; 3] = [
        IccTrcMode::KwinDirectSrgb,
        IccTrcMode::KwinDirectVcgt,
        IccTrcMode::StrictTargetEotf,
    ];

    pub fn button_label(self) -> &'static str {
        match self {
            Self::KwinDirectSrgb => " [ sRGB PASS-THROUGH TRC (ZERO SHADOW LIFT) ] ",
            Self::KwinDirectVcgt => " [ KWIN DIRECT VCGT (γ 2.2 TRC) ] ",
            Self::StrictTargetEotf => " [ STRICT TARGET EOTF TRC ] ",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::KwinDirectSrgb => {
                "sRGB Pass-Through TRC (IEC sRGB TRC + KWin γ2.2 Pre-Comp VCGT)"
            }
            Self::KwinDirectVcgt => "KWin Direct VCGT (Parametric γ 2.2 TRC + Full Target VCGT)",
            Self::StrictTargetEotf => "Strict Target EOTF TRC (Compositor Adapts sRGB/2.2 -> Target Gamma)",
        }
    }
}

/// Summary of the computed 1D VCGT calibration LUT for display in the telemetry report.
#[derive(Clone, Debug)]
pub struct VcgtSummary {
    /// Whitepoint D65 channel gain scaling `[R, G, B]` in `0.0..=1.0`.
    pub d65_rgb_gains: [f64; 3],
    /// VCGT output value (normalized `0.0..=1.0`) at 50% input stimulus for `[R, G, B]`.
    pub midtone_50_vcgt: [f64; 3],
    /// Full 1024-entry normalized (`0.0..=1.0`) VCGT output curves for `[R, G, B]`.
    pub lut_curves: [Vec<f64>; 3],
    /// Average measured native panel gamma across midtones (`20%..70%`).
    pub measured_midtone_gamma: f64,
    /// Whether real optical measurements were used to invert the panel's native response.
    pub used_measured_inversion: bool,
    /// Whether separate R, G, B sub-ramp measurements were blended into the per-channel EOTF solver.
    pub used_rgb_subramps: bool,
}

impl VcgtSummary {
    /// Sample a single channel `c` (`0=R, 1=G, 2=B`) of the normalized (`0.0..=1.0`) VCGT curve.
    pub fn sample_channel(&self, c: usize, v: f64) -> f64 {
        let v = v.clamp(0.0, 1.0);
        if c >= 3 {
            return v;
        }
        let curve = &self.lut_curves[c];
        if curve.is_empty() {
            return v;
        }
        let idx_f = v * ((curve.len() - 1) as f64);
        let i0 = (idx_f.floor() as usize).min(curve.len() - 1);
        let i1 = (i0 + 1).min(curve.len() - 1);
        let frac = idx_f - (i0 as f64);
        curve[i0] + frac * (curve[i1] - curve[i0])
    }

    /// Sample the normalized (`0.0..=1.0`) VCGT output `[R, G, B]` at input level `v` (`0.0..=1.0`).
    pub fn sample_rgb(&self, v: f64) -> [f64; 3] {
        [
            self.sample_channel(0, v),
            self.sample_channel(1, v),
            self.sample_channel(2, v),
        ]
    }
}

/// IEC 61966-2-1 sRGB electro-optical transfer function (`encoded -> linear`).
fn srgb_eotf(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// IEC 61966-2-1 sRGB opto-electronic transfer function (`linear -> encoded`).
fn srgb_oetf(lin: f64) -> f64 {
    let l = lin.clamp(0.0, 1.0);
    if l <= 0.0031308 {
        12.92 * l
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// Cubic Hermite smoothstep transition from `0.0` at `edge0` to `1.0` at `edge1`.
fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-9)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Map a `vcgt` LUT index `x` (`0.0..=1.0`) back to the logical SDR input level `v` under
/// KWin Plasma 6's `γ 2.2 -> sRGB rTRC` SDR compositor pipeline (`x = sRGB_oetf(v^2.2)`).
///
/// Smoothly blends from `0.0` at `x <= 6%` (preserving untouched near-black OLED shadow codes
/// `0, 1, 2, 4, 8, 16` with zero lift) to `1.0` at `x >= 16%` (canceling the `+1.8%` upper-midtone
/// overshoot and `-15%` lower-midtone dip measured in KWin Wayland).
fn kwin_srgb_precomp_input(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    let v_src = srgb_eotf(x).powf(1.0 / 2.2);
    let w = smoothstep(0.06, 0.16, x);
    (x + w * (v_src - x)).clamp(0.0, 1.0)
}

/// Invert a 3x3 matrix `m`. Returns `None` if singular.
fn invert_3x3(m: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);

    if det.abs() < 1e-9 {
        return None;
    }
    let inv_det = 1.0 / det;

    let mut inv = [[0.0f64; 3]; 3];
    inv[0][0] = (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * inv_det;
    inv[0][1] = (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det;
    inv[0][2] = (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det;

    inv[1][0] = (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv_det;
    inv[1][1] = (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det;
    inv[1][2] = (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv_det;

    inv[2][0] = (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * inv_det;
    inv[2][1] = (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv_det;
    inv[2][2] = (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv_det;

    Some(inv)
}

fn mat_vec_mul(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Sample a monotonically non-decreasing curve `(u_k, y_k)` at `u` using Fritsch–Carlson
/// monotone cubic Hermite interpolation (PCHIP).
fn sample_pchip(samples: &[(f64, f64)], u: f64) -> f64 {
    if samples.is_empty() {
        return u.clamp(0.0, 1.0);
    }
    let u = u.clamp(0.0, 1.0);
    if u <= samples[0].0 {
        return samples[0].1;
    }
    let last = samples[samples.len() - 1];
    if u >= last.0 {
        return last.1;
    }
    let tangents = compute_pchip_tangents(samples);
    for (idx, win) in samples.windows(2).enumerate() {
        let (u0, y0) = win[0];
        let (u1, y1) = win[1];
        if u >= u0 && u <= u1 {
            let h = u1 - u0;
            if h <= 1e-9 {
                return 0.5 * (y0 + y1);
            }
            let t = ((u - u0) / h).clamp(0.0, 1.0);
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            let m0 = tangents[idx] * h;
            let m1 = tangents[idx + 1] * h;
            return (h00 * y0 + h10 * m0 + h01 * y1 + h11 * m1).clamp(0.0, 1.0);
        }
    }
    u
}

/// Compute Fritsch–Carlson monotone cubic Hermite (PCHIP) tangents `d[k] = dy/du` at each knot
/// of a monotonically non-decreasing curve `(u_k, y_k)`.
fn compute_pchip_tangents(samples: &[(f64, f64)]) -> Vec<f64> {
    let n = samples.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![0.0];
    }

    let mut h = Vec::with_capacity(n - 1);
    let mut delta = Vec::with_capacity(n - 1);
    for i in 0..(n - 1) {
        let du = (samples[i + 1].0 - samples[i].0).max(1e-9);
        let dy = (samples[i + 1].1 - samples[i].1).max(0.0);
        h.push(du);
        delta.push(dy / du);
    }

    let mut d = vec![0.0f64; n];
    d[0] = delta[0];
    d[n - 1] = delta[n - 2];

    for i in 1..(n - 1) {
        if delta[i - 1] <= 1e-12 || delta[i] <= 1e-12 {
            d[i] = 0.0;
        } else {
            let w1 = 2.0 * h[i] + h[i - 1];
            let w2 = h[i] + 2.0 * h[i - 1];
            d[i] = (w1 + w2) / (w1 / delta[i - 1] + w2 / delta[i]);
        }
    }

    // Enforce Fritsch–Carlson monotonicity radius (alpha^2 + beta^2 <= 9)
    for i in 0..(n - 1) {
        if delta[i] <= 1e-12 {
            d[i] = 0.0;
            d[i + 1] = 0.0;
        } else {
            let alpha = d[i] / delta[i];
            let beta = d[i + 1] / delta[i];
            let hypot = (alpha * alpha + beta * beta).sqrt();
            if hypot > 3.0 {
                let tau = 3.0 / hypot;
                d[i] = tau * alpha * delta[i];
                d[i + 1] = tau * beta * delta[i];
            }
        }
    }

    d
}

/// Given a monotonically non-decreasing measured curve `(u_k, y_k)` with `u_k` in `[0, 1]`
/// and `y_k` normalized to `[0, 1]`, invert `y(u) = target_y` using Fritsch–Carlson monotone
/// cubic Hermite interpolation (PCHIP) to find the smooth, Mach-band-free panel drive `u*`.
fn invert_measured_curve(samples: &[(f64, f64)], target_y: f64) -> f64 {
    if samples.is_empty() {
        return target_y.clamp(0.0, 1.0);
    }
    let y = target_y.clamp(0.0, 1.0);
    if y <= samples[0].1 {
        return samples[0].0;
    }
    let last = samples[samples.len() - 1];
    if y >= last.1 {
        return last.0;
    }

    let tangents = compute_pchip_tangents(samples);

    for (idx, win) in samples.windows(2).enumerate() {
        let (u0, y0) = win[0];
        let (u1, y1) = win[1];
        if y >= y0 && y <= y1 {
            let dy = y1 - y0;
            let h = u1 - u0;
            if dy <= 1e-9 || h <= 1e-9 {
                return 0.5 * (u0 + u1);
            }

            let m0 = tangents[idx] * h;
            let m1 = tangents[idx + 1] * h;

            // Solve cubic Hermite P(t) = y for t in [0, 1] using safeguarded Newton-Raphson
            let mut t = ((y - y0) / dy).clamp(0.0, 1.0);
            let mut lo = 0.0f64;
            let mut hi = 1.0f64;

            for _ in 0..10 {
                let t2 = t * t;
                let t3 = t2 * t;
                let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
                let h10 = t3 - 2.0 * t2 + t;
                let h01 = -2.0 * t3 + 3.0 * t2;
                let h11 = t3 - t2;

                let val = h00 * y0 + h10 * m0 + h01 * y1 + h11 * m1;
                let err = val - y;
                if err.abs() < 1e-9 {
                    break;
                }
                if err < 0.0 {
                    lo = lo.max(t);
                } else {
                    hi = hi.min(t);
                }

                let dh00 = 6.0 * t2 - 6.0 * t;
                let dh10 = 3.0 * t2 - 4.0 * t + 1.0;
                let dh01 = -6.0 * t2 + 6.0 * t;
                let dh11 = 3.0 * t2 - 2.0 * t;
                let deriv = dh00 * y0 + dh10 * m0 + dh01 * y1 + dh11 * m1;

                if deriv > 1e-9 {
                    let next_t = t - err / deriv;
                    if next_t > lo && next_t < hi {
                        t = next_t;
                    } else {
                        t = 0.5 * (lo + hi);
                    }
                } else {
                    t = 0.5 * (lo + hi);
                }
            }

            return (u0 + t * h).clamp(0.0, 1.0);
        }
    }

    y
}

/// Validate the measured black-level reading against peak white, red primary luminance,
/// and OLED dark-noise thresholds.
///
/// - On self-emissive OLEDs (`display.is_oled()`), black is physically `0.0000 cd/m²`; any reading
///   below `0.08 cd/m²` (~3 SpyderX2 ADC dark-current counts) is snapped to `0.0` so 1–2 counts of
///   uncalibrated sensor drift can never trigger a spurious BT.1886 black-lift `b` offset or disable
///   the near-black OLED protection taper.
/// - Rejects stray-light-contaminated black readings (> 2% of peak white or >= 50% of Red).
pub fn sanitize_black_xyz(
    meas: &CalibrationMeasurements,
    display: DisplayTarget,
) -> (f64, f64, f64) {
    let lw = meas.white.y.max(1.0);
    let max_plausible_black = (lw * 0.02).min(meas.red.y.max(0.0) * 0.5);
    if display.is_oled() && meas.black.y < 0.08 {
        return (0.0, 0.0, 0.0);
    }
    if meas.black.y < 0.0 || meas.black.y > max_plausible_black {
        tracing::warn!(
            "Implausible black reading Y={:.3} cd/m² vs white Y={:.2} cd/m²; using 0.0 floor",
            meas.black.y,
            lw
        );
        (0.0, 0.0, 0.0)
    } else {
        (
            meas.black.x.max(0.0),
            meas.black.y.max(0.0),
            meas.black.z.max(0.0),
        )
    }
}

/// Build the 3-channel 1024-entry `vcgt` LUTs (`[Vec<u16>; 3]`) by decomposing the measured
/// grayscale ramp into R, G, B primary contributions, computing D65 white-balance gains,
/// and inverting each channel's measured electro-optical response against the target EOTF.
pub fn compute_vcgt_tables(
    meas: &CalibrationMeasurements,
    display: DisplayTarget,
    eotf: EotfConfig,
    trc_mode: IccTrcMode,
) -> ([Vec<u16>; 3], VcgtSummary) {
    let valid_optical = meas.white.y > 1.0
        && (meas.red.y + meas.green.y + meas.blue.y) > 0.5
        && meas.grayscale.len() >= 2;

    if !valid_optical {
        // Fallback identity linear ramp when unmeasured (e.g. dry run with cap on)
        let mut ident = Vec::with_capacity(1024);
        let mut ident_f = Vec::with_capacity(1024);
        for i in 0..1024 {
            let v = i as f64 / 1023.0;
            ident.push((v * 65535.0).round() as u16);
            ident_f.push(v);
        }
        return (
            [ident.clone(), ident.clone(), ident],
            VcgtSummary {
                d65_rgb_gains: [1.0, 1.0, 1.0],
                midtone_50_vcgt: [0.5, 0.5, 0.5],
                lut_curves: [ident_f.clone(), ident_f.clone(), ident_f],
                measured_midtone_gamma: eotf.gamma_value(),
                used_measured_inversion: false,
                used_rgb_subramps: false,
            },
        );
    }

    let (bx, by, bz) = sanitize_black_xyz(meas, display);

    // Columns of primary matrix M_prim are the black-subtracted R, G, B primary XYZ vectors
    let m_prim = [
        [
            (meas.red.x - bx).max(0.0),
            (meas.green.x - bx).max(0.0),
            (meas.blue.x - bx).max(0.0),
        ],
        [
            (meas.red.y - by).max(0.0),
            (meas.green.y - by).max(0.0),
            (meas.blue.y - by).max(0.0),
        ],
        [
            (meas.red.z - bz).max(0.0),
            (meas.green.z - bz).max(0.0),
            (meas.blue.z - bz).max(0.0),
        ],
    ];

    let lw = meas.white.y.max(1.0);
    let lb = by.clamp(0.0, lw * 0.02);
    let net_lw = (lw - lb).max(1e-6);
    // Minimum reliable black-subtracted luminance (cd/m²) above the SpyderX2 ADC dark floor.
    // Below ~0.40 cd/m² (~17 raw counts), dark-patch quantization & noise skew the shadow toe.
    let dark_snr_floor = 0.40_f64.max(lw * 0.003);

    // Estimate the panel's stable native midtone gamma across 20%..70%
    let mut mid_g_sum = 0.0f64;
    let mut mid_g_cnt = 0usize;
    for &(u, ref reading) in &meas.grayscale {
        if (0.20..=0.70).contains(&u) && (reading.y - lb) >= dark_snr_floor {
            let yn = ((reading.y - lb) / net_lw).clamp(1e-5, 0.999);
            let g_i = yn.ln() / u.ln();
            if (1.2..=3.6).contains(&g_i) {
                mid_g_sum += g_i;
                mid_g_cnt += 1;
            }
        }
    }
    let measured_midtone_gamma = if mid_g_cnt > 0 {
        mid_g_sum / (mid_g_cnt as f64)
    } else {
        eotf.gamma_value()
    };

    let has_rgb_subramps = meas.primary_ramps.iter().all(|r| r.len() >= 2);

    // Compute D65 channel gains and per-channel grayscale response curves
    let (d65_gains, channel_curves) = if let Some(m_inv) = invert_3x3(m_prim) {
        // Target CIE D65 white tristimulus (x=0.3127, y=0.3290) at net peak luminance
        let d65_x = (0.3127 / 0.3290) * net_lw;
        let d65_y = net_lw;
        let d65_z = ((1.0 - 0.3127 - 0.3290) / 0.3290) * net_lw;
        let raw_d65_rgb = mat_vec_mul(m_inv, [d65_x, d65_y, d65_z]);

        // Also compute native white RGB in primary space
        let native_w_rgb = mat_vec_mul(
            m_inv,
            [
                (meas.white.x - bx).max(0.0),
                (meas.white.y - by).max(0.0),
                (meas.white.z - bz).max(0.0),
            ],
        );

        let mut gains = [1.0f64; 3];
        for c in 0..3 {
            if native_w_rgb[c] > 1e-6 && raw_d65_rgb[c] > 1e-6 {
                gains[c] = raw_d65_rgb[c] / native_w_rgb[c];
            }
        }
        let max_g = gains[0].max(gains[1]).max(gains[2]).max(1e-6);
        for c in 0..3 {
            let norm_g = gains[c] / max_g;
            // Apply full undamped D65 whitepoint trim clamped to the safe [0.85, 1.0] ceiling
            gains[c] = norm_g.clamp(0.85, 1.0);
        }

        // Build direct per-channel EOTF curves if separate R, G, B sub-ramps were measured,
        // using each primary's highest-SNR tristimulus channel (X for Red, Y for Green, Z for Blue).
        let peak_prim_dom = [
            (meas.red.x - bx).max(1e-6),
            (meas.green.y - by).max(1e-6),
            (meas.blue.z - bz).max(1e-6),
        ];
        let mut direct_curves: [Vec<(f64, f64)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        if has_rgb_subramps {
            for c in 0..3 {
                direct_curves[c].push((0.0, 0.0));
                for &(u, ref r) in &meas.primary_ramps[c] {
                    let dom_val = match c {
                        0 => (r.x - bx).max(0.0),
                        1 => (r.y - by).max(0.0),
                        _ => (r.z - bz).max(0.0),
                    };
                    let norm_p = (dom_val / peak_prim_dom[c]).clamp(0.0, 1.0);
                    direct_curves[c].push((u.clamp(0.0, 1.0), norm_p));
                }
                direct_curves[c].push((1.0, 1.0));
                direct_curves[c].sort_by(|a, b| a.0.total_cmp(&b.0));
            }
        }

        // Extract per-channel optical output across the measured grayscale ramp
        let mut curves: [Vec<(f64, f64)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for &(u, ref reading) in &meas.grayscale {
            if u > 0.001 && u <= 0.14 && (reading.y - lb) < dark_snr_floor {
                continue;
            }
            let dxyz = [
                (reading.x - bx).max(0.0),
                (reading.y - by).max(0.0),
                (reading.z - bz).max(0.0),
            ];
            let lum_norm = ((reading.y - lb) / net_lw).clamp(0.0, 1.0);
            let rgb_lin = mat_vec_mul(m_inv, dxyz);
            // Smoothly taper per-channel chromaticity correction in dark shadows (<= 15%) where
            // colorimeter blue/red counts are noise-limited, ramping to 90% weight at >= 35%
            // where optical SNR is high (> 250 raw counts).
            let chroma_w = ((u - 0.15) / 0.20).clamp(0.0, 1.0) * 0.90;
            // Gate single-channel R/G/B sub-ramp blending above 25% so dim 20% blue/red patches
            // (< 0.4 cd/m²) cannot drag down the shadow EOTF.
            let direct_w = ((u - 0.25) / 0.20).clamp(0.0, 1.0) * 0.20;
            for c in 0..3 {
                let raw_gray_c = if native_w_rgb[c] > 1e-6 {
                    (rgb_lin[c] / native_w_rgb[c]).clamp(0.0, 1.0)
                } else {
                    lum_norm
                };
                let gray_norm_c =
                    ((1.0 - chroma_w) * lum_norm + chroma_w * raw_gray_c).clamp(0.0, 1.0);
                let norm_c = if has_rgb_subramps && direct_w > 0.0 {
                    let direct_val = sample_pchip(&direct_curves[c], u);
                    ((1.0 - direct_w) * gray_norm_c + direct_w * direct_val).clamp(0.0, 1.0)
                } else {
                    gray_norm_c
                };
                curves[c].push((u.clamp(0.0, 1.0), norm_c));
            }
        }

        (gains, curves)
    } else {
        // Fallback to luminance-only grayscale curve if primary matrix is degenerate
        let mut lum_curve = Vec::new();
        for &(u, ref reading) in &meas.grayscale {
            if u > 0.001 && u <= 0.14 && (reading.y - lb) < dark_snr_floor {
                continue;
            }
            let norm_y = ((reading.y - lb) / net_lw).clamp(0.0, 1.0);
            lum_curve.push((u.clamp(0.0, 1.0), norm_y));
        }
        ([1.0, 1.0, 1.0], [lum_curve.clone(), lum_curve.clone(), lum_curve])
    };

    // Enforce strict monotonicity + endpoint anchoring (0.0 -> 0.0, 1.0 -> 1.0) on each channel curve
    // with smooth power-law shadow-toe synthesis below the colorimeter's dark SNR floor so PCHIP
    // never develops flat plateaus or lifts near-black OLED shadows.
    let mut clean_curves: [Vec<(f64, f64)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for c in 0..3 {
        let mut pts = channel_curves[c].clone();
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-5);
        if pts.first().map(|p| p.0 > 0.001).unwrap_or(true) {
            pts.insert(0, (0.0, 0.0));
        } else {
            pts[0] = (0.0, 0.0);
        }
        if pts.last().map(|p| p.0 < 0.999).unwrap_or(true) {
            pts.push((1.0, 1.0));
        } else {
            let last_idx = pts.len() - 1;
            pts[last_idx] = (1.0, 1.0);
        }

        // Synthesize smooth, continuous power-law shadow-toe knots anchored to (u_first, y_first)
        // using a blend of the local and midtone panel gamma so no kink or shadow hump develops.
        if let Some(&(u_first, y_first)) = pts.get(1) {
            if u_first > 0.035 && y_first > 1e-5 && y_first < 0.5 {
                let g_first = y_first.ln() / u_first.ln();
                let g_toe = (0.5 * g_first + 0.5 * measured_midtone_gamma).clamp(1.8, 2.6);
                let mut toe_pts = Vec::new();
                for &u_toe in &[0.01, 0.02, 0.04, 0.06, 0.08, 0.10] {
                    if u_toe < u_first - 0.008 {
                        let y_toe = (y_first * (u_toe / u_first).powf(g_toe)).min(y_first * 0.95);
                        toe_pts.push((u_toe, y_toe));
                    }
                }
                if !toe_pts.is_empty() {
                    pts.splice(1..1, toe_pts);
                }
            }
        }

        // Smooth out any localized non-monotonic sensor jitter across interior knots
        for _ in 0..3 {
            for i in 1..(pts.len() - 1) {
                if pts[i].1 < pts[i - 1].1 || pts[i].1 > pts[i + 1].1 {
                    let u_span = (pts[i + 1].0 - pts[i - 1].0).max(1e-6);
                    let w = (pts[i].0 - pts[i - 1].0) / u_span;
                    pts[i].1 = pts[i - 1].1 + w * (pts[i + 1].1 - pts[i - 1].1);
                }
            }
        }
        let mut running_max = 0.0f64;
        for (idx, pt) in pts.iter_mut().enumerate() {
            let min_step = if idx == 0 { 0.0 } else { running_max + 1e-6 };
            running_max = pt.1.max(min_step).min(1.0);
            pt.1 = running_max;
        }
        if let Some(last) = pts.last_mut() {
            last.1 = 1.0;
        }
        clean_curves[c] = pts;
    }

    let mut vcgt: [Vec<u16>; 3] = [
        Vec::with_capacity(1024),
        Vec::with_capacity(1024),
        Vec::with_capacity(1024),
    ];
    let mut lut_curves: [Vec<f64>; 3] = [
        Vec::with_capacity(1024),
        Vec::with_capacity(1024),
        Vec::with_capacity(1024),
    ];

    for i in 0..1024 {
        let x = i as f64 / 1023.0;
        let v = if trc_mode == IccTrcMode::KwinDirectSrgb {
            kwin_srgb_precomp_input(x)
        } else {
            x
        };
        let target_lum = eotf_target_luminance(v, lw, lb, eotf);
        let target_norm = ((target_lum - lb) / net_lw).clamp(0.0, 1.0);
        // Smoothstep near-black taper below 6% for zero-black OLEDs so extrapolated shadow-toe
        // boosts do not lift codes 1..4 into visible near-black glow.
        let toe_blend = if lb < 0.005 && x < 0.06 {
            let t = (x / 0.06).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        } else {
            1.0
        };

        for c in 0..3 {
            // Desired linear optical output for channel c (scaled by D65 whitepoint gain)
            let desired_y = (target_norm * d65_gains[c]).clamp(0.0, 1.0);
            // Invert the panel's measured response M_c(u) = desired_y -> drive signal u*
            let mut drive_u = invert_measured_curve(&clean_curves[c], desired_y);
            if toe_blend < 1.0 && drive_u > x {
                drive_u = x + toe_blend * (drive_u - x);
            }
            if let Some(&prev) = lut_curves[c].last() {
                drive_u = drive_u.max(prev);
            }
            let u16_val = (drive_u.clamp(0.0, 1.0) * 65535.0).round() as u16;
            vcgt[c].push(u16_val);
            lut_curves[c].push(drive_u.clamp(0.0, 1.0));
        }
    }

    let mid_idx = 512;
    let midtone_50_vcgt = [
        vcgt[0][mid_idx] as f64 / 65535.0,
        vcgt[1][mid_idx] as f64 / 65535.0,
        vcgt[2][mid_idx] as f64 / 65535.0,
    ];

    (
        vcgt,
        VcgtSummary {
            d65_rgb_gains: d65_gains,
            midtone_50_vcgt,
            lut_curves,
            measured_midtone_gamma,
            used_measured_inversion: true,
            used_rgb_subramps: has_rgb_subramps,
        },
    )
}

/// Convert CIE XYZ (normalized to reference white `(xn, yn, zn)`) to CIE 1976 `(L*, a*, b*)`.
pub fn xyz_to_lab(x: f64, y: f64, z: f64, xn: f64, yn: f64, zn: f64) -> (f64, f64, f64) {
    let f = |t: f64| -> f64 {
        let delta: f64 = 6.0 / 29.0;
        if t > delta.powi(3) {
            t.cbrt()
        } else {
            t / (3.0 * delta.powi(2)) + 4.0 / 29.0
        }
    };
    let fx = f((x / xn.max(1e-6)).max(0.0));
    let fy = f((y / yn.max(1e-6)).max(0.0));
    let fz = f((z / zn.max(1e-6)).max(0.0));
    let l_star = (116.0 * fy - 16.0).max(0.0);
    let a_star = 500.0 * (fx - fy);
    let b_star = 200.0 * (fy - fz);
    (l_star, a_star, b_star)
}

/// Compute CIE ΔE00 (CIEDE2000) perceptual color difference between two CIE Lab colors.
pub fn ciede2000(lab1: (f64, f64, f64), lab2: (f64, f64, f64)) -> f64 {
    let (l1, a1, b1) = lab1;
    let (l2, a2, b2) = lab2;

    let c1 = (a1 * a1 + b1 * b1).sqrt();
    let c2 = (a2 * a2 + b2 * b2).sqrt();
    let c_bar = 0.5 * (c1 + c2);
    let c_bar7 = c_bar.powi(7);
    let g = 0.5 * (1.0 - (c_bar7 / (c_bar7 + 25.0_f64.powi(7))).sqrt());

    let a1_p = (1.0 + g) * a1;
    let a2_p = (1.0 + g) * a2;
    let c1_p = (a1_p * a1_p + b1 * b1).sqrt();
    let c2_p = (a2_p * a2_p + b2 * b2).sqrt();

    let h_deg = |ap: f64, b: f64| -> f64 {
        if ap.abs() < 1e-9 && b.abs() < 1e-9 {
            0.0
        } else {
            let deg = b.atan2(ap).to_degrees();
            if deg < 0.0 {
                deg + 360.0
            } else {
                deg
            }
        }
    };
    let h1_p = h_deg(a1_p, b1);
    let h2_p = h_deg(a2_p, b2);

    let dl_p = l2 - l1;
    let dc_p = c2_p - c1_p;

    let dh_deg = if c1_p * c2_p < 1e-9 {
        0.0
    } else {
        let diff = h2_p - h1_p;
        if diff.abs() <= 180.0 {
            diff
        } else if diff > 180.0 {
            diff - 360.0
        } else {
            diff + 360.0
        }
    };
    let dh_p = 2.0 * (c1_p * c2_p).sqrt() * (dh_deg.to_radians() * 0.5).sin();

    let l_bar_p = 0.5 * (l1 + l2);
    let c_bar_p = 0.5 * (c1_p + c2_p);
    let h_bar_p = if c1_p * c2_p < 1e-9 {
        h1_p + h2_p
    } else if (h1_p - h2_p).abs() <= 180.0 {
        0.5 * (h1_p + h2_p)
    } else if h1_p + h2_p < 360.0 {
        0.5 * (h1_p + h2_p + 360.0)
    } else {
        0.5 * (h1_p + h2_p - 360.0)
    };

    let t = 1.0
        - 0.17 * (h_bar_p - 30.0).to_radians().cos()
        + 0.24 * (2.0 * h_bar_p).to_radians().cos()
        + 0.32 * (3.0 * h_bar_p + 6.0).to_radians().cos()
        - 0.20 * (4.0 * h_bar_p - 63.0).to_radians().cos();

    let d_theta = 30.0 * (-((h_bar_p - 275.0) / 25.0).powi(2)).exp();
    let c_bar_p7 = c_bar_p.powi(7);
    let r_c = 2.0 * (c_bar_p7 / (c_bar_p7 + 25.0_f64.powi(7))).sqrt();
    let l_term = (l_bar_p - 50.0).powi(2);
    let s_l = 1.0 + (0.015 * l_term) / (20.0 + l_term).sqrt();
    let s_c = 1.0 + 0.045 * c_bar_p;
    let s_h = 1.0 + 0.015 * c_bar_p * t;
    let r_t = -r_c * (2.0 * d_theta).to_radians().sin();

    let term_l = dl_p / s_l;
    let term_c = dc_p / s_c;
    let term_h = dh_p / s_h;

    (term_l * term_l + term_c * term_c + term_h * term_h + r_t * term_c * term_h)
        .max(0.0)
        .sqrt()
}

/// Evaluate CIEDE2000 (`ΔE00`) for a grayscale reading:
/// returns `(de00_chromaticity_only, de00_full_with_luminance)` relative to CIE D65 and target EOTF.
pub fn evaluate_grayscale_de00(
    v: f64,
    reading: &XyzReading,
    lw: f64,
    lb: f64,
    eotf: EotfConfig,
) -> (f64, f64) {
    let lw = lw.max(1.0);
    let tgt_y = eotf_target_luminance(v, lw, lb, eotf).max(1e-6);
    let meas_y = reading.y.max(1e-6);

    // Chromaticity-only ΔE00 against D65 at equal luminance (undefined at 0 cd/m² OLED black)
    let de00_chroma = if reading.y < 0.01 {
        0.0
    } else {
        let eq_xn = meas_y * (0.3127 / 0.3290);
        let eq_zn = meas_y * ((1.0 - 0.3127 - 0.3290) / 0.3290);
        let lab_meas_eq = xyz_to_lab(reading.x, meas_y, reading.z, eq_xn, meas_y, eq_zn);
        ciede2000((100.0, 0.0, 0.0), lab_meas_eq)
    };

    // Full 3D ΔE00 (including both EOTF luminance error and D65 chromaticity error)
    let xn = lw * (0.3127 / 0.3290);
    let yn = lw;
    let zn = lw * ((1.0 - 0.3127 - 0.3290) / 0.3290);
    let tgt_x = tgt_y * (0.3127 / 0.3290);
    let tgt_z = tgt_y * ((1.0 - 0.3127 - 0.3290) / 0.3290);
    let lab_tgt = xyz_to_lab(tgt_x, tgt_y, tgt_z, xn, yn, zn);
    let lab_meas = xyz_to_lab(reading.x, reading.y, reading.z, xn, yn, zn);
    let de00_full = ciede2000(lab_tgt, lab_meas);

    (de00_chroma, de00_full)
}

/// Evaluate CIEDE2000 (`ΔE00`) of a measured verification patch against the target gamut + EOTF
/// reference XYZ (and post-VCGT simulated XYZ).
pub fn evaluate_verification_patch_de00(
    patch: &VerificationPatchReading,
    meas: &CalibrationMeasurements,
    display: DisplayTarget,
    gamut: ColorGamut,
    eotf: EotfConfig,
) -> (f64, (f64, f64)) {
    let lw = meas.white.y.max(1.0);
    let (safe_bx, safe_by, safe_bz) = sanitize_black_xyz(meas, display);
    let lb = safe_by.clamp(0.0, lw * 0.2);
    let net_lw = (lw - lb).max(1e-6);

    // Target linear RGB stimulus under target EOTF
    let mut lin_rgb = [0.0f64; 3];
    for c in 0..3 {
        let l_c = eotf_target_luminance(patch.stimulus_rgb[c], lw, lb, eotf);
        lin_rgb[c] = ((l_c - lb) / net_lw).clamp(0.0, 1.0);
    }

    // Target gamut RGB -> CIE XYZ (normalized to Y=1 at D65 white)
    let p = gamut.lcms_primaries();
    let prim_xyz = |ciexyy: &CIExyY| -> (f64, f64, f64) {
        let y_val = ciexyy.Y;
        let y_ch = ciexyy.y.max(1e-6);
        let x_val = (ciexyy.x / y_ch) * y_val;
        let z_val = ((1.0 - ciexyy.x - ciexyy.y) / y_ch) * y_val;
        (x_val, y_val, z_val)
    };
    let (rx, ry, rz) = prim_xyz(&p.Red);
    let (gx, gy, gz) = prim_xyz(&p.Green);
    let (bx, by, bz) = prim_xyz(&p.Blue);

    let tgt_x = safe_bx + net_lw * (rx * lin_rgb[0] + gx * lin_rgb[1] + bx * lin_rgb[2]);
    let tgt_y = safe_by + net_lw * (ry * lin_rgb[0] + gy * lin_rgb[1] + by * lin_rgb[2]);
    let tgt_z = safe_bz + net_lw * (rz * lin_rgb[0] + gz * lin_rgb[1] + bz * lin_rgb[2]);

    let sum_tgt = (tgt_x + tgt_y + tgt_z).max(1e-9);
    let tgt_xy = (tgt_x / sum_tgt, tgt_y / sum_tgt);

    let xn = lw * (0.3127 / 0.3290);
    let yn = lw;
    let zn = lw * ((1.0 - 0.3127 - 0.3290) / 0.3290);

    let lab_tgt = xyz_to_lab(tgt_x, tgt_y, tgt_z, xn, yn, zn);
    let lab_meas = xyz_to_lab(patch.reading.x, patch.reading.y, patch.reading.z, xn, yn, zn);

    (ciede2000(lab_tgt, lab_meas), tgt_xy)
}

fn attach_metadata_and_vcgt(
    profile: &mut Profile,
    display: DisplayTarget,
    custom_name: Option<&str>,
    gamut: ColorGamut,
    eotf: EotfConfig,
    vcgt_tables: &[Vec<u16>; 3],
    refinement_pass: u32,
) {
    let mut desc = MLU::new(1);
    let date = current_date_stamp();
    let display_name = display.effective_full_name(custom_name);
    let desc_text = if refinement_pass > 1 {
        format!(
            "Yutani {} [{}] - {} [{} // Pass {}]",
            display_name,
            gamut.short_code(),
            eotf.display_label(),
            date,
            refinement_pass
        )
    } else {
        format!(
            "Yutani {} [{}] - {} [{}]",
            display_name,
            gamut.short_code(),
            eotf.display_label(),
            date
        )
    };
    desc.set_text(&desc_text, Locale::none());
    profile.write_tag(TagSignature::ProfileDescriptionTag, Tag::MLU(&desc));

    let mut copy = MLU::new(1);
    copy.set_text(
        "Copyright 2026 Visitant Media LLC - Generated by Yutani",
        Locale::none(),
    );
    profile.write_tag(TagSignature::CopyrightTag, Tag::MLU(&copy));

    let vcgt_r = ToneCurve::new_tabulated(&vcgt_tables[0]);
    let vcgt_g = ToneCurve::new_tabulated(&vcgt_tables[1]);
    let vcgt_b = ToneCurve::new_tabulated(&vcgt_tables[2]);
    let vcgt_refs: [&ToneCurveRef; 3] = [&vcgt_r, &vcgt_g, &vcgt_b];
    profile.write_tag(TagSignature::VcgtTag, Tag::VcgtCurves(vcgt_refs));
}

/// Construct the ICC profile's `rTRC / gTRC / bTRC` tone curve according to `trc_mode`.
fn build_profile_trc_curve(
    white_lum: f64,
    black_lum: f64,
    eotf: EotfConfig,
    trc_mode: IccTrcMode,
) -> ToneCurve {
    match trc_mode {
        IccTrcMode::KwinDirectVcgt => ToneCurve::new(2.2),
        IccTrcMode::KwinDirectSrgb => {
            let curve_data = build_eotf_lut(100.0, 0.0, EotfConfig::Srgb);
            ToneCurve::new_tabulated(&curve_data)
        }
        IccTrcMode::StrictTargetEotf => match eotf {
            EotfConfig::PurePower { gamma } => ToneCurve::new(gamma.clamp(1.0, 4.0)),
            EotfConfig::Bt1886 { gamma } if black_lum < 0.005 => {
                // Zero-black OLED BT.1886 is identically V^gamma; using an exact parametric
                // gamma avoids quantized near-black LUT inversion in KWin/lcms2.
                ToneCurve::new(gamma.clamp(1.0, 4.0))
            }
            _ => {
                let curve_data = build_eotf_lut(white_lum, black_lum, eotf);
                ToneCurve::new_tabulated(&curve_data)
            }
        },
    }
}

/// Generate a baseline ICC profile from white/black luminance values, display target, gamut, and EOTF.
pub fn generate_bt1886_profile_with_eotf(
    display: DisplayTarget,
    custom_name: Option<&str>,
    gamut: ColorGamut,
    white_lum: f64,
    black_lum: f64,
    eotf: EotfConfig,
) -> Result<()> {
    let trc_curve =
        build_profile_trc_curve(white_lum, black_lum, eotf, IccTrcMode::default());
    let curves = [&trc_curve, &trc_curve, &trc_curve];

    let mut profile = Profile::new_rgb(
        &CIExyY { x: 0.3127, y: 0.3290, Y: 1.0 },
        &gamut.lcms_primaries(),
        &curves,
    )
    .context("failed to construct lcms2 RGB profile")?;

    // Baseline linear VCGT
    let mut ident = Vec::with_capacity(1024);
    for i in 0..1024 {
        ident.push(((i as f64 / 1023.0) * 65535.0).round() as u16);
    }
    attach_metadata_and_vcgt(
        &mut profile,
        display,
        custom_name,
        gamut,
        eotf,
        &[ident.clone(), ident.clone(), ident],
        1,
    );

    let filename = eotf.filename_for_named(display, custom_name, gamut);
    profile
        .save_profile_to_file(Path::new(&filename))
        .with_context(|| format!("failed to write {filename}"))?;
    println!("Saved {filename}");
    Ok(())
}

/// Internal helper to construct and save a calibrated ICC profile using validated uncalibrated
/// panel measurements (`meas`) for `rXYZ / gXYZ / bXYZ` and a supplied 3x1024 `vcgt` LUT.
#[allow(clippy::too_many_arguments)]
fn build_and_save_calibrated_profile(
    meas: &CalibrationMeasurements,
    display: DisplayTarget,
    custom_name: Option<&str>,
    gamut: ColorGamut,
    eotf: EotfConfig,
    trc_mode: IccTrcMode,
    vcgt_tables: &[Vec<u16>; 3],
    vcgt_summary: &VcgtSummary,
    refinement_pass: u32,
) -> Result<Vec<PathBuf>> {
    // If white luminance is near-zero (e.g. cap was left on during a dry run),
    // fall back to sensible display defaults so profile creation still succeeds.
    let valid_optical = meas.white.y > 1.0 && (meas.red.y + meas.green.y + meas.blue.y) > 0.5;

    let (_, safe_lb, _) = sanitize_black_xyz(meas, display);
    let (white_lum, black_lum) = if valid_optical {
        let max_gain = vcgt_summary.d65_rgb_gains[1].clamp(0.5, 1.0);
        (meas.white.y * max_gain, safe_lb)
    } else {
        (display.default_target_nits(), display.fallback_black_nits())
    };

    // Once the 3x1024 VCGT LUT is applied, the calibrated display's effective white point
    // is locked to CIE D65 (x = 0.3127, y = 0.3290), avoiding double chromatic adaptation in lcms2.
    let white_xyy = if valid_optical && !vcgt_summary.used_measured_inversion {
        let (wx, wy, _) = meas.white.to_xyy();
        CIExyY {
            x: wx.clamp(0.20, 0.45),
            y: wy.clamp(0.20, 0.45),
            Y: 1.0,
        }
    } else {
        CIExyY {
            x: 0.3127,
            y: 0.3290,
            Y: 1.0,
        }
    };

    // Write validated measured panel primaries into `rXYZ / gXYZ / bXYZ` so KWin's 3x3 gamut
    // shader corrects panel primary overshoot (e.g. wide-gamut Blue/Cyan/Green drift) against
    // the target space; fall back to standard reference primaries if measurements fail bounds.
    let (rx, ry, r_lum) = meas.red.to_xyy();
    let (gx, gy, g_lum) = meas.green.to_xyy();
    let (bx, by, b_lum) = meas.blue.to_xyy();
    let primaries_sane = valid_optical
        && r_lum > 1.0
        && g_lum > 1.0
        && b_lum > 0.5
        && (0.58..=0.72).contains(&rx)
        && (0.28..=0.38).contains(&ry)
        && (0.18..=0.36).contains(&gx)
        && (0.55..=0.75).contains(&gy)
        && (0.12..=0.18).contains(&bx)
        && (0.03..=0.10).contains(&by);

    let primaries = if primaries_sane {
        let gains = vcgt_summary.d65_rgb_gains;
        let r_eff = r_lum * gains[0];
        let g_eff = g_lum * gains[1];
        let b_eff = b_lum * gains[2];
        let lum_sum = (r_eff + g_eff + b_eff).max(1e-6);
        CIExyYTRIPLE {
            Red: CIExyY {
                x: rx,
                y: ry,
                Y: r_eff / lum_sum,
            },
            Green: CIExyY {
                x: gx,
                y: gy,
                Y: g_eff / lum_sum,
            },
            Blue: CIExyY {
                x: bx,
                y: by,
                Y: b_eff / lum_sum,
            },
        }
    } else {
        gamut.lcms_primaries()
    };

    let trc_curve = build_profile_trc_curve(white_lum, black_lum, eotf, trc_mode);
    let curves = [&trc_curve, &trc_curve, &trc_curve];

    let mut profile = Profile::new_rgb(&white_xyy, &primaries, &curves)
        .context("failed to construct lcms2 RGB profile")?;

    attach_metadata_and_vcgt(
        &mut profile,
        display,
        custom_name,
        gamut,
        eotf,
        vcgt_tables,
        refinement_pass,
    );

    let mut saved_paths = Vec::new();
    let base_filename = eotf.filename_for_named(display, custom_name, gamut);
    let filename = if refinement_pass > 1 {
        if let Some(stem) = base_filename.strip_suffix(".icc") {
            format!("{stem}_Pass{refinement_pass}.icc")
        } else {
            format!("{base_filename}_Pass{refinement_pass}.icc")
        }
    } else {
        base_filename
    };

    let local_path = PathBuf::from(&filename);
    profile
        .save_profile_to_file(&local_path)
        .with_context(|| format!("failed to write {filename}"))?;
    saved_paths.push(local_path);

    if let Ok(home) = std::env::var("HOME") {
        let icc_dir = PathBuf::from(home).join(".local/share/icc");
        if std::fs::create_dir_all(&icc_dir).is_ok() {
            let user_icc = icc_dir.join(&filename);
            if profile.save_profile_to_file(&user_icc).is_ok() {
                saved_paths.push(user_icc);
            }
        }
    }

    Ok(saved_paths)
}

/// Generate a calibrated ICC profile from real Spyder sensor measurements, display target,
/// color gamut space, chosen EOTF, and KWin/Wayland TRC mode, computing the inverted 3-channel
/// `vcgt` LUTs and saving to both the working directory and `~/.local/share/icc/`.
pub fn generate_profile_from_measurements(
    meas: &CalibrationMeasurements,
    display: DisplayTarget,
    custom_name: Option<&str>,
    gamut: ColorGamut,
    eotf: EotfConfig,
    trc_mode: IccTrcMode,
) -> Result<(Vec<PathBuf>, VcgtSummary)> {
    // Compute real measured-curve PCHIP inversion & D65 grey-balance VCGT tables first
    // so the ICC profile's whitepoint and primary luminance weights describe the post-VCGT state.
    let (vcgt_tables, vcgt_summary) = compute_vcgt_tables(meas, display, eotf, trc_mode);
    let saved_paths = build_and_save_calibrated_profile(
        meas,
        display,
        custom_name,
        gamut,
        eotf,
        trc_mode,
        &vcgt_tables,
        &vcgt_summary,
        1,
    )?;
    Ok((saved_paths, vcgt_summary))
}

/// Closed-loop 2nd-pass refinement: compose the measured post-ICC residual trim from
/// `verify_meas` onto the active `base_vcgt` LUT while preserving the original uncalibrated
/// panel primaries (`base_meas`) in `rXYZ / gXYZ / bXYZ` and guarding near-black OLED shadows.
#[allow(clippy::too_many_arguments)]
pub fn refine_profile_from_verification(
    base_meas: &CalibrationMeasurements,
    base_vcgt: &VcgtSummary,
    verify_meas: &CalibrationMeasurements,
    display: DisplayTarget,
    custom_name: Option<&str>,
    gamut: ColorGamut,
    eotf: EotfConfig,
    trc_mode: IccTrcMode,
    refinement_pass: u32,
) -> Result<(Vec<PathBuf>, VcgtSummary)> {
    // Solve the uncompensated residual error curve directly from the post-ICC verification sweep
    let (_, residual) = compute_vcgt_tables(verify_meas, display, eotf, IccTrcMode::KwinDirectVcgt);
    let (_, safe_lb, _) = sanitize_black_xyz(base_meas, display);

    let mut vcgt_tables: [Vec<u16>; 3] = [
        Vec::with_capacity(1024),
        Vec::with_capacity(1024),
        Vec::with_capacity(1024),
    ];
    let mut lut_curves: [Vec<f64>; 3] = [
        Vec::with_capacity(1024),
        Vec::with_capacity(1024),
        Vec::with_capacity(1024),
    ];

    // Closed-loop damping (0.85) prevents overshoot from ±1-count sensor noise while safety-clamping
    // each pass to ±4% max trim and gating out <6% near-black OLED codes.
    const LOOP_GAIN: f64 = 0.85;
    const MAX_TRIM: f64 = 0.04;

    for i in 0..1024 {
        let x = i as f64 / 1023.0;
        let shadow_gate = if safe_lb < 0.005 {
            smoothstep(0.06, 0.14, x)
        } else {
            smoothstep(0.02, 0.08, x)
        };

        let (v_eval, w_srgb, v_src) = if trc_mode == IccTrcMode::KwinDirectSrgb {
            let v_s = srgb_eotf(x).powf(1.0 / 2.2);
            let w = smoothstep(0.06, 0.16, x);
            let v_eff = (x + w * (v_s - x)).clamp(0.0, 1.0);
            (v_eff, w, v_s)
        } else {
            (x, 0.0, x)
        };

        let res_rgb = residual.sample_rgb(v_eval);

        for c in 0..3 {
            let delta = ((res_rgb[c] - v_eval) * LOOP_GAIN).clamp(-MAX_TRIM, MAX_TRIM) * shadow_gate;
            let x_adj = if w_srgb > 0.0 {
                let dx_srgb = srgb_oetf((v_src + delta).clamp(0.0, 1.0).powf(2.2)) - x;
                (x + (1.0 - w_srgb) * delta + w_srgb * dx_srgb).clamp(0.0, 1.0)
            } else {
                (x + delta).clamp(0.0, 1.0)
            };

            let mut out_val = if i == 0 {
                0.0
            } else {
                base_vcgt.sample_channel(c, x_adj)
            };
            if let Some(&prev) = lut_curves[c].last() {
                out_val = out_val.max(prev);
            }
            let clamped = out_val.clamp(0.0, 1.0);
            vcgt_tables[c].push((clamped * 65535.0).round() as u16);
            lut_curves[c].push(clamped);
        }
    }

    let mid_idx = 512;
    let midtone_50_vcgt = [
        vcgt_tables[0][mid_idx] as f64 / 65535.0,
        vcgt_tables[1][mid_idx] as f64 / 65535.0,
        vcgt_tables[2][mid_idx] as f64 / 65535.0,
    ];
    let mut new_gains = [1.0f64; 3];
    for c in 0..3 {
        let res_g = 1.0 + LOOP_GAIN * (residual.d65_rgb_gains[c] - 1.0);
        new_gains[c] = (base_vcgt.d65_rgb_gains[c] * res_g).clamp(0.80, 1.0);
    }
    let max_g = new_gains[0].max(new_gains[1]).max(new_gains[2]).max(1e-6);
    for g in &mut new_gains {
        *g = (*g / max_g).clamp(0.80, 1.0);
    }

    let refined_summary = VcgtSummary {
        d65_rgb_gains: new_gains,
        midtone_50_vcgt,
        lut_curves,
        measured_midtone_gamma: base_vcgt.measured_midtone_gamma,
        used_measured_inversion: true,
        used_rgb_subramps: base_vcgt.used_rgb_subramps,
    };

    let saved_paths = build_and_save_calibrated_profile(
        base_meas,
        display,
        custom_name,
        gamut,
        eotf,
        trc_mode,
        &vcgt_tables,
        &refined_summary,
        refinement_pass.max(2),
    )?;

    Ok((saved_paths, refined_summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn display_targets_have_unique_cli_keys_and_roundtrip() {
        let mut keys = HashSet::new();
        for &target in DisplayTarget::ALL {
            let key = target.cli_key();
            assert!(keys.insert(key), "duplicate DisplayTarget CLI key: {key}");
            assert_eq!(DisplayTarget::from_cli_str(key), target);
        }
    }

    #[test]
    fn custom_name_sanitization_and_fallback() {
        assert_eq!(sanitize_profile_token("MSI MPG 321URX / OLED"), "MSI_MPG_321URX_OLED");
        assert_eq!(
            DisplayTarget::GenericQdOled.effective_short_code(Some("Samsung S95D")),
            "Samsung_S95D"
        );
        assert_eq!(
            DisplayTarget::Pa32Ucdm.effective_short_code(Some("   ")),
            "PA32UCDM"
        );
        assert_eq!(
            DisplayTarget::FsiXmp310.effective_full_name(None),
            "Flanders Scientific XMP310"
        );
        assert_eq!(
            DisplayTarget::Pa32Ucdm.effective_full_name(Some("PA32\x00UCDM\n\x1b[31m")),
            "PA32UCDM[31m"
        );
    }

    #[test]
    fn edid_parser_extracts_manufacturer_and_model() {
        let mut edid = [0u8; 128];
        edid[..8].copy_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
        // "AUS" = (1 << 10) | (21 << 5) | 19 = 0x06B3
        edid[8] = 0x06;
        edid[9] = 0xB3;
        // Monitor Name descriptor at byte 72
        edid[72..77].copy_from_slice(&[0x00, 0x00, 0x00, 0xFC, 0x00]);
        edid[77..90].copy_from_slice(b"PA32UCDM\n    ");

        let (mfg, model) = parse_edid_monitor_info(&edid).expect("EDID parse failed");
        assert_eq!(mfg, "AUS");
        assert_eq!(model, "PA32UCDM");
        assert_eq!(
            DisplayTarget::try_match_edid_name(&model),
            Some(DisplayTarget::Pa32Ucdm)
        );
    }
}

