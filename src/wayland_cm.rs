// Copyright 2026 Visitant Media LLC
// Yutani - Native Wayland Color Management (wp_color_manager_v1) Patch Pipeline

use std::collections::HashMap;
use std::ffi::c_void;

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_compositor::WlCompositor,
    wl_output::{self, WlOutput},
    wl_region::WlRegion,
    wl_registry::{self, WlRegistry},
    wl_subcompositor::WlSubcompositor,
    wl_subsurface::WlSubsurface,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_output_v1::{self, WpColorManagementOutputV1},
    wp_color_management_surface_feedback_v1::{self, WpColorManagementSurfaceFeedbackV1},
    wp_color_management_surface_v1::WpColorManagementSurfaceV1,
    wp_color_manager_v1::{self, Feature, Primaries, RenderIntent, TransferFunction, WpColorManagerV1},
    wp_image_description_creator_params_v1::WpImageDescriptionCreatorParamsV1,
    wp_image_description_info_v1::{self, WpImageDescriptionInfoV1},
    wp_image_description_v1::{self, WpImageDescriptionV1},
};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport,
    wp_viewporter::WpViewporter,
};

use crate::icc::{ColorGamut, EotfConfig, IccTrcMode};

/// User-selectable strategy for Wayland `wp_color_manager_v1` patch surface tagging.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WaylandVerifyTagMode {
    /// Recommended default:
    /// - Calibration & OSD alignment tag patches with the output's current preferred
    ///   `wp_image_description_v1` (1:1 pass-through per Wayland CM design).
    /// - Post-ICC verification tags patches with a parametric target `wp_image_description_v1`
    ///   when `StrictTargetEotf` TRC mode is selected, or output pass-through for
    ///   `KwinDirectSrgb` / `KwinDirectVcgt` profiles (avoiding double-gamma on sRGB TRC profiles).
    #[default]
    Auto,
    /// Always tag verification patches with a parametric `wp_image_description_v1` matching the
    /// chosen Target Gamut + Target EOTF (tests end-to-end compositor color management).
    /// Calibration & OSD alignment still use output pass-through.
    TargetParametric,
    /// Always tag both calibration and verification patches with the output's preferred
    /// `wp_image_description_v1` (1:1 pass-through to the output's active calibration).
    OutputPassThrough,
    /// Bypass the `wp_color_manager_v1` subsurface overlay and use the legacy `egui` 4x4 Bayer
    /// FRC dithered patch renderer.
    LegacyEgui,
}

impl WaylandVerifyTagMode {
    pub const ALL: [WaylandVerifyTagMode; 4] = [
        WaylandVerifyTagMode::Auto,
        WaylandVerifyTagMode::TargetParametric,
        WaylandVerifyTagMode::OutputPassThrough,
        WaylandVerifyTagMode::LegacyEgui,
    ];

    pub fn button_label(self) -> &'static str {
        match self {
            Self::Auto => " [ AUTO (PASS-THROUGH / PARAMETRIC) ] ",
            Self::TargetParametric => " [ FORCE PARAMETRIC VERIFY ] ",
            Self::OutputPassThrough => " [ FORCE OUTPUT PASS-THROUGH ] ",
            Self::LegacyEgui => " [ LEGACY EGUI FRC ] ",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Output Pass-Through for Cal; Parametric for Strict EOTF Verify)",
            Self::TargetParametric => "Force Parametric Target Tag for Verification (End-to-End CM)",
            Self::OutputPassThrough => "Force Output Pass-Through Tag (1:1 Output Encoding)",
            Self::LegacyEgui => "Legacy egui 4x4 Bayer FRC (wp_color_manager_v1 overlay off)",
        }
    }

    /// Resolve which `PatchTagSpec` should be attached to the measurement patch surface.
    /// Returns `None` when `LegacyEgui` is selected.
    pub fn resolve_patch_tag(
        self,
        is_verify: bool,
        trc_mode: IccTrcMode,
        gamut: ColorGamut,
        eotf: EotfConfig,
        target_nits: f64,
        is_oled: bool,
    ) -> Option<PatchTagSpec> {
        match self {
            Self::LegacyEgui => None,
            Self::OutputPassThrough => Some(PatchTagSpec::OutputPassThrough),
            Self::TargetParametric => {
                if !is_verify || gamut == ColorGamut::Native {
                    Some(PatchTagSpec::OutputPassThrough)
                } else {
                    Some(PatchTagSpec::TargetParametric {
                        gamut,
                        eotf,
                        target_nits,
                        is_oled,
                    })
                }
            }
            Self::Auto => {
                if is_verify
                    && trc_mode == IccTrcMode::StrictTargetEotf
                    && gamut != ColorGamut::Native
                {
                    Some(PatchTagSpec::TargetParametric {
                        gamut,
                        eotf,
                        target_nits,
                        is_oled,
                    })
                } else {
                    Some(PatchTagSpec::OutputPassThrough)
                }
            }
        }
    }
}

/// Requested color description to attach to Yutani's 32-bit Wayland measurement patch surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PatchTagSpec {
    /// Tag the patch with the output's current preferred `wp_image_description_v1` so the
    /// compositor performs an identity pass-through into the output's current encoding.
    OutputPassThrough,
    /// Tag the patch with a client-created parametric `wp_image_description_v1` for the chosen
    /// target gamut + EOTF so the compositor performs real color-managed conversion during
    /// post-ICC verification.
    TargetParametric {
        gamut: ColorGamut,
        eotf: EotfConfig,
        target_nits: f64,
        is_oled: bool,
    },
}

/// Cache key for comparing whether a `PatchTagSpec` has changed without floating-point quirks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PatchTagKey {
    OutputPassThrough { preferred_identity: u64 },
    TargetParametric {
        gamut: ColorGamut,
        eotf_kind: u8,
        gamma_x10000: u32,
        target_nits_u32: u32,
        is_oled: bool,
    },
}

impl PatchTagKey {
    fn from_spec(spec: PatchTagSpec, preferred_identity: u64) -> Self {
        match spec {
            PatchTagSpec::OutputPassThrough => Self::OutputPassThrough { preferred_identity },
            PatchTagSpec::TargetParametric {
                gamut,
                eotf,
                target_nits,
                is_oled,
            } => {
                let (eotf_kind, gamma_x10000) = match eotf {
                    EotfConfig::Bt1886 { gamma } => (0, (gamma * 10000.0).round() as u32),
                    EotfConfig::PurePower { gamma } => (1, (gamma * 10000.0).round() as u32),
                    EotfConfig::Srgb => (2, 0),
                };
                Self::TargetParametric {
                    gamut,
                    eotf_kind,
                    gamma_x10000,
                    target_nits_u32: target_nits.round().clamp(10.0, 10000.0) as u32,
                    is_oled,
                }
            }
        }
    }
}

/// Live colorimetric metadata reported by the compositor via `wp_image_description_info_v1`.
#[derive(Debug, Clone, Default)]
pub struct OutputColorInfo {
    pub identity: u64,
    pub is_icc: bool,
    pub icc_size: Option<u32>,
    pub primaries_named: Option<String>,
    /// `[R, G, B, W]` CIE 1931 xy coordinates.
    pub primaries_xy: Option<[(f64, f64); 4]>,
    pub tf_named: Option<String>,
    pub tf_power: Option<f64>,
    /// `(min_lum_nits, max_lum_nits, reference_lum_nits)`
    pub luminances: Option<(f64, u32, u32)>,
    /// `(min_lum_nits, max_lum_nits)`
    pub target_luminance: Option<(f64, u32)>,
}

impl OutputColorInfo {
    pub fn summary_line(&self) -> String {
        if self.is_icc {
            let sz = self
                .icc_size
                .map(|b| format!("{b} B"))
                .unwrap_or_else(|| String::from("? B"));
            return format!("ICC profile ({sz}, id={})", self.identity);
        }
        let mut parts = Vec::new();
        if let Some(ref p) = self.primaries_named {
            parts.push(format!("primaries={p}"));
        } else if let Some(xy) = self.primaries_xy {
            parts.push(format!(
                "primaries=custom(W:{:.4},{:.4})",
                xy[3].0, xy[3].1
            ));
        }
        if let Some(ref tf) = self.tf_named {
            parts.push(format!("tf={tf}"));
        } else if let Some(g) = self.tf_power {
            parts.push(format!("tf=pow({g:.3})"));
        }
        if let Some((min_l, max_l, ref_l)) = self.luminances {
            parts.push(format!("lum={min_l:.3}..{max_l} (ref {ref_l} cd/m²)"));
        }
        if parts.is_empty() {
            format!("parametric (id={})", self.identity)
        } else {
            format!("{} (id={})", parts.join(", "), self.identity)
        }
    }
}

/// Capabilities advertised by the Wayland compositor for `wp_color_manager_v1` and patch rendering.
#[derive(Debug, Clone, Default)]
pub struct WaylandCmCapabilities {
    pub protocol_version: u32,
    pub has_single_pixel_buffer: bool,
    pub has_viewporter: bool,
    pub has_subcompositor: bool,
    pub supports_parametric: bool,
    pub supports_icc_v2_v4: bool,
    pub supports_set_primaries: bool,
    pub supports_set_tf_power: bool,
    pub supports_set_luminances: bool,
    pub supported_intents: Vec<RenderIntent>,
    pub supported_primaries: Vec<Primaries>,
    pub supported_tfs: Vec<TransferFunction>,
}

impl WaylandCmCapabilities {
    pub fn can_render_tagged_patches(&self) -> bool {
        self.protocol_version > 0
            && self.has_single_pixel_buffer
            && self.has_viewporter
            && self.has_subcompositor
    }

    pub fn summary_line(&self) -> String {
        let mut feats = Vec::new();
        if self.supports_parametric {
            feats.push("parametric");
        }
        if self.supports_icc_v2_v4 {
            feats.push("icc_v2_v4");
        }
        if self.supports_set_tf_power {
            feats.push("tf_power");
        }
        if self.supports_set_primaries {
            feats.push("custom_primaries");
        }
        if self.supports_set_luminances {
            feats.push("luminances");
        }
        let spb = if self.has_single_pixel_buffer {
            "32-bit SPB"
        } else {
            "no-SPB"
        };
        format!(
            "wp_color_manager_v1 (v{}, {spb}, features=[{}])",
            self.protocol_version,
            if feats.is_empty() {
                String::from("basic")
            } else {
                feats.join(",")
            }
        )
    }

    fn preferred_intent_for_verify(&self) -> RenderIntent {
        if self.supported_intents.contains(&RenderIntent::Relative) {
            RenderIntent::Relative
        } else {
            RenderIntent::Perceptual
        }
    }
}

/// Convert a normalized `[0.0, 1.0]` channel stimulus into a 32-bit unsigned normalized integer
/// for `wp_single_pixel_buffer_v1`.
#[inline]
pub fn f64_to_u32_unorm(v: f64) -> u32 {
    if !v.is_finite() || v <= 0.0 {
        0
    } else if v >= 1.0 {
        u32::MAX
    } else {
        (v * (u32::MAX as f64)).round().clamp(0.0, u32::MAX as f64) as u32
    }
}

fn format_primaries_name(p: Primaries) -> &'static str {
    match p {
        Primaries::Srgb => "Rec.709/sRGB",
        Primaries::PalM => "PAL-M",
        Primaries::Pal => "PAL",
        Primaries::Ntsc => "NTSC",
        Primaries::GenericFilm => "GenericFilm",
        Primaries::Bt2020 => "BT.2020",
        Primaries::Cie1931Xyz => "CIE1931-XYZ",
        Primaries::DciP3 => "DCI-P3",
        Primaries::DisplayP3 => "Display-P3",
        Primaries::AdobeRgb => "AdobeRGB",
        _ => "Unknown",
    }
}

fn format_tf_name(tf: TransferFunction) -> &'static str {
    match tf {
        TransferFunction::Bt1886 => "BT.1886",
        TransferFunction::Gamma22 => "Gamma2.2",
        TransferFunction::Gamma28 => "Gamma2.8",
        TransferFunction::St240 => "ST240",
        TransferFunction::ExtLinear => "ExtLinear",
        TransferFunction::Log100 => "Log100",
        TransferFunction::Log316 => "Log316",
        TransferFunction::Xvycc => "xvYCC",
        TransferFunction::Srgb => "sRGB",
        TransferFunction::ExtSrgb => "Ext-sRGB",
        TransferFunction::St2084Pq => "ST2084-PQ",
        TransferFunction::St428 => "ST428",
        TransferFunction::Hlg => "HLG",
        TransferFunction::CompoundPower24 => "sRGB-Piecewise(Compound2.4)",
        _ => "Unknown",
    }
}

#[derive(Debug, Clone)]
enum ImageDescStatus {
    Pending,
    Ready { identity: u64 },
    Failed { cause: String, msg: String },
}

#[derive(Debug, Clone, Copy)]
struct ImageDescSlot(u64);

#[derive(Debug, Clone, Copy)]
struct InfoSlot(u64);

struct InfoBuilder {
    info: OutputColorInfo,
    done: bool,
}

struct OverlayState {
    compositor: Option<WlCompositor>,
    subcompositor: Option<WlSubcompositor>,
    viewporter: Option<WpViewporter>,
    single_pixel_mgr: Option<WpSinglePixelBufferManagerV1>,
    color_manager: Option<WpColorManagerV1>,
    caps: WaylandCmCapabilities,
    cm_done: bool,
    preferred_dirty: bool,
    preferred_identity_hint: u64,
    next_slot: u64,
    desc_statuses: HashMap<u64, ImageDescStatus>,
    info_builders: HashMap<u64, InfoBuilder>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            compositor: None,
            subcompositor: None,
            viewporter: None,
            single_pixel_mgr: None,
            color_manager: None,
            caps: WaylandCmCapabilities::default(),
            cm_done: false,
            preferred_dirty: false,
            preferred_identity_hint: 0,
            next_slot: 1,
            desc_statuses: HashMap::new(),
            info_builders: HashMap::new(),
        }
    }
}

impl OverlayState {
    fn alloc_slot(&mut self) -> u64 {
        let id = self.next_slot;
        self.next_slot = self.next_slot.wrapping_add(1).max(1);
        id
    }
}

impl Dispatch<WlRegistry, ()> for OverlayState {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" if state.compositor.is_none() => {
                    let v = version.min(6);
                    state.compositor = Some(registry.bind::<WlCompositor, _, _>(name, v, qh, ()));
                }
                "wl_subcompositor" if state.subcompositor.is_none() => {
                    state.subcompositor =
                        Some(registry.bind::<WlSubcompositor, _, _>(name, 1, qh, ()));
                    state.caps.has_subcompositor = true;
                }
                "wp_viewporter" if state.viewporter.is_none() => {
                    state.viewporter = Some(registry.bind::<WpViewporter, _, _>(name, 1, qh, ()));
                    state.caps.has_viewporter = true;
                }
                "wp_single_pixel_buffer_manager_v1" if state.single_pixel_mgr.is_none() => {
                    state.single_pixel_mgr =
                        Some(registry.bind::<WpSinglePixelBufferManagerV1, _, _>(name, 1, qh, ()));
                    state.caps.has_single_pixel_buffer = true;
                }
                "wp_color_manager_v1" if state.color_manager.is_none() => {
                    let v = version.min(2);
                    state.color_manager =
                        Some(registry.bind::<WpColorManagerV1, _, _>(name, v, qh, ()));
                    state.caps.protocol_version = v;
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlCompositor, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WlCompositor,
        _: <WlCompositor as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSubcompositor, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WlSubcompositor,
        _: <WlSubcompositor as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSurface, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WlSurface,
        _: <WlSurface as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSubsurface, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WlSubsurface,
        _: <WlSubsurface as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlRegion, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WlRegion,
        _: <WlRegion as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlBuffer, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WlBuffer,
        _: <WlBuffer as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpViewporter, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WpViewporter,
        _: <WpViewporter as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpViewport, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WpViewport,
        _: <WpViewport as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpSinglePixelBufferManagerV1, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WpSinglePixelBufferManagerV1,
        _: <WpSinglePixelBufferManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpColorManagerV1, ()> for OverlayState {
    fn event(
        state: &mut Self,
        _: &WpColorManagerV1,
        event: wp_color_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wp_color_manager_v1::Event::SupportedIntent { render_intent } => {
                if let WEnum::Value(intent) = render_intent {
                    if !state.caps.supported_intents.contains(&intent) {
                        state.caps.supported_intents.push(intent);
                    }
                }
            }
            wp_color_manager_v1::Event::SupportedFeature { feature } => {
                if let WEnum::Value(feat) = feature {
                    match feat {
                        Feature::Parametric => state.caps.supports_parametric = true,
                        Feature::IccV2V4 => state.caps.supports_icc_v2_v4 = true,
                        Feature::SetPrimaries => state.caps.supports_set_primaries = true,
                        Feature::SetTfPower => state.caps.supports_set_tf_power = true,
                        Feature::SetLuminances => state.caps.supports_set_luminances = true,
                        _ => {}
                    }
                }
            }
            wp_color_manager_v1::Event::SupportedTfNamed { tf } => {
                if let WEnum::Value(t) = tf {
                    if !state.caps.supported_tfs.contains(&t) {
                        state.caps.supported_tfs.push(t);
                    }
                }
            }
            wp_color_manager_v1::Event::SupportedPrimariesNamed { primaries } => {
                if let WEnum::Value(p) = primaries {
                    if !state.caps.supported_primaries.contains(&p) {
                        state.caps.supported_primaries.push(p);
                    }
                }
            }
            wp_color_manager_v1::Event::Done => {
                state.cm_done = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementSurfaceV1, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WpColorManagementSurfaceV1,
        _: <WpColorManagementSurfaceV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpColorManagementSurfaceFeedbackV1, ()> for OverlayState {
    fn event(
        state: &mut Self,
        _: &WpColorManagementSurfaceFeedbackV1,
        event: wp_color_management_surface_feedback_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wp_color_management_surface_feedback_v1::Event::PreferredChanged { identity } => {
                state.preferred_identity_hint = identity as u64;
                state.preferred_dirty = true;
            }
            wp_color_management_surface_feedback_v1::Event::PreferredChanged2 {
                identity_hi,
                identity_lo,
            } => {
                state.preferred_identity_hint = ((identity_hi as u64) << 32) | (identity_lo as u64);
                state.preferred_dirty = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionCreatorParamsV1, ()> for OverlayState {
    fn event(
        _: &mut Self,
        _: &WpImageDescriptionCreatorParamsV1,
        _: <WpImageDescriptionCreatorParamsV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpImageDescriptionV1, ImageDescSlot> for OverlayState {
    fn event(
        state: &mut Self,
        _: &WpImageDescriptionV1,
        event: wp_image_description_v1::Event,
        slot: &ImageDescSlot,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let status = match event {
            wp_image_description_v1::Event::Ready { identity } => ImageDescStatus::Ready {
                identity: identity as u64,
            },
            wp_image_description_v1::Event::Ready2 {
                identity_hi,
                identity_lo,
            } => ImageDescStatus::Ready {
                identity: ((identity_hi as u64) << 32) | (identity_lo as u64),
            },
            wp_image_description_v1::Event::Failed { cause, msg } => ImageDescStatus::Failed {
                cause: format!("{cause:?}"),
                msg,
            },
            _ => return,
        };
        state.desc_statuses.insert(slot.0, status);
    }
}

impl Dispatch<WpImageDescriptionInfoV1, InfoSlot> for OverlayState {
    fn event(
        state: &mut Self,
        _: &WpImageDescriptionInfoV1,
        event: wp_image_description_info_v1::Event,
        slot: &InfoSlot,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(builder) = state.info_builders.get_mut(&slot.0) else {
            return;
        };
        match event {
            wp_image_description_info_v1::Event::Done => {
                builder.done = true;
            }
            wp_image_description_info_v1::Event::IccFile { icc: _fd, icc_size } => {
                builder.info.is_icc = true;
                builder.info.icc_size = Some(icc_size);
                // `_fd` (OwnedFd) drops here and closes cleanly with zero leak.
            }
            wp_image_description_info_v1::Event::Primaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                w_x,
                w_y,
            } => {
                builder.info.primaries_xy = Some([
                    (r_x as f64 / 1_000_000.0, r_y as f64 / 1_000_000.0),
                    (g_x as f64 / 1_000_000.0, g_y as f64 / 1_000_000.0),
                    (b_x as f64 / 1_000_000.0, b_y as f64 / 1_000_000.0),
                    (w_x as f64 / 1_000_000.0, w_y as f64 / 1_000_000.0),
                ]);
            }
            wp_image_description_info_v1::Event::PrimariesNamed { primaries } => {
                if let WEnum::Value(p) = primaries {
                    builder.info.primaries_named = Some(format_primaries_name(p).to_string());
                }
            }
            wp_image_description_info_v1::Event::TfPower { eexp } => {
                builder.info.tf_power = Some(eexp as f64 / 10_000.0);
            }
            wp_image_description_info_v1::Event::TfNamed { tf } => {
                if let WEnum::Value(t) = tf {
                    builder.info.tf_named = Some(format_tf_name(t).to_string());
                }
            }
            wp_image_description_info_v1::Event::Luminances {
                min_lum,
                max_lum,
                reference_lum,
            } => {
                builder.info.luminances = Some((min_lum as f64 / 10_000.0, max_lum, reference_lum));
            }
            wp_image_description_info_v1::Event::TargetLuminance { min_lum, max_lum } => {
                builder.info.target_luminance = Some((min_lum as f64 / 10_000.0, max_lum));
            }
            _ => {}
        }
    }
}

/// Dedicated child `wl_subsurface` patch overlay managed via `wp_color_manager_v1` +
/// `wp_single_pixel_buffer_v1` + `wp_viewporter`.
///
/// Using a child `wl_subsurface` avoids any `wp_color_manager_v1::error::surface_exists` collision
/// with Mesa/Vulkan WSI (`VK_EXT_swapchain_colorspace`) on `eframe`'s main window surface, while
/// delivering true 32-bit UNORM per-channel stimulus directly into the compositor's color pipeline.
pub struct WaylandColorOverlay {
    conn: Connection,
    event_queue: EventQueue<OverlayState>,
    state: OverlayState,
    parent_surface: WlSurface,
    surface_feedback: WpColorManagementSurfaceFeedbackV1,
    patch_surface: WlSurface,
    patch_subsurface: WlSubsurface,
    patch_viewport: WpViewport,
    patch_cm_surface: WpColorManagementSurfaceV1,
    empty_input_region: WlRegion,
    current_opaque_region: Option<WlRegion>,
    current_buffer: Option<WlBuffer>,
    current_rgba: Option<[u32; 3]>,
    current_rect: Option<[i32; 4]>,
    active_tag_key: Option<PatchTagKey>,
    active_tag_label: String,
    preferred_desc: Option<(WpImageDescriptionV1, u64)>,
    preferred_info: Option<OutputColorInfo>,
    visible: bool,
    last_error: Option<String>,
}

impl WaylandColorOverlay {
    /// Attempt to attach a `wp_color_manager_v1` patch subsurface overlay to `eframe`'s Wayland
    /// window. Returns `Err(reason)` cleanly on non-Wayland sessions or compositors that do not
    /// advertise the required protocols, so Yutani can fall back seamlessly to its `egui` renderer.
    pub fn try_new(cc: &eframe::CreationContext<'_>) -> Result<Self, String> {
        let raw_display = cc
            .display_handle()
            .map_err(|e| format!("no display handle ({e})"))?
            .as_raw();
        let raw_window = cc
            .window_handle()
            .map_err(|e| format!("no window handle ({e})"))?
            .as_raw();

        let (display_ptr, surface_ptr) = match (raw_display, raw_window) {
            (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(w)) => {
                (d.display.as_ptr(), w.surface.as_ptr())
            }
            _ => return Err(String::from("not a Wayland window surface")),
        };

        // SAFETY: `eframe`/`winit` owns the live `libwayland-client` `wl_display` for the entire
        // lifetime of `YutaniApp`. `Backend::from_foreign_display` creates its own private
        // `wl_event_queue` and sets `owns_display = false`, so it never disconnects `winit`.
        let backend = unsafe { Backend::from_foreign_display(display_ptr as *mut _) };
        let conn = Connection::from_backend(backend);
        let mut event_queue: EventQueue<OverlayState> = conn.new_event_queue();
        let qh = event_queue.handle();
        let mut state = OverlayState::default();

        let wl_display = conn.display();
        let _registry = wl_display.get_registry(&qh, ());
        event_queue
            .roundtrip(&mut state)
            .map_err(|e| format!("Wayland registry roundtrip failed: {e}"))?;

        if state.color_manager.is_none() {
            return Err(String::from(
                "compositor does not advertise wp_color_manager_v1",
            ));
        }

        // Second roundtrip receives wp_color_manager_v1 capability events (`supported_*`, `done`).
        event_queue
            .roundtrip(&mut state)
            .map_err(|e| format!("wp_color_manager_v1 capability roundtrip failed: {e}"))?;

        if !state.caps.can_render_tagged_patches() {
            return Err(format!(
                "missing required Wayland helper protocol (spb={}, viewporter={}, subcompositor={})",
                state.caps.has_single_pixel_buffer,
                state.caps.has_viewporter,
                state.caps.has_subcompositor
            ));
        }

        // SAFETY: `surface_ptr` is the live `wl_surface` proxy owned by `winit`. Wrapping its
        // `ObjectId` does not touch its listener or event queue, and we never call `.destroy()` on
        // `parent_surface`.
        let parent_id = unsafe {
            ObjectId::from_ptr(WlSurface::interface(), surface_ptr as *mut c_void as *mut _)
        }
        .map_err(|e| format!("failed to wrap parent wl_surface: {e}"))?;
        let parent_surface = WlSurface::from_id(&conn, parent_id)
            .map_err(|e| format!("failed to construct parent WlSurface proxy: {e}"))?;

        let compositor = state
            .compositor
            .as_ref()
            .ok_or_else(|| String::from("missing wl_compositor"))?;
        let subcompositor = state
            .subcompositor
            .as_ref()
            .ok_or_else(|| String::from("missing wl_subcompositor"))?;
        let viewporter = state
            .viewporter
            .as_ref()
            .ok_or_else(|| String::from("missing wp_viewporter"))?;
        let color_manager = state
            .color_manager
            .as_ref()
            .ok_or_else(|| String::from("missing wp_color_manager_v1"))?;

        // Attach feedback to the parent window surface to track the current output's preferred
        // image description automatically across multi-monitor moves and KWin profile switches.
        let surface_feedback = color_manager.get_surface_feedback(&parent_surface, &qh, ());

        // Create our private child subsurface for the optical measurement patch.
        let patch_surface = compositor.create_surface(&qh, ());
        let empty_input_region = compositor.create_region(&qh, ());
        patch_surface.set_input_region(Some(&empty_input_region));

        let patch_subsurface =
            subcompositor.get_subsurface(&patch_surface, &parent_surface, &qh, ());
        patch_subsurface.set_desync();
        patch_subsurface.place_above(&parent_surface);

        let patch_viewport = viewporter.get_viewport(&patch_surface, &qh, ());
        let patch_cm_surface = color_manager.get_surface(&patch_surface, &qh, ());

        let mut overlay = Self {
            conn,
            event_queue,
            state,
            parent_surface,
            surface_feedback,
            patch_surface,
            patch_subsurface,
            patch_viewport,
            patch_cm_surface,
            empty_input_region,
            current_opaque_region: None,
            current_buffer: None,
            current_rgba: None,
            current_rect: None,
            active_tag_key: None,
            active_tag_label: String::new(),
            preferred_desc: None,
            preferred_info: None,
            visible: false,
            last_error: None,
        };

        overlay.refresh_preferred_description();
        let _ = overlay.conn.flush();
        tracing::info!(
            "Wayland CM initialized: {} // output={}",
            overlay.state.caps.summary_line(),
            overlay
                .preferred_info
                .as_ref()
                .map(|i| i.summary_line())
                .unwrap_or_else(|| String::from("unknown"))
        );

        Ok(overlay)
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn status_summary(&self) -> String {
        let out_str = self
            .preferred_info
            .as_ref()
            .map(|i| i.summary_line())
            .unwrap_or_else(|| String::from("pending output feedback"));
        format!("{} // Output: {out_str}", self.state.caps.summary_line())
    }

    /// Non-blocking poll for compositor events (e.g. `preferred_changed2` when moving monitors or
    /// changing ICC profiles in KWin).
    pub fn poll_events(&mut self) {
        if let Err(e) = self.event_queue.dispatch_pending(&mut self.state) {
            self.last_error = Some(format!("Wayland dispatch error: {e}"));
            return;
        }
        if self.state.preferred_dirty {
            self.state.preferred_dirty = false;
            self.refresh_preferred_description();
            // Invalidate cached pass-through tag so the next `show_patch` re-attaches the updated
            // output description.
            if matches!(self.active_tag_key, Some(PatchTagKey::OutputPassThrough { .. })) {
                self.active_tag_key = None;
            }
        }
    }

    /// Force-refresh the output's preferred `wp_image_description_v1` and inspect its metadata.
    pub fn refresh_preferred_description(&mut self) {
        let qh = self.event_queue.handle();
        let slot = self.state.alloc_slot();
        self.state.desc_statuses.insert(slot, ImageDescStatus::Pending);
        let desc = self.surface_feedback.get_preferred(&qh, ImageDescSlot(slot));

        if let Err(e) = self.event_queue.roundtrip(&mut self.state) {
            desc.destroy();
            self.state.desc_statuses.remove(&slot);
            self.last_error = Some(format!("get_preferred roundtrip failed: {e}"));
            return;
        }

        match self.state.desc_statuses.remove(&slot) {
            Some(ImageDescStatus::Ready { identity }) => {
                // Query detailed `wp_image_description_info_v1` for telemetry & diagnostics.
                let info_slot = self.state.alloc_slot();
                let mut initial_info = OutputColorInfo::default();
                initial_info.identity = identity;
                self.state.info_builders.insert(
                    info_slot,
                    InfoBuilder {
                        info: initial_info,
                        done: false,
                    },
                );
                let _info_obj = desc.get_information(&qh, InfoSlot(info_slot));
                let _ = self.event_queue.roundtrip(&mut self.state);
                if let Some(builder) = self.state.info_builders.remove(&info_slot) {
                    if builder.done {
                        self.preferred_info = Some(builder.info);
                    }
                }

                if let Some((old_desc, _)) = self.preferred_desc.take() {
                    old_desc.destroy();
                }
                self.preferred_desc = Some((desc, identity));
                self.last_error = None;
            }
            Some(ImageDescStatus::Failed { cause, msg }) => {
                desc.destroy();
                self.last_error = Some(format!("preferred image description failed ({cause}): {msg}"));
            }
            _ => {
                desc.destroy();
                self.last_error = Some(String::from("preferred image description did not become ready"));
            }
        }
    }

    /// Create a parametric `wp_image_description_v1` matching the user's selected verification
    /// target gamut + EOTF, respecting every compositor capability advertisement.
    fn create_parametric_target_desc(
        &mut self,
        gamut: ColorGamut,
        eotf: EotfConfig,
        target_nits: f64,
        is_oled: bool,
    ) -> Result<(WpImageDescriptionV1, String), String> {
        if !self.state.caps.supports_parametric {
            return Err(String::from("compositor does not advertise parametric feature"));
        }
        let color_manager = self
            .state
            .color_manager
            .as_ref()
            .ok_or_else(|| String::from("missing wp_color_manager_v1"))?
            .clone();

        // Validate all required capabilities BEFORE creating `wp_image_description_creator_params_v1`
        // (its only protocol destructor is `create`, so we never leak an uncreated creator object).
        enum PrimariesPlan {
            Named(Primaries, &'static str),
            Custom([i32; 8], &'static str),
        }
        enum TfPlan {
            Named(TransferFunction, String),
            Power(u32, String),
        }

        let primaries_plan = match gamut {
            ColorGamut::Rec709 => {
                if self.state.caps.supported_primaries.contains(&Primaries::Srgb) {
                    PrimariesPlan::Named(Primaries::Srgb, "Rec.709")
                } else if self.state.caps.supports_set_primaries {
                    PrimariesPlan::Custom(
                        [
                            640_000, 330_000, 300_000, 600_000, 150_000, 60_000, 312_700, 329_000,
                        ],
                        "Rec.709",
                    )
                } else {
                    return Err(String::from(
                        "compositor does not support Rec.709/sRGB primaries",
                    ));
                }
            }
            ColorGamut::DisplayP3 => {
                if self
                    .state
                    .caps
                    .supported_primaries
                    .contains(&Primaries::DisplayP3)
                {
                    PrimariesPlan::Named(Primaries::DisplayP3, "Display P3")
                } else if self.state.caps.supports_set_primaries {
                    PrimariesPlan::Custom(
                        [
                            680_000, 320_000, 265_000, 690_000, 150_000, 60_000, 312_700, 329_000,
                        ],
                        "Display P3",
                    )
                } else {
                    return Err(String::from(
                        "compositor does not support Display P3 primaries",
                    ));
                }
            }
            ColorGamut::Native => {
                return Err(String::from(
                    "Native gamut uses output pass-through rather than parametric target",
                ));
            }
        };

        let tf_plan = match eotf {
            EotfConfig::Bt1886 { gamma } => {
                if (gamma - 2.4).abs() < 0.01
                    && self
                        .state
                        .caps
                        .supported_tfs
                        .contains(&TransferFunction::Bt1886)
                {
                    TfPlan::Named(TransferFunction::Bt1886, String::from("BT.1886"))
                } else if self.state.caps.supports_set_tf_power && (1.0..=10.0).contains(&gamma) {
                    let eexp = (gamma * 10_000.0).round() as u32;
                    TfPlan::Power(eexp, format!("Power γ{gamma:.2}"))
                } else if self
                    .state
                    .caps
                    .supported_tfs
                    .contains(&TransferFunction::Bt1886)
                {
                    TfPlan::Named(TransferFunction::Bt1886, String::from("BT.1886"))
                } else {
                    return Err(String::from("compositor lacks BT.1886 / tf_power support"));
                }
            }
            EotfConfig::PurePower { gamma } => {
                if self.state.caps.supports_set_tf_power && (1.0..=10.0).contains(&gamma) {
                    let eexp = (gamma * 10_000.0).round() as u32;
                    TfPlan::Power(eexp, format!("Power γ{gamma:.2}"))
                } else if (gamma - 2.2).abs() < 0.05
                    && self
                        .state
                        .caps
                        .supported_tfs
                        .contains(&TransferFunction::Gamma22)
                {
                    TfPlan::Named(TransferFunction::Gamma22, String::from("Gamma 2.2"))
                } else if (gamma - 2.8).abs() < 0.05
                    && self
                        .state
                        .caps
                        .supported_tfs
                        .contains(&TransferFunction::Gamma28)
                {
                    TfPlan::Named(TransferFunction::Gamma28, String::from("Gamma 2.8"))
                } else {
                    return Err(format!(
                        "compositor lacks set_tf_power for Pure Power γ{gamma:.2}"
                    ));
                }
            }
            EotfConfig::Srgb => {
                if self
                    .state
                    .caps
                    .supported_tfs
                    .contains(&TransferFunction::CompoundPower24)
                {
                    TfPlan::Named(
                        TransferFunction::CompoundPower24,
                        String::from("sRGB-Piecewise"),
                    )
                } else if self
                    .state
                    .caps
                    .supported_tfs
                    .contains(&TransferFunction::Srgb)
                {
                    TfPlan::Named(TransferFunction::Srgb, String::from("sRGB"))
                } else if self
                    .state
                    .caps
                    .supported_tfs
                    .contains(&TransferFunction::Gamma22)
                {
                    TfPlan::Named(TransferFunction::Gamma22, String::from("Gamma 2.2"))
                } else {
                    return Err(String::from(
                        "compositor lacks sRGB transfer function support",
                    ));
                }
            }
        };

        let qh = self.event_queue.handle();
        let creator = color_manager.create_parametric_creator(&qh, ());

        let gamut_label = match primaries_plan {
            PrimariesPlan::Named(p, lbl) => {
                creator.set_primaries_named(p);
                lbl
            }
            PrimariesPlan::Custom(xy, lbl) => {
                creator.set_primaries(xy[0], xy[1], xy[2], xy[3], xy[4], xy[5], xy[6], xy[7]);
                lbl
            }
        };

        let tf_label = match tf_plan {
            TfPlan::Named(tf, lbl) => {
                creator.set_tf_named(tf);
                lbl
            }
            TfPlan::Power(eexp, lbl) => {
                creator.set_tf_power(eexp);
                lbl
            }
        };

        // 3. Optionally refine primary color volume luminances when supported (strictly respecting
        //    max_lum > min_lum and reference_lum > min_lum).
        if self.state.caps.supports_set_luminances {
            let ref_nits = target_nits.round().clamp(10.0, 1000.0) as u32;
            let min_lum_x10000 = if is_oled {
                0
            } else if matches!(eotf, EotfConfig::Bt1886 { .. }) {
                100 // 0.01 cd/m² BT.2035 default
            } else {
                0
            };
            creator.set_luminances(min_lum_x10000, ref_nits, ref_nits);
        }

        let slot = self.state.alloc_slot();
        self.state.desc_statuses.insert(slot, ImageDescStatus::Pending);
        let desc = creator.create(&qh, ImageDescSlot(slot));

        if let Err(e) = self.event_queue.roundtrip(&mut self.state) {
            desc.destroy();
            self.state.desc_statuses.remove(&slot);
            return Err(format!("parametric creator roundtrip failed: {e}"));
        }

        match self.state.desc_statuses.remove(&slot) {
            Some(ImageDescStatus::Ready { .. }) => {
                Ok((desc, format!("WP-CM PARAMETRIC [{gamut_label} / {tf_label}] (32-BIT)")))
            }
            Some(ImageDescStatus::Failed { cause, msg }) => {
                desc.destroy();
                Err(format!(
                    "parametric image description rejected ({cause}): {msg}"
                ))
            }
            _ => {
                desc.destroy();
                Err(String::from("parametric image description did not become ready"))
            }
        }
    }

    /// Ensure the patch subsurface has the requested `wp_image_description_v1` applied.
    fn ensure_image_description(&mut self, tag: PatchTagSpec) -> bool {
        if self.preferred_desc.is_none() {
            self.refresh_preferred_description();
        }
        let pref_id = self.preferred_desc.as_ref().map(|(_, id)| *id).unwrap_or(0);
        let desired_key = PatchTagKey::from_spec(tag, pref_id);
        if self.active_tag_key == Some(desired_key) {
            return true;
        }

        match tag {
            PatchTagSpec::OutputPassThrough => {
                if let Some((ref pref_desc, _)) = self.preferred_desc {
                    // Perceptual is mandatory on every compositor; when src_desc == output_desc
                    // the color pipeline is a natural 1:1 pass-through.
                    self.patch_cm_surface
                        .set_image_description(pref_desc, RenderIntent::Perceptual);
                    self.active_tag_key = Some(desired_key);
                    self.active_tag_label =
                        String::from("WP-CM OUTPUT PASS-THROUGH (32-BIT)");
                    self.last_error = None;
                    true
                } else {
                    self.last_error = Some(String::from(
                        "no preferred output image description available for pass-through",
                    ));
                    false
                }
            }
            PatchTagSpec::TargetParametric {
                gamut,
                eotf,
                target_nits,
                is_oled,
            } => match self.create_parametric_target_desc(gamut, eotf, target_nits, is_oled) {
                Ok((desc, label)) => {
                    let intent = self.state.caps.preferred_intent_for_verify();
                    self.patch_cm_surface.set_image_description(&desc, intent);
                    // Per spec: set_image_description has copy semantics, so destroying `desc`
                    // immediately after the request is valid and keeps server resources clean.
                    desc.destroy();
                    self.active_tag_key = Some(desired_key);
                    self.active_tag_label = label;
                    self.last_error = None;
                    true
                }
                Err(err) => {
                    tracing::warn!(
                        "Parametric wp_image_description_v1 failed ({err}); falling back to output pass-through"
                    );
                    self.last_error = Some(err);
                    // Graceful fallback to output pass-through so verification still runs cleanly.
                    if let Some((ref pref_desc, id)) = self.preferred_desc {
                        self.patch_cm_surface
                            .set_image_description(pref_desc, RenderIntent::Perceptual);
                        self.active_tag_key = Some(PatchTagKey::OutputPassThrough {
                            preferred_identity: id,
                        });
                        self.active_tag_label =
                            String::from("WP-CM OUTPUT PASS-THROUGH FALLBACK (32-BIT)");
                        true
                    } else {
                        false
                    }
                }
            },
        }
    }

    /// Show or update the 32-bit color-managed patch subsurface at logical coordinates
    /// `[x, y, width, height]` with exact normalized stimulus `exact_rgb` (`[0.0..=1.0]`).
    ///
    /// Returns `Some(pipeline_label)` if the Wayland CM subsurface is actively displaying the
    /// patch, or `None` if an error prevented attaching a valid image description/buffer.
    pub fn show_patch(
        &mut self,
        rect_logical: [i32; 4],
        exact_rgb: [f64; 3],
        tag: PatchTagSpec,
    ) -> Option<String> {
        self.poll_events();

        let [x, y, w, h] = rect_logical;
        if w <= 0 || h <= 0 {
            self.hide_patch();
            return None;
        }

        if !self.ensure_image_description(tag) {
            self.hide_patch();
            return None;
        }

        let target_rgb = [
            f64_to_u32_unorm(exact_rgb[0]),
            f64_to_u32_unorm(exact_rgb[1]),
            f64_to_u32_unorm(exact_rgb[2]),
        ];

        let rect_changed = self.current_rect != Some(rect_logical);
        let color_changed = self.current_rgba != Some(target_rgb);
        let need_commit = !self.visible || rect_changed || color_changed;

        if !need_commit {
            return Some(self.active_tag_label.clone());
        }

        let qh = self.event_queue.handle();

        if rect_changed || !self.visible {
            self.patch_subsurface.place_above(&self.parent_surface);
            self.patch_subsurface.set_position(x, y);
            self.patch_viewport.set_destination(w, h);

            if let Some(ref compositor) = self.state.compositor {
                let opaque = compositor.create_region(&qh, ());
                opaque.add(0, 0, w, h);
                self.patch_surface.set_opaque_region(Some(&opaque));
                if let Some(old_region) = self.current_opaque_region.replace(opaque) {
                    old_region.destroy();
                }
            }
            self.current_rect = Some(rect_logical);
        }

        if color_changed || self.current_buffer.is_none() {
            let Some(ref spb) = self.state.single_pixel_mgr else {
                self.hide_patch();
                return None;
            };
            let buf = spb.create_u32_rgba_buffer(
                target_rgb[0],
                target_rgb[1],
                target_rgb[2],
                u32::MAX,
                &qh,
                (),
            );
            self.patch_surface.attach(Some(&buf), 0, 0);
            self.patch_surface.damage_buffer(0, 0, 1, 1);
            if let Some(old_buf) = self.current_buffer.replace(buf) {
                old_buf.destroy();
            }
            self.current_rgba = Some(target_rgb);
        }

        self.patch_surface.commit();
        self.visible = true;
        let _ = self.conn.flush();

        Some(self.active_tag_label.clone())
    }

    /// Unmap the measurement patch subsurface cleanly (e.g., when returning to Dashboard/Report or
    /// switching to Legacy egui mode).
    pub fn hide_patch(&mut self) {
        if !self.visible {
            return;
        }
        self.patch_surface.attach(None, 0, 0);
        self.patch_surface.commit();
        if let Some(old_buf) = self.current_buffer.take() {
            old_buf.destroy();
        }
        self.current_rgba = None;
        self.current_rect = None;
        self.visible = false;
        let _ = self.conn.flush();
    }
}

impl Drop for WaylandColorOverlay {
    fn drop(&mut self) {
        self.hide_patch();
        if let Some((desc, _)) = self.preferred_desc.take() {
            desc.destroy();
        }
        if let Some(region) = self.current_opaque_region.take() {
            region.destroy();
        }
        self.patch_cm_surface.destroy();
        self.surface_feedback.destroy();
        self.patch_viewport.destroy();
        self.patch_subsurface.destroy();
        self.patch_surface.destroy();
        self.empty_input_region.destroy();
        if let Some(spb) = self.state.single_pixel_mgr.take() {
            spb.destroy();
        }
        if let Some(vp) = self.state.viewporter.take() {
            vp.destroy();
        }
        if let Some(cm) = self.state.color_manager.take() {
            cm.destroy();
        }
        let _ = self.conn.flush();
    }
}

// ---------------------------------------------------------------------------
// Standalone Wayland CM Output Probe (usable from CLI `yutani displays` & debug logs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ProbedWaylandOutputCm {
    pub output_name: String,
    pub output_description: String,
    pub color_info: Option<OutputColorInfo>,
}

#[derive(Debug, Clone)]
pub struct WaylandCmProbeReport {
    pub capabilities: WaylandCmCapabilities,
    pub outputs: Vec<ProbedWaylandOutputCm>,
}

struct ProbeState {
    color_manager: Option<WpColorManagerV1>,
    caps: WaylandCmCapabilities,
    outputs: Vec<(WlOutput, String, String)>,
    cm_outputs: Vec<(usize, WpColorManagementOutputV1)>,
    desc_statuses: HashMap<u64, ImageDescStatus>,
    info_builders: HashMap<u64, InfoBuilder>,
    next_slot: u64,
}

impl Default for ProbeState {
    fn default() -> Self {
        Self {
            color_manager: None,
            caps: WaylandCmCapabilities::default(),
            outputs: Vec::new(),
            cm_outputs: Vec::new(),
            desc_statuses: HashMap::new(),
            info_builders: HashMap::new(),
            next_slot: 1,
        }
    }
}

impl Dispatch<WlRegistry, ()> for ProbeState {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_subcompositor" => state.caps.has_subcompositor = true,
                "wp_viewporter" => state.caps.has_viewporter = true,
                "wp_single_pixel_buffer_manager_v1" => state.caps.has_single_pixel_buffer = true,
                "wp_color_manager_v1" if state.color_manager.is_none() => {
                    let v = version.min(2);
                    state.color_manager =
                        Some(registry.bind::<WpColorManagerV1, _, _>(name, v, qh, ()));
                    state.caps.protocol_version = v;
                }
                "wl_output" => {
                    let idx = state.outputs.len();
                    let out = registry.bind::<WlOutput, _, _>(name, version.min(4), qh, idx);
                    state.outputs.push((out, format!("output-{idx}"), String::new()));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlOutput, usize> for ProbeState {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(entry) = state.outputs.get_mut(*idx) {
            match event {
                wl_output::Event::Name { name } => entry.1 = name,
                wl_output::Event::Description { description } => entry.2 = description,
                _ => {}
            }
        }
    }
}

impl Dispatch<WpColorManagerV1, ()> for ProbeState {
    fn event(
        state: &mut Self,
        _: &WpColorManagerV1,
        event: wp_color_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wp_color_manager_v1::Event::SupportedIntent { render_intent } => {
                if let WEnum::Value(intent) = render_intent {
                    if !state.caps.supported_intents.contains(&intent) {
                        state.caps.supported_intents.push(intent);
                    }
                }
            }
            wp_color_manager_v1::Event::SupportedFeature { feature } => {
                if let WEnum::Value(feat) = feature {
                    match feat {
                        Feature::Parametric => state.caps.supports_parametric = true,
                        Feature::IccV2V4 => state.caps.supports_icc_v2_v4 = true,
                        Feature::SetPrimaries => state.caps.supports_set_primaries = true,
                        Feature::SetTfPower => state.caps.supports_set_tf_power = true,
                        Feature::SetLuminances => state.caps.supports_set_luminances = true,
                        _ => {}
                    }
                }
            }
            wp_color_manager_v1::Event::SupportedTfNamed { tf } => {
                if let WEnum::Value(t) = tf {
                    if !state.caps.supported_tfs.contains(&t) {
                        state.caps.supported_tfs.push(t);
                    }
                }
            }
            wp_color_manager_v1::Event::SupportedPrimariesNamed { primaries } => {
                if let WEnum::Value(p) = primaries {
                    if !state.caps.supported_primaries.contains(&p) {
                        state.caps.supported_primaries.push(p);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementOutputV1, ()> for ProbeState {
    fn event(
        _: &mut Self,
        _: &WpColorManagementOutputV1,
        _: wp_color_management_output_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpImageDescriptionV1, ImageDescSlot> for ProbeState {
    fn event(
        state: &mut Self,
        _: &WpImageDescriptionV1,
        event: wp_image_description_v1::Event,
        slot: &ImageDescSlot,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let status = match event {
            wp_image_description_v1::Event::Ready { identity } => ImageDescStatus::Ready {
                identity: identity as u64,
            },
            wp_image_description_v1::Event::Ready2 {
                identity_hi,
                identity_lo,
            } => ImageDescStatus::Ready {
                identity: ((identity_hi as u64) << 32) | (identity_lo as u64),
            },
            wp_image_description_v1::Event::Failed { cause, msg } => ImageDescStatus::Failed {
                cause: format!("{cause:?}"),
                msg,
            },
            _ => return,
        };
        state.desc_statuses.insert(slot.0, status);
    }
}

impl Dispatch<WpImageDescriptionInfoV1, InfoSlot> for ProbeState {
    fn event(
        state: &mut Self,
        _: &WpImageDescriptionInfoV1,
        event: wp_image_description_info_v1::Event,
        slot: &InfoSlot,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(builder) = state.info_builders.get_mut(&slot.0) else {
            return;
        };
        match event {
            wp_image_description_info_v1::Event::Done => builder.done = true,
            wp_image_description_info_v1::Event::IccFile { icc: _fd, icc_size } => {
                builder.info.is_icc = true;
                builder.info.icc_size = Some(icc_size);
            }
            wp_image_description_info_v1::Event::Primaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                w_x,
                w_y,
            } => {
                builder.info.primaries_xy = Some([
                    (r_x as f64 / 1_000_000.0, r_y as f64 / 1_000_000.0),
                    (g_x as f64 / 1_000_000.0, g_y as f64 / 1_000_000.0),
                    (b_x as f64 / 1_000_000.0, b_y as f64 / 1_000_000.0),
                    (w_x as f64 / 1_000_000.0, w_y as f64 / 1_000_000.0),
                ]);
            }
            wp_image_description_info_v1::Event::PrimariesNamed { primaries } => {
                if let WEnum::Value(p) = primaries {
                    builder.info.primaries_named = Some(format_primaries_name(p).to_string());
                }
            }
            wp_image_description_info_v1::Event::TfPower { eexp } => {
                builder.info.tf_power = Some(eexp as f64 / 10_000.0);
            }
            wp_image_description_info_v1::Event::TfNamed { tf } => {
                if let WEnum::Value(t) = tf {
                    builder.info.tf_named = Some(format_tf_name(t).to_string());
                }
            }
            wp_image_description_info_v1::Event::Luminances {
                min_lum,
                max_lum,
                reference_lum,
            } => {
                builder.info.luminances = Some((min_lum as f64 / 10_000.0, max_lum, reference_lum));
            }
            wp_image_description_info_v1::Event::TargetLuminance { min_lum, max_lum } => {
                builder.info.target_luminance = Some((min_lum as f64 / 10_000.0, max_lum));
            }
            _ => {}
        }
    }
}

/// Open a short-lived Wayland client connection to probe `wp_color_manager_v1` capabilities and
/// every connected `wl_output`'s active `wp_image_description_v1`.
pub fn probe_wayland_cm_outputs() -> Result<WaylandCmProbeReport, String> {
    let conn = Connection::connect_to_env()
        .map_err(|e| format!("unable to connect to Wayland display: {e}"))?;
    let mut eq: EventQueue<ProbeState> = conn.new_event_queue();
    let qh = eq.handle();
    let mut state = ProbeState::default();

    let _registry = conn.display().get_registry(&qh, ());
    eq.roundtrip(&mut state)
        .map_err(|e| format!("Wayland registry roundtrip failed: {e}"))?;

    if state.color_manager.is_none() {
        return Err(String::from("compositor does not advertise wp_color_manager_v1"));
    }

    // Receive `wl_output` metadata and `wp_color_manager_v1` capabilities.
    eq.roundtrip(&mut state)
        .map_err(|e| format!("Wayland capability roundtrip failed: {e}"))?;

    let cm = state.color_manager.as_ref().unwrap().clone();
    let mut pending_descs: Vec<(usize, u64, WpImageDescriptionV1)> = Vec::new();
    for idx in 0..state.outputs.len() {
        let cm_out = cm.get_output(&state.outputs[idx].0, &qh, ());
        let slot = state.next_slot;
        state.next_slot += 1;
        state.desc_statuses.insert(slot, ImageDescStatus::Pending);
        let desc = cm_out.get_image_description(&qh, ImageDescSlot(slot));
        state.cm_outputs.push((idx, cm_out));
        pending_descs.push((idx, slot, desc));
    }

    let _ = eq.roundtrip(&mut state);

    let mut pending_infos: Vec<(usize, u64, WpImageDescriptionV1)> = Vec::new();
    for (idx, slot, desc) in pending_descs {
        if let Some(ImageDescStatus::Ready { identity }) = state.desc_statuses.remove(&slot) {
            let info_slot = state.next_slot;
            state.next_slot += 1;
            let mut info = OutputColorInfo::default();
            info.identity = identity;
            state.info_builders.insert(
                info_slot,
                InfoBuilder {
                    info,
                    done: false,
                },
            );
            let _info_obj = desc.get_information(&qh, InfoSlot(info_slot));
            pending_infos.push((idx, info_slot, desc));
        } else {
            desc.destroy();
        }
    }

    if !pending_infos.is_empty() {
        let _ = eq.roundtrip(&mut state);
    }

    let mut info_by_idx: HashMap<usize, OutputColorInfo> = HashMap::new();
    for (idx, info_slot, desc) in pending_infos {
        if let Some(b) = state.info_builders.remove(&info_slot) {
            if b.done {
                info_by_idx.insert(idx, b.info);
            }
        }
        desc.destroy();
    }

    let outputs = state
        .outputs
        .iter()
        .enumerate()
        .map(|(idx, (_, name, desc))| ProbedWaylandOutputCm {
            output_name: name.clone(),
            output_description: desc.clone(),
            color_info: info_by_idx.remove(&idx),
        })
        .collect();

    for (_, cm_out) in state.cm_outputs.drain(..) {
        cm_out.destroy();
    }
    cm.destroy();
    let _ = conn.flush();

    Ok(WaylandCmProbeReport {
        capabilities: state.caps,
        outputs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn u32_unorm_conversion_preserves_endpoints_and_midpoint() {
        assert_eq!(f64_to_u32_unorm(-0.1), 0);
        assert_eq!(f64_to_u32_unorm(0.0), 0);
        assert_eq!(f64_to_u32_unorm(1.0), u32::MAX);
        assert_eq!(f64_to_u32_unorm(1.2), u32::MAX);
        assert_eq!(f64_to_u32_unorm(f64::NAN), 0);
        let mid = f64_to_u32_unorm(0.5);
        assert!((mid as i64 - (u32::MAX as i64 / 2)).abs() <= 1);
    }

    #[test]
    fn auto_tag_resolution_matches_pekka_design_and_avoids_kwin_double_gamma() {
        let eotf = EotfConfig::Bt1886 { gamma: 2.4 };
        // Calibration always uses output pass-through
        assert_eq!(
            WaylandVerifyTagMode::Auto.resolve_patch_tag(
                false,
                IccTrcMode::StrictTargetEotf,
                ColorGamut::Rec709,
                eotf,
                100.0,
                true,
            ),
            Some(PatchTagSpec::OutputPassThrough)
        );
        // Verification with StrictTargetEotf uses parametric target tag
        assert_eq!(
            WaylandVerifyTagMode::Auto.resolve_patch_tag(
                true,
                IccTrcMode::StrictTargetEotf,
                ColorGamut::Rec709,
                eotf,
                100.0,
                true,
            ),
            Some(PatchTagSpec::TargetParametric {
                gamut: ColorGamut::Rec709,
                eotf,
                target_nits: 100.0,
                is_oled: true,
            })
        );
        // Verification with KwinDirectSrgb uses output pass-through to avoid sRGB->BT.1886 double-gamma
        assert_eq!(
            WaylandVerifyTagMode::Auto.resolve_patch_tag(
                true,
                IccTrcMode::KwinDirectSrgb,
                ColorGamut::Rec709,
                eotf,
                100.0,
                true,
            ),
            Some(PatchTagSpec::OutputPassThrough)
        );
        // Force TargetParametric overrides KwinDirectSrgb during verification
        assert_eq!(
            WaylandVerifyTagMode::TargetParametric.resolve_patch_tag(
                true,
                IccTrcMode::KwinDirectSrgb,
                ColorGamut::DisplayP3,
                eotf,
                100.0,
                false,
            ),
            Some(PatchTagSpec::TargetParametric {
                gamut: ColorGamut::DisplayP3,
                eotf,
                target_nits: 100.0,
                is_oled: false,
            })
        );
        // Legacy mode disables the Wayland CM overlay
        assert_eq!(
            WaylandVerifyTagMode::LegacyEgui.resolve_patch_tag(
                true,
                IccTrcMode::StrictTargetEotf,
                ColorGamut::Rec709,
                eotf,
                100.0,
                true,
            ),
            None
        );
    }
}
