//! Penumbra GPU image executor with explicit request selection.
mod bond_probe;
mod bonded_support;
mod caustic_receiver;
mod closed_mesh;
#[doc(hidden)]
pub use bond_probe::{BondProbe, probe_bonded_native_hits};
#[doc(hidden)]
pub use bonded_support::{BondHit, BondedSupport, certify_bonded_support};
mod optical_components;
/// Explicit renderer-side sequence recovery adapter; not automatically
/// enabled for ordinary still renders or the current animation exporter.
#[doc(hidden)]
pub mod recovery_sequence;
mod retained_separation;
pub use closed_mesh::{OpticalShellAudit, audit_optical_shell};
mod automatic;
mod batch_timing;
mod core;
mod film;
mod geometry_admission;
mod sample_batch;
pub use automatic::{automatic_host, automatic_host_layout_diagnostics, desktop_optics_host, final_host, final_host_on_adapter, strict_automatic_host};
mod hdr_environment;
mod light_tree;
mod shadow_catcher;
mod surface_emission;
#[doc(hidden)]
pub use automatic::light_tree_qualification_host;
pub use film::{FilmPlan, LinearScanlineSession, desktop_tiled_final_host, render_linear_scanlines, tiled_final_host};
mod preview_capture;
mod prism;
mod textured;
use core::{Device, Light, Run, Studio, Triangle, V3, cross, dot, sub, vec4};
#[doc(hidden)]
pub use core::{LayoutCache, LayoutStats, ScanlineAtlasStats, ScanlineGeometryStats};
#[doc(hidden)]
pub use preview_capture::{MatchedMattePreview, MatchedTemporalMattePair, capture_matched_matte_preview, capture_temporal_matte_pair};
use solidcraft_geom::{MeshGeom, UnitVec3};
use solidcraft_kernel_api::Vec3;
use solidcraft_render::{
    Availability, ExecutorDescriptor, ExecutorId, ProductScene, RenderFeature, RenderFormat, RenderLimits, RenderMode, RenderOperation,
    RenderProfile, ScratchLayout,
    job::{
        Admission, CancelToken, ErrorCode, ImageExecutor, ImageHost, ImageRequest, ImageWork, ImageWorkPreview, Integrator, JobError, JobOptions,
        Phase, PngTask, Progress, Result, TaskPoll, linear_exr::ExrTask, presentation::Presentation,
    },
};
use solidcraft_viewport::surface::{OpaqueSurface, srgb8_to_linear};
use std::collections::BTreeMap;
use std::sync::Arc;

const LIMITS: RenderLimits = RenderLimits { max_dimension: 1024, max_pixels: 524_288, max_scratch_bytes: 256 << 20 };
const LIMIT_TRIANGLES: u64 = 150_000;
const ATLAS_BENCHMARK_TRIANGLES: u64 = 32_768;
const BENCHMARK_MAX_PIXELS: u64 = 131_072;
const BENCHMARK_MAX_SAMPLES: u32 = 48;
const BENCHMARK_MAX_DEPTH: u32 = 12;
const COMBINED_BENCHMARK_TRIANGLES: u64 = 400_000;
const EXTENDED_AUTHORED_TRIANGLES: u64 = 550_000;
pub const LARGE_GEOMETRY_BENCHMARK_TRIANGLES: u64 = 750_000;
const LARGE_GEOMETRY_BENCHMARK_BYTES: u64 = 768 << 20;
pub use solidcraft_render::EXPERIMENTAL_WAVEFRONT_V2_ID as EXECUTOR_ID;

fn invalid(m: impl Into<String>) -> JobError {
    JobError::new(ErrorCode::InvalidRequest, m)
}
fn scene_error(m: impl Into<String>) -> JobError {
    JobError::new(ErrorCode::InvalidScene, m)
}
fn device_error(e: impl std::fmt::Display) -> JobError {
    JobError::new(ErrorCode::HostUnavailable, e.to_string())
}

fn core_setup_error(error: Box<dyn std::error::Error + Send + Sync>) -> JobError {
    if let Some(job) = error.downcast_ref::<JobError>()
        && job.code == ErrorCode::Cancelled
    {
        return job.clone();
    }
    // Geometry packing can fail before creating any GPU resources.
    // The failed reservation gives no estimate of the available memory.
    if error.is::<std::collections::TryReserveError>() {
        return JobError::new(ErrorCode::AllocationFailed, "Penumbra could not reserve host memory for render setup");
    }
    if matches!(error.downcast_ref::<wgpu::Error>(), Some(wgpu::Error::OutOfMemory { .. })) {
        return JobError::new(ErrorCode::AllocationFailed, "Penumbra GPU could not allocate render resources");
    }
    device_error(error)
}

/// Explicit, native opt-in. The application does not call this constructor yet.
pub fn host() -> Result<ImageHost> {
    Ok(host_layout_diagnostics(true)?.0)
}

/// Experimental direct-light proposal only, not registered with the application.
#[doc(hidden)]
pub fn importance_lights_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_importance_lights().map_err(device_error)?);
    let layout = Arc::new(LayoutCache::default());
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::Standard, brush: Vec::new(), layout: Some((layout, true)) }))
}

/// Isolated native benchmark input, not a document or render request option.
/// The existing 4-light shared CAD schema remains untouched.
#[doc(hidden)]
pub fn studio_panels_benchmark_host(panels: Vec<solidcraft_render::job::AreaLight>, weighted: bool) -> Result<ImageHost> {
    experimental_panel_host(panels, weighted, false, false)
}

/// Isolated opaque-scene proposal test, with a visibility hint for the dominant panel.
#[doc(hidden)]
pub fn studio_occlusion_benchmark_host(panels: Vec<solidcraft_render::job::AreaLight>) -> Result<ImageHost> {
    experimental_panel_host(panels, true, true, false)
}

/// Native comparison with the same finite-light tree used by ordinary Penumbra jobs.
#[doc(hidden)]
pub fn studio_light_tree_benchmark_host(panels: Vec<solidcraft_render::job::AreaLight>) -> Result<ImageHost> {
    experimental_panel_host(panels, false, false, true)
}

fn experimental_panel_host(
    panels: Vec<solidcraft_render::job::AreaLight>,
    weighted: bool,
    occlusion_hint: bool,
    light_tree: bool,
) -> Result<ImageHost> {
    if panels.is_empty() || panels.len() > core::LIGHT_CAP {
        return Err(invalid("studio benchmark requires 1..16 rectangular panels"));
    }
    for panel in &panels {
        panel.validate()?;
    }
    let gpu = Arc::new(Device::open_panel_benchmark(panels.into_boxed_slice(), weighted, occlusion_hint, light_tree).map_err(device_error)?);
    let layout = Arc::new(LayoutCache::default());
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::Standard, brush: Vec::new(), layout: Some((layout, true)) }))
}

/// Native acceptance/test constructor. Diagnostic telemetry does not affect output.
#[doc(hidden)]
pub fn host_layout_diagnostics(reuse: bool) -> Result<(ImageHost, Arc<LayoutCache>)> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    log::info!("experimental Render v2 adapter {} ({:?})", gpu.info.name, gpu.info.backend);
    let layout = Arc::new(LayoutCache::default());
    let host = ImageHost::with_executor(Arc::new(Executor {
        gpu,
        caustic: None,
        workload: Workload::Standard,
        brush: Vec::new(),
        layout: Some((layout.clone(), reuse)),
    }))?;
    Ok((host, layout))
}

/// Explicit large-geometry qualification host. The ordinary UI and default
/// renderer do not register or select it; images above the small triangle
/// limit retain a deliberately bounded workload while geometry is qualified.
#[doc(hidden)]
pub fn large_geometry_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::LargeGeometry, brush: Vec::new(), layout: None }))
}

/// Explicit benchmark for many authored opaque textures. This replaces a
/// host only in the fixture session, not in the application or ordinary tests.
#[doc(hidden)]
pub fn large_atlas_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::LargeAtlas, brush: Vec::new(), layout: None }))
}

/// Isolated simultaneous geometry and atlas qualification. The regular
/// Wavefront host and both single-axis fixture constructors keep their
/// previous ceilings and refusals. No application registers this host.
#[doc(hidden)]
pub fn combined_geometry_atlas_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    if !gpu.supports_texture_storage() {
        return Err(invalid("Penumbra combined benchmark requires seven compute storage buffers"));
    }
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::Combined, brush: Vec::new(), layout: None }))
}

/// Qualification only: native planar maps at authored Opus scale. The
/// old combined benchmark and the ordinary renderer keep their limits.
#[doc(hidden)]
pub fn extended_authored_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    if !gpu.supports_texture_storage() {
        return Err(invalid("Penumbra extended authored benchmark requires seven compute storage buffers"));
    }
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::ExtendedAuthored, brush: Vec::new(), layout: None }))
}

/// Single large polished shell qualification only; not registered by the app.
#[doc(hidden)]
pub fn large_polished_glass_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::LargePolishedGlass, brush: Vec::new(), layout: None }))
}

/// Authored-scale qualification only: a single large, polished and
/// independently certified mesh with an isolated lighting rig.
#[doc(hidden)]
pub fn authored_large_glass_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::AuthoredLargeOpticalMesh, brush: Vec::new(), layout: None }))
}

/// One closed polished shell at a bounded wider placement; qualification only.
#[doc(hidden)]
pub fn extended_optical_placement_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::ExtendedOpticalPlacement, brush: Vec::new(), layout: None }))
}

/// Combined closed-mesh qualification only. No application registration,
/// nested media, or finite-light straight-shadow approximation.
#[doc(hidden)]
pub fn combined_optical_placement_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::CombinedOpticalPlacement, brush: Vec::new(), layout: None }))
}

/// Native reference lane for an ideal black aligned closed solid and glass box.
#[doc(hidden)]
pub fn absorbing_contact_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::AbsorbingContact, brush: Vec::new(), layout: None }))
}

/// Native control for a passive ideal mirror with known RGB power reflectance.
#[doc(hidden)]
pub fn reflecting_contact_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::ReflectingContact, brush: Vec::new(), layout: None }))
}

/// Control conductor with explicit synthetic RGB n/k, not a catalog finish.
#[doc(hidden)]
pub fn conducting_contact_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::ConductingContact, brush: Vec::new(), layout: None }))
}

/// Explicit material for the experimental, certified inset-bond executor.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RoughBondConductor {
    // All values are finite and positive; bitwise storage retains exact
    // provided Float32 values and lets the workload remain Eq.
    eta: [u32; 3],
    extinction: [u32; 3],
    alpha: u32,
}

impl RoughBondConductor {
    /// Absolute complex index n+i*k per channel, and GGX alpha (not
    /// perceptual roughness). This is not a conversion from an air RGB F0.
    pub fn new(eta: [f32; 3], extinction: [f32; 3], alpha: f32) -> Result<Self> {
        if !eta.iter().all(|v| (0.01..=12.0).contains(v)) || !extinction.iter().all(|v| (0.01..=20.0).contains(v)) || !(0.01..=1.0).contains(&alpha) {
            return Err(invalid("Penumbra rough bond needs explicit finite n in [0.01, 12], k in [0.01, 20], and GGX alpha in [0.01, 1]"));
        }
        Ok(Self { eta: eta.map(f32::to_bits), extinction: extinction.map(f32::to_bits), alpha: alpha.to_bits() })
    }

    fn gpu_planes(self) -> [[f32; 4]; 2] {
        let [n0, n1, n2] = self.eta.map(f32::from_bits);
        let [k0, k1, k2] = self.extinction.map(f32::from_bits);
        [[n0, n1, n2, f32::from_bits(self.alpha)], [k0, k1, k2, 0.]]
    }
}

#[doc(hidden)]
pub fn rough_bonded_contact_benchmark_host(material: RoughBondConductor) -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor {
        gpu,
        caustic: None,
        workload: Workload::RoughBondedContact(material),
        brush: Vec::new(),
        layout: None,
    }))
}

/// Native single-pass light transmission through one certified planar slab.
#[doc(hidden)]
pub fn finite_slab_transmission_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::FiniteSlabTransmission, brush: Vec::new(), layout: None }))
}

/// Native crossing of two exact aligned boxes; no arbitrary mesh admission.
#[doc(hidden)]
pub fn crossing_absorber_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::CrossingAbsorber, brush: Vec::new(), layout: None }))
}

#[doc(hidden)]
pub fn crossing_reflector_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::CrossingReflector, brush: Vec::new(), layout: None }))
}

#[doc(hidden)]
pub fn crossing_conductor_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::CrossingConductor, brush: Vec::new(), layout: None }))
}

/// One certified closed mesh carrying polished C/d/F band dispersion.
#[doc(hidden)]
pub fn dispersive_closed_mesh_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::DispersiveClosedMesh, brush: Vec::new(), layout: None }))
}

/// One certified closed mesh carrying a rough nondispersive boundary.
#[doc(hidden)]
pub fn rough_closed_mesh_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::RoughClosedMesh, brush: Vec::new(), layout: None }))
}

/// Two strictly disjoint closed polished shells; native qualification only.
#[doc(hidden)]
pub fn disjoint_polished_glass_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::DisjointPolishedGlass, brush: Vec::new(), layout: None }))
}

/// Qualification only: a bounded array of independently certified bodies.
/// The application does not register this host. Never admits nested media.
/// Overlapping body bounds only proceed after retained-coordinate clearance
/// and exterior-only component checks for closed meshes.
#[doc(hidden)]
pub fn many_polished_optics_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::ManyPolishedOptics, brush: Vec::new(), layout: None }))
}

/// Straight-shadow compatibility experiment for closed, polished meshes and
/// a hard directional light only. Not refracted light transport.
#[doc(hidden)]
pub fn straight_shadow_compatibility_benchmark_host() -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::CompatibilityShadows, brush: Vec::new(), layout: None }))
}

/// Authored-scale qualification only: bounded opaque maps and one or two
/// proven disjoint polished closed shells in the same native image job.
#[doc(hidden)]
pub fn mixed_authored_glass_benchmark_host() -> Result<ImageHost> {
    authored_glass_benchmark_host(Workload::MixedAuthoredGlass)
}

/// Higher sample budget only, with the same bounded geometry, film, and materials.
#[doc(hidden)]
pub fn mixed_authored_glass_quality_benchmark_host() -> Result<ImageHost> {
    authored_glass_benchmark_host(Workload::MixedAuthoredQuality)
}

fn authored_glass_benchmark_host(workload: Workload) -> Result<ImageHost> {
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    if !gpu.supports_texture_storage() {
        return Err(invalid("Penumbra mixed authored benchmark requires seven compute storage buffers"));
    }
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload, brush: Vec::new(), layout: None }))
}

/// Separate, exact-fixture host; do not register this in the application.
/// The experimental executor must still be explicitly requested per render.
#[doc(hidden)]
pub fn caustic_fixture_host(flux_watts: Vec<f32>) -> Result<ImageHost> {
    let caustic = Some(caustic_receiver::Fixture::new(flux_watts)?);
    let gpu = Arc::new(Device::open_optical_fixture().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic, workload: Workload::Standard, brush: Vec::new(), layout: None }))
}

/// Same exact Opus rotor reference receiver in its original CAD coordinates.
/// The independent flux pass owns the only illumination and the scene must
/// not add a camera-traced direct light for the same beam.
#[doc(hidden)]
pub fn opus_rotor_flux_receiver_host(flux_watts: Vec<f32>) -> Result<ImageHost> {
    let caustic = Some(caustic_receiver::Fixture::opus_rotor(flux_watts)?);
    let gpu = Arc::new(Device::open_optical_fixture().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic, workload: Workload::Standard, brush: Vec::new(), layout: None }))
}

/// Internal fixture only: combine the calibrated authored rotor and screen.
#[doc(hidden)]
pub fn opus_rotor_paired_flux_host(flux_watts: Vec<f32>) -> Result<ImageHost> {
    opus_rotor_motion_flux_host(flux_watts, 12)
}

/// Internal fixture: the motion step binds geometry and illumination together.
#[doc(hidden)]
pub fn opus_rotor_motion_flux_host(flux_watts: Vec<f32>, step: u32) -> Result<ImageHost> {
    let caustic = Some(caustic_receiver::Fixture::opus_paired(flux_watts, step)?);
    let gpu = Arc::new(Device::open_optical_fixture().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic, workload: Workload::Standard, brush: Vec::new(), layout: None }))
}

/// Internal fixture: a time-varying directional beam at authored Opus pose 12.
#[doc(hidden)]
pub fn opus_rotor_light_flux_host(flux_watts: Vec<f32>, yaw_deg: i8) -> Result<ImageHost> {
    let caustic = Some(caustic_receiver::Fixture::opus_moving_light(flux_watts, yaw_deg)?);
    let gpu = Arc::new(Device::open_optical_fixture().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic, workload: Workload::Standard, brush: Vec::new(), layout: None }))
}

/// Internal fixture: a synchronized authored rotor pose and bounded directional beam.
#[doc(hidden)]
pub fn opus_combined_flux_host(flux_watts: Vec<f32>, step: u32, yaw_deg: i8) -> Result<ImageHost> {
    let caustic = Some(caustic_receiver::Fixture::opus_combined_motion(flux_watts, step, yaw_deg)?);
    let gpu = Arc::new(Device::open_optical_fixture().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic, workload: Workload::Standard, brush: Vec::new(), layout: None }))
}

/// Internal static-budget pilot using an independently measured, fixed sample map.
#[doc(hidden)]
pub fn opus_combined_adaptive_host(flux_watts: Vec<f32>, step: u32, yaw: i8, budget: Vec<u8>) -> Result<ImageHost> {
    let caustic = Some(caustic_receiver::Fixture::opus_adaptive(flux_watts, step, yaw, budget)?);
    let gpu = Arc::new(Device::open_optical_fixture().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic, workload: Workload::Standard, brush: Vec::new(), layout: None }))
}

/// Explicit capture for the experimental, pinhole matte pilot, not automatic
/// denoising. The returned pixels are tied to the supplied immutable snapshot
/// and camera. Do not mix with a separate beauty request or geometry revision.
#[doc(hidden)]
pub fn capture_matte_guides(
    scene: &ProductScene,
    request: &ImageRequest,
    o: JobOptions,
    cancel: &CancelToken,
) -> Result<Vec<solidcraft_render::denoise_guard::GuidePixel>> {
    cancel.check()?;
    check_request(request, o)?;
    // <=256 Ki pixels and <=75K triangles conservatively bound the separate
    // resident guide buffers, exact keys, output and packed BVH below 96 MiB.
    let pixels = u64::from(request.width) * u64::from(request.height);
    if pixels > 262_144 || scene.meshes.len() > 4096 || o.lens.is_some() || request.textures.is_some() || scene.has_transmission() {
        return Err(invalid("guide pilot requires a bounded pinhole matte scene"));
    }
    let mut triangles = 0usize;
    for mesh in &scene.meshes {
        triangles = triangles.saturating_add(mesh.mesh.triangle_count());
        // Equal RGB need not mean equal PBR closure; exclude it until the
        // guide carries capture-local material identities independently.
        if mesh.surface.is_some() || mesh.faces.iter().any(|f| f.surface.is_some()) {
            return Err(invalid("guide pilot does not admit PBR material overrides"));
        }
    }
    if !(1..=75_000).contains(&triangles) {
        return Err(invalid("guide pilot requires 1..75000 triangles"));
    }
    let (studio, d, rgb) = lighting(o, request.camera.target)?;
    let params = camera(request, o, &studio, d, rgb, &[])?;
    let geometry = lower_scene(scene, request.camera.target, triangles, o.metal_energy_compensation, &mut [], cancel)?;
    cancel.check()?;
    let gpu = Device::open().map_err(device_error)?;
    let out = gpu.capture_guide(&params, geometry, pixels as u32).map_err(core_setup_error)?;
    cancel.check()?;
    Ok(out)
}

/// Choose exactly one qualification profile. A constructor does not enable
/// the geometry and atlas relaxations through unrelated flags.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Workload {
    Standard,
    LargeGeometry,
    TiledFinal,
    LargeAtlas,
    Combined,
    ExtendedAuthored,
    LargePolishedGlass,
    DispersiveClosedMesh,
    RoughClosedMesh,
    DisjointPolishedGlass,
    ManyPolishedOptics,
    AuthoredLargeOpticalMesh,
    ExtendedOpticalPlacement,
    CombinedOpticalPlacement,
    AbsorbingContact,
    ReflectingContact,
    ConductingContact,
    RoughBondedContact(RoughBondConductor),
    CrossingAbsorber,
    CrossingConductor,
    CrossingReflector,
    FiniteSlabTransmission,
    CompatibilityShadows,
    MixedAuthoredGlass,
    MixedAuthoredQuality,
}

impl Workload {
    fn qualified_geometry_limit(self) -> Option<u64> {
        Some(match self {
            Self::Standard => LIMIT_TRIANGLES,
            Self::ManyPolishedOptics => 8192,
            Self::FiniteSlabTransmission => 14,
            Self::AbsorbingContact
            | Self::ReflectingContact
            | Self::ConductingContact
            | Self::RoughBondedContact(_)
            | Self::CrossingAbsorber
            | Self::CrossingReflector
            | Self::CrossingConductor => 24,
            Self::CombinedOpticalPlacement => 208_000,
            Self::AuthoredLargeOpticalMesh | Self::ExtendedOpticalPlacement => (closed_mesh::AUDIT_MAX_FACES + 512) as u64,
            Self::LargeGeometry => LARGE_GEOMETRY_BENCHMARK_TRIANGLES,
            Self::TiledFinal => return None,
            Self::LargeAtlas => ATLAS_BENCHMARK_TRIANGLES,
            Self::Combined => COMBINED_BENCHMARK_TRIANGLES,
            Self::ExtendedAuthored | Self::MixedAuthoredGlass | Self::MixedAuthoredQuality => EXTENDED_AUTHORED_TRIANGLES,
            Self::LargePolishedGlass
            | Self::DisjointPolishedGlass
            | Self::CompatibilityShadows
            | Self::DispersiveClosedMesh
            | Self::RoughClosedMesh => 8192,
        })
    }

    fn larger_budget(self) -> bool {
        matches!(
            self,
            Self::LargeGeometry
                | Self::TiledFinal
                | Self::Combined
                | Self::CombinedOpticalPlacement
                | Self::ExtendedAuthored
                | Self::MixedAuthoredGlass
                | Self::MixedAuthoredQuality
        )
    }

    fn large_atlas(self) -> bool {
        matches!(self, Self::LargeAtlas | Self::Combined | Self::ExtendedAuthored | Self::MixedAuthoredGlass | Self::MixedAuthoredQuality)
    }

    fn atlas(self) -> textured::AtlasPolicy {
        match self {
            Self::ExtendedAuthored | Self::MixedAuthoredGlass | Self::MixedAuthoredQuality => textured::AtlasPolicy::ExtendedAuthored,
            Self::LargeAtlas | Self::Combined => textured::AtlasPolicy::Benchmark,
            Self::Standard
            | Self::ManyPolishedOptics
            | Self::AuthoredLargeOpticalMesh
            | Self::ExtendedOpticalPlacement
            | Self::CombinedOpticalPlacement
            | Self::AbsorbingContact
            | Self::ReflectingContact
            | Self::ConductingContact
            | Self::RoughBondedContact(_)
            | Self::CrossingAbsorber
            | Self::CrossingReflector
            | Self::CrossingConductor
            | Self::FiniteSlabTransmission
            | Self::LargeGeometry
            | Self::TiledFinal
            | Self::LargePolishedGlass
            | Self::DisjointPolishedGlass
            | Self::CompatibilityShadows
            | Self::DispersiveClosedMesh
            | Self::RoughClosedMesh => textured::AtlasPolicy::Standard,
        }
    }

    fn atlas_for(self, maps: &solidcraft_render::job::textures::RuntimeTextures) -> textured::AtlasPolicy {
        if self == Self::TiledFinal || (self == Self::Standard && maps.filtering()) {
            textured::tiled_atlas_policy(maps)
        } else {
            self.atlas()
        }
    }

    fn enlarged_meshes(self) -> bool {
        matches!(
            self,
            Self::LargePolishedGlass | Self::DisjointPolishedGlass | Self::CompatibilityShadows | Self::DispersiveClosedMesh | Self::RoughClosedMesh
        )
    }

    fn wide_glass(self) -> bool {
        self.enlarged_meshes() || self.mixed_authored()
    }

    fn ideal_contact(self) -> bool {
        matches!(
            self,
            Self::AbsorbingContact
                | Self::ReflectingContact
                | Self::ConductingContact
                | Self::RoughBondedContact(_)
                | Self::CrossingAbsorber
                | Self::CrossingReflector
                | Self::CrossingConductor
        )
    }

    fn ideal_crossing(self) -> bool {
        matches!(self, Self::CrossingAbsorber | Self::CrossingReflector | Self::CrossingConductor)
    }

    fn ideal_contact_mode(self) -> u8 {
        match self {
            Self::AbsorbingContact | Self::CrossingAbsorber => 1,
            Self::ReflectingContact | Self::CrossingReflector => 2,
            Self::ConductingContact | Self::CrossingConductor => 3,
            Self::RoughBondedContact(_) => 4,
            _ => 0,
        }
    }

    fn exact_mesh_separation(self) -> bool {
        matches!(self, Self::ManyPolishedOptics | Self::CombinedOpticalPlacement | Self::TiledFinal)
    }

    fn disjoint_meshes(self) -> bool {
        matches!(
            self,
            Self::DisjointPolishedGlass
                | Self::ManyPolishedOptics
                | Self::CombinedOpticalPlacement
                | Self::CompatibilityShadows
                | Self::MixedAuthoredGlass
                | Self::MixedAuthoredQuality
                | Self::TiledFinal
        )
    }

    fn recover_opaque_triangle(self) -> bool {
        matches!(self, Self::ExtendedAuthored | Self::MixedAuthoredGlass | Self::MixedAuthoredQuality | Self::TiledFinal)
    }

    fn mixed_authored(self) -> bool {
        matches!(self, Self::MixedAuthoredGlass | Self::MixedAuthoredQuality)
    }

    fn benchmark_samples(self) -> u32 {
        if self == Self::MixedAuthoredQuality { 192 } else { BENCHMARK_MAX_SAMPLES }
    }

    fn opaque_only(self) -> bool {
        self.large_atlas() && !self.mixed_authored()
    }

    fn maps_allowed(self) -> bool {
        !matches!(
            self,
            Self::LargeGeometry
                | Self::LargePolishedGlass
                | Self::DisjointPolishedGlass
                | Self::CompatibilityShadows
                | Self::DispersiveClosedMesh
                | Self::RoughClosedMesh
        )
    }
}

/// Experimental support for an authored, opaque, uncoated pure metal.
/// A saved planar binding's U axis can feed this through exact CAD target
/// resolution. No direction is inferred from names or colour textures.
#[doc(hidden)]
pub struct BrushedAppearance {
    index: usize,
    name: String,
    axis: [f32; 3],
    across_alpha: f32,
    turn_center: Option<[f64; 3]>,
}
impl BrushedAppearance {
    pub fn new(index: usize, name: String, world_axis: [f64; 3], across_roughness: f64) -> Result<Self> {
        if name.is_empty() || name.len() > 256 || world_axis.iter().any(|x| !x.is_finite()) || !(0.045..=1.0).contains(&across_roughness) {
            return Err(invalid("Penumbra brushed metal requires a finite axis and bounded cross-grain roughness"));
        }
        let n = world_axis.iter().map(|x| x * x).sum::<f64>().sqrt();
        if !n.is_finite() || !(1e-9..=1e9).contains(&n) {
            return Err(invalid("Penumbra brush direction has zero or unbounded length"));
        }
        let axis = world_axis.map(|a| (a / n) as f32);
        Ok(Self { index, name, axis, across_alpha: across_roughness.powi(2) as f32, turn_center: None })
    }
    /// Explicit local-to-world center and outward normal of a single planar
    /// lathe cap. No vertex normal or UV-space direction is guessed.
    pub fn turned(index: usize, name: String, center: [f64; 3], normal: [f64; 3], across_roughness: f64) -> Result<Self> {
        if center.iter().any(|x| !x.is_finite() || x.abs() > 1e8) {
            return Err(invalid("Penumbra turned center must be finite and bounded"));
        }
        let mut b = Self::new(index, name, normal, across_roughness)?;
        b.turn_center = Some(center);
        Ok(b)
    }
    fn turned_cap(&self, center: V3) -> cad_geom::mesh_qualification::PlanarCap {
        use cad_geom::mesh_qualification::{PlanarCap, PlanarCapTolerance};
        PlanarCap::new(
            center,
            self.axis,
            PlanarCapTolerance { min_double_area: 1e-10, min_alignment: 0.99999, plane_distance: 2e-5, edge_slack: 1e-5 },
        )
    }

    fn validate_turned_cap(&self, coupon: &solidcraft_render::ProductMesh, center: [f64; 3], origin: Vec3) -> Result<()> {
        use cad_geom::mesh_qualification::PlanarCapError;
        let c = bounded(Vec3::new(center[0], center[1], center[2]) - origin)?;
        self.turned_cap(c)
            .certify_indexed_face(coupon.mesh.triangle_indices(), &coupon.mesh.tri_face, 16384, |id| {
                bounded(*coupon.mesh.positions.get(id as usize).ok_or_else(|| scene_error("invalid cap vertex"))? - origin)
            })
            .map(|_| ())
            .map_err(|error| match error {
                PlanarCapError::InvalidFaceLabels => scene_error("Penumbra turned cap needs complete bounded CAD face identity"),
                PlanarCapError::Vertex(error) => error,
                PlanarCapError::AmbiguousFace => scene_error("Penumbra turned center must address one unambiguous cap"),
                PlanarCapError::CenterOutside => scene_error("Penumbra turned center must lie in the authored planar cap"),
                PlanarCapError::NonCapTriangle(i) => scene_error(format!("Penumbra turned cap face also owns non-cap triangle {i}")),
            })
    }

    fn validate(&self, s: &ProductScene, r: &ImageRequest, o: JobOptions) -> Result<()> {
        let coupon = s
            .meshes
            .get(self.index)
            .filter(|m| m.name == self.name)
            .ok_or_else(|| scene_error("Penumbra brush target is stale or no longer exact"))?;
        if s.meshes.iter().filter(|m| m.name == self.name).count() != 1 {
            return Err(scene_error("Penumbra brush target is ambiguous"));
        }
        if o.metal_energy_compensation || s.has_transmission() {
            return Err(invalid("Penumbra anisotropic metallic finishes do not yet combine energy compensation or optics"));
        }
        if let Some(binding) = r.textures.as_ref().and_then(|maps| maps.bindings().iter().find(|m| m.body_index == self.index)) {
            if self.turn_center.is_some()
                || binding.normal.is_none()
                || binding.base_color.is_some()
                || binding.roughness.is_some()
                || binding.metallic.is_some()
            {
                return Err(invalid("Penumbra machined textures require a normal-only map on a linear brushed body"));
            }
            binding.frame.validate()?;
            let u = binding.frame.u;
            let len = u.iter().map(|x| x * x).sum::<f64>().sqrt();
            let along = u.into_iter().zip(self.axis).map(|(x, y)| x * f64::from(y)).sum::<f64>() / len;
            if along < 0.999999 {
                return Err(invalid("Penumbra normal map U must match the positive authored brush axis"));
            }
        }
        if coupon.opacity != 1.
            || !coupon.faces.is_empty()
            || coupon.surface.is_none_or(|m| {
                m.metallic() != 1.
                    || m.clear_coat().is_some()
                    || m.has_flakes()
                    || m.metal_energy_compensation()
                    || !(0.045..=1.0).contains(&m.roughness())
            })
        {
            return Err(scene_error("Penumbra brush requires uncoated pure metal without per-face overrides"));
        }
        if let Some(center) = self.turn_center {
            self.validate_turned_cap(coupon, center, r.camera.target)?;
        }
        Ok(())
    }
    fn lower(&self, geometry: &mut [Triangle], origin: Vec3) -> Result<()> {
        let occ = u32::try_from(self.index + 1).map_err(|_| scene_error("brush target exceeds occurrence range"))?;
        let center = self.turn_center.map(|c| bounded(Vec3::new(c[0], c[1], c[2]) - origin)).transpose()?;
        let mut matched = false;
        for t in geometry.iter_mut().filter(|t| t.occurrence == occ) {
            if let Some(c) = center {
                if !self.turned_cap(c).contains_oriented_triangle(t.vertices) {
                    continue;
                }
                matched = true;
                if self.across_alpha != t.ggx_alpha {
                    t.brush = [c[0], c[1], c[2], -self.across_alpha];
                }
            } else {
                matched = true;
                if self.across_alpha != t.ggx_alpha {
                    let [a, b, c] = self.axis;
                    t.brush = [a, b, c, self.across_alpha];
                }
            }
        }
        if !matched {
            return Err(scene_error("no triangles belong to the exact brush target"));
        }
        Ok(())
    }
}

/// Bounded brushed-conductor qualification. The existing renderer remains
/// unchanged unless this experimental host receives an explicit intent.
#[doc(hidden)]
pub fn brushed_metal_host(brush: BrushedAppearance) -> Result<ImageHost> {
    brushed_metal_batch_host(vec![brush])
}

/// At most sixteen distinct reviewed opaque bodies. No implicit scene-wide
/// defaults, precedence order, or double application from copied targets.
#[doc(hidden)]
pub fn brushed_metal_batch_host(items: Vec<BrushedAppearance>) -> Result<ImageHost> {
    if items.is_empty() || items.len() > 16 {
        return Err(invalid("Penumbra brush batch requires 1..16 distinct body targets"));
    }
    let mut ids = std::collections::BTreeSet::new();
    let mut names = std::collections::BTreeSet::new();
    for x in &items {
        if !ids.insert(x.index) || !names.insert(&x.name) {
            return Err(invalid("Penumbra brush batch contains a duplicate occurrence"));
        }
    }
    let gpu = Arc::new(Device::open().map_err(device_error)?);
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::Standard, brush: items, layout: None }))
}

/// One exact opaque conductor finish assignment in a mixed image job.
#[derive(Clone, Debug)]
pub enum MachinedFinish {
    Linear { direction: [f64; 3], across_roughness: f64 },
    Concentric { center: [f64; 3], outward_normal: [f64; 3], across_roughness: f64 },
}

#[doc(hidden)]
pub fn machined_metal_host(items: Vec<(usize, String, MachinedFinish)>) -> Result<ImageHost> {
    machined_metal_host_on(items, false)
}

#[doc(hidden)]
pub fn machined_normal_host(items: Vec<(usize, String, MachinedFinish)>) -> Result<ImageHost> {
    machined_metal_host_on(items, true)
}

fn machined_metal_host_on(items: Vec<(usize, String, MachinedFinish)>, mapped: bool) -> Result<ImageHost> {
    if items.is_empty() || items.len() > 16 {
        return Err(invalid("Penumbra machining batch requires 1..16 distinct body targets"));
    }
    let assignments = items
        .into_iter()
        .map(|(i, n, f)| match f {
            MachinedFinish::Linear { direction, across_roughness } => BrushedAppearance::new(i, n, direction, across_roughness),
            MachinedFinish::Concentric { center, outward_normal, across_roughness } => {
                BrushedAppearance::turned(i, n, center, outward_normal, across_roughness)
            }
        })
        .collect::<Result<Vec<_>>>()?;
    if !mapped {
        return brushed_metal_batch_host(assignments);
    }
    let mut ids = std::collections::BTreeSet::new();
    let mut names = std::collections::BTreeSet::new();
    if assignments.iter().any(|b| !ids.insert(b.index) || !names.insert(&b.name)) {
        return Err(invalid("Penumbra machining batch contains a duplicate occurrence"));
    }
    let gpu = Arc::new(Device::open_normal().map_err(device_error)?);
    if !gpu.supports_texture_storage() {
        return Err(invalid("Penumbra machined normal maps require seven compute storage buffers"));
    }
    ImageHost::with_executor(Arc::new(Executor { gpu, caustic: None, workload: Workload::Standard, brush: assignments, layout: None }))
}

struct Executor {
    gpu: Arc<Device>,
    caustic: Option<caustic_receiver::Fixture>,
    workload: Workload,
    layout: Option<(Arc<LayoutCache>, bool)>,
    brush: Vec<BrushedAppearance>,
}

fn glass_has_straight_shadow(scene: &ProductScene) -> bool {
    scene.meshes.iter().any(|b| {
        b.transmission.is_some_and(|t| t.shadow_transmission()) || b.faces.iter().any(|f| f.transmission.is_some_and(|t| t.shadow_transmission()))
    })
}
fn check_request(request: &ImageRequest, o: JobOptions) -> Result<()> {
    o.validate()?;
    if request.width == 0
        || request.height == 0
        || u64::from(request.width) > LIMITS.max_dimension
        || u64::from(request.height) > LIMITS.max_dimension
        || u64::from(request.width) * u64::from(request.height) > LIMITS.max_pixels
    {
        return Err(JobError::new(
            ErrorCode::LimitExceeded,
            format!("Penumbra film {}×{} exceeds the per-pass limit of 1024 per side or 524288 pixels", request.width, request.height),
        ));
    }
    if o.samples > 512 {
        return Err(JobError::new(ErrorCode::LimitExceeded, format!("Penumbra requested {} samples per pixel, maximum 512", o.samples)));
    }
    if request.integrator != Integrator::Raster
        || request.raytrace.as_ref().is_some_and(|rt| !rt.surface_emissions_only())
        || request.studio_weights.is_some()
        || o.caustics.is_some()
        || o.nested_media
        || o.volume.is_some()
        || o.adaptive.is_some()
        || o.transmission_samples != 1
        || !o.finishing.is_identity()
        || o.backdrop.is_some()
        || o.denoise
        || o.clamp_indirect.is_some()
        || o.denoise_diagnostics
        || o.denoise_settings != Default::default()
        || o.supersampling != 1
    {
        return Err(invalid("experimental Render v2 does not support this request's legacy, HDR, optical or post-processing options"));
    }
    if !request.camera.is_valid() {
        return Err(invalid("experimental Render v2 requires a finite camera"));
    }
    if let Some(lens) = o.lens {
        lens.validate_camera(&request.camera)?;
        if lens.aperture_radius_mm > 100.0 || lens.focus_distance_mm > 10000.0 {
            return Err(invalid("experimental Render v2 lens exceeds its bounded scene scale"));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Finish {
    color: V3,
    ggx_alpha: f32,
    dielectric_f0: f32,
    clear_coat: [f32; 3], // weight, GGX alpha, neutral dielectric F0
}
fn is_opaque_dielectric(surface: OpaqueSurface) -> bool {
    surface.metallic() == 0.0
        && (1.01..=2.0).contains(&surface.dielectric_ior())
        && (0.045..=1.0).contains(&surface.roughness())
        && !surface.has_flakes()
        && !surface.metal_energy_compensation()
}
fn appearance(name: &str, color: [u8; 3], opacity: f64, surface: Option<OpaqueSurface>, transmission: bool) -> Result<Finish> {
    if opacity != 1.0 || transmission {
        return Err(scene_error(format!("{name}: experimental Render v2 requires opaque appearances; transmission is not yet available")));
    }
    if let Some(surface) = surface {
        let dielectric = is_opaque_dielectric(surface);
        let conductor = surface.metallic() == 1.0 && (0.045..=1.0).contains(&surface.roughness());
        let index_matched = surface.metallic() == 0.0 && surface.dielectric_ior() == 1.0;
        let coat = surface.clear_coat().filter(|coat| coat.weight() > 0.0 && coat.ior() != 1.0);
        if coat.is_some_and(|coat| !(dielectric || conductor) || !(1.01..=2.0).contains(&coat.ior())) {
            return Err(scene_error(format!(
                "{name}: Penumbra clear coat requires an isotropic opaque dielectric or pure conductor and coat IOR 1.01..2"
            )));
        }
        if surface.has_flakes() || surface.metal_energy_compensation() || !(conductor || index_matched || dielectric) {
            return Err(scene_error(format!(
                "{name}: experimental Render v2 accepts uncoated pure metal, diffuse or opaque dielectric IOR 1.01..2, not a mixture or flakes"
            )));
        }
        let c = surface.base_color();
        let eta = surface.dielectric_ior();
        return Ok(Finish {
            color: [c.x as f32, c.y as f32, c.z as f32],
            ggx_alpha: if conductor || dielectric { surface.roughness().powi(2) as f32 } else { 0.0 },
            dielectric_f0: if dielectric { ((eta - 1.0) / (eta + 1.0)).powi(2) as f32 } else { 0.0 },
            clear_coat: coat.map_or([0.0; 3], |layer| {
                let t = (layer.ior() - 1.0) / (layer.ior() + 1.0);
                [layer.weight() as f32, layer.roughness().powi(2) as f32, (t * t) as f32]
            }),
        });
    }
    Ok(Finish { color: color.map(|c| srgb8_to_linear(c) as f32), ggx_alpha: 0.0, dielectric_f0: 0.0, clear_coat: [0.0; 3] })
}

// Render recovery is confined to the desktop automatic host. Qualification
// hosts still reject unsupported transport and malformed geometry.
fn recover_appearance(name: &str, color: [u8; 3], opacity: f64, surface: Option<OpaqueSurface>, transmission: bool, recover: bool) -> Result<Finish> {
    match appearance(name, color, opacity, surface, transmission) {
        Ok(finish) => Ok(finish),
        Err(error) if recover && error.code == ErrorCode::InvalidScene => {
            log::warn!("Penumbra recovered appearance on {name}: {}", error.message);
            // Do not turn a rejected glass volume into an opaque black volume
            // merely because the dielectric uses a black BSDF base.
            let surface = if transmission { None } else { surface };
            if let Ok(finish) = appearance(name, color, 1.0, surface, false) {
                return Ok(finish);
            }
            // Keep a supported glossy closure instead of making every
            // unsupported finish matte. This is a material approximation,
            // not a claim that arbitrary mixtures are physically identical.
            if let Some(surface) = surface
                && let Ok(simplified) = OpaqueSurface::new(
                    surface.base_color(),
                    if surface.metallic() >= 0.5 { 1.0 } else { 0.0 },
                    surface.roughness().clamp(0.045, 1.0),
                    surface.dielectric_ior().clamp(1.0, 2.0),
                )
                && let Ok(finish) = appearance(name, color, 1.0, Some(simplified), false)
            {
                return Ok(finish);
            }
            let mut finish = appearance(name, color, 1.0, None, false)?;
            if let Some(surface) = surface {
                let rgb = vec(surface.base_color());
                if rgb.iter().all(|v| v.is_finite() && *v >= 0.0) {
                    finish.color = rgb;
                }
            }
            Ok(finish)
        }
        Err(error) => Err(error),
    }
}

fn recovery_sheet(transmission: Option<solidcraft_render::transmission::Transmission>, surface: Option<OpaqueSurface>) -> Option<[f32; 4]> {
    let transmission = transmission?;
    // Unknown closed-shell thickness is not guessed from a possibly corrupt
    // AABB. Use an explicitly documented 1 mm nominal optical depth per
    // interface; respect authored thin-wall thickness when present.
    let thickness = transmission.thin_wall_thickness_mm().unwrap_or(1.0);
    let tau = vec(transmission.extinction() * thickness);
    let ior = surface.map_or(1.5, |s| s.dielectric_ior()).clamp(1.0, 3.0) as f32;
    Some([tau[0], tau[1], tau[2], -ior])
}

fn vec(v: Vec3) -> V3 {
    [v.x as f32, v.y as f32, v.z as f32]
}
const SCENE_MAX_CENTERED_MM: f64 = 10_000.0;

fn bounded(v: Vec3) -> Result<V3> {
    if [v.x, v.y, v.z].into_iter().any(|a| !a.is_finite() || a.abs() > SCENE_MAX_CENTERED_MM) {
        return Err(scene_error("experimental Render v2 geometry exceeds its 10000 mm camera-relative extent"));
    }
    Ok(vec(v))
}
/// Deliberately narrow geometry contract: one outward axis-aligned, 12-triangle cuboid.
/// Corner codes weld CAD's duplicated face-corner vertices exactly in GPU space.
fn certify_glass_box(vertices: &[[V3; 3]], eye: V3, expected_lo: V3, expected_hi: V3, extent: f32) -> Result<()> {
    let bad_box = || scene_error("experimental smooth glass requires one outward axis-aligned 12-triangle box with camera outside");
    if vertices.len() != 12 {
        return Err(bad_box());
    }
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for v in vertices.iter().flatten() {
        for k in 0..3 {
            lo[k] = lo[k].min(v[k]);
            hi[k] = hi[k].max(v[k]);
        }
    }
    if (0..3).any(|k| hi[k] - lo[k] < 0.25 || hi[k] - lo[k] > 512.0 || lo[k] < -extent || hi[k] > extent)
        || !(0..3).any(|k| eye[k] < lo[k] - 0.01 || eye[k] > hi[k] + 0.01)
    {
        return Err(bad_box());
    }
    if lo != expected_lo || hi != expected_hi {
        return Err(bad_box());
    }
    let mut faces = [0u8; 6];
    let mut edges = [[(0u8, 0u8); 8]; 8];
    let corner = |v: V3| {
        let mut i = 0usize;
        for k in 0..3 {
            if v[k] == hi[k] {
                i |= 1 << k;
            } else if v[k] != lo[k] {
                return Err(bad_box());
            }
        }
        Ok(i)
    };
    for &[a, b, c] in vertices {
        let ids = [corner(a)?, corner(b)?, corner(c)?];
        let axis = (0..3).find(|&k| a[k] == b[k] && a[k] == c[k]).ok_or_else(bad_box)?;
        let n = cross(sub(b, a), sub(c, a));
        let high = a[axis] == hi[axis];
        if if high { n[axis] <= 0.0 } else { n[axis] >= 0.0 } {
            return Err(bad_box());
        }
        faces[axis * 2 + usize::from(high)] += 1;
        for (u, v) in [(ids[0], ids[1]), (ids[1], ids[2]), (ids[2], ids[0])] {
            let e = &mut edges[u.min(v)][u.max(v)];
            if u < v {
                e.0 += 1;
            } else {
                e.1 += 1;
            }
        }
    }
    if faces != [2; 6] || edges.iter().flatten().any(|e| !matches!(*e, (0, 0) | (1, 1))) {
        return Err(bad_box());
    }
    Ok(())
}
#[derive(Clone, Copy)]
struct OpticalVolume {
    body: usize,
    attenuation_ior: [f32; 4],
    eye: V3,
    indices: V3,
    alpha: f32,
    lo: V3,
    hi: V3,
    prism_planes: Option<[[f32; 4]; 5]>,
    ideal_opaque_box: Option<[V3; 2]>,
    ideal_contact_mode: u8,
    rough_bond_material: Option<RoughBondConductor>,
    crossing_opaque_occurrence: Option<u32>,
    mesh: bool,
    certified_mesh_parent: Option<usize>,
    straight_shadow: bool,
    finite_slab: bool,
    subsurface: [f32; 2],
    authored_large: bool,
    extended_placement: bool,
    tiled_placement: bool,
}
// Keep in lockstep with the WGSL uniform array and six reserved hit IDs per slot.
const NORMAL_OPTICAL_VOLUME_CAP: usize = 4;
const LEGACY_OPTICAL_ARRAY_CAP: usize = 32;
const OPTICAL_VOLUME_CAP: usize = 50;
// Each slot gets six IDs in the analytic-hit range, below the emitter and miss IDs.
const _: () = assert!(OPTICAL_VOLUME_CAP <= 64 && 0xffff_fe00_u32 + 6 * OPTICAL_VOLUME_CAP as u32 <= 0xffff_fff0_u32);
fn scene_uses_subsurface(scene: &ProductScene) -> bool {
    let active =
        |transmission: Option<solidcraft_render::transmission::Transmission>| transmission.and_then(|m| m.subsurface()).is_some_and(|s| s.active());
    scene.meshes.iter().any(|b| active(b.transmission) || b.faces.iter().any(|f| active(f.transmission)))
}
fn optical_volumes(scene: &ProductScene, request: &ImageRequest, o: JobOptions, workload: Workload) -> Result<Vec<OpticalVolume>> {
    if !scene.has_transmission() {
        return Ok(Vec::new());
    }
    let capacity = if workload == Workload::TiledFinal {
        OPTICAL_VOLUME_CAP
    } else if workload.exact_mesh_separation() {
        LEGACY_OPTICAL_ARRAY_CAP
    } else {
        NORMAL_OPTICAL_VOLUME_CAP
    };
    let candidates: Vec<_> =
        scene.meshes.iter().enumerate().filter(|(_, b)| b.transmission.is_some()).map(|(index, _)| index).take(capacity + 1).collect();
    if candidates.is_empty() || scene.meshes.iter().any(|b| b.transmission.is_none() && b.faces.iter().any(|f| f.transmission.is_some())) {
        return Err(scene_error("Penumbra glass requires whole-body optics"));
    }
    if candidates.len() > capacity {
        return Err(scene_error(match capacity {
            NORMAL_OPTICAL_VOLUME_CAP => "Penumbra admits at most four certified optical bodies",
            LEGACY_OPTICAL_ARRAY_CAP => "Penumbra optical-array fixture admits at most 32 certified optical bodies",
            _ => "Penumbra tiled final admits at most 50 certified optical bodies",
        }));
    }
    let volumes = candidates.into_iter().map(|index| optical_volume(scene, index, request, o, workload, false)).collect::<Result<Vec<_>>>()?;
    if !workload.disjoint_meshes() && volumes.len() != 1 && volumes.iter().any(|v| v.mesh) {
        return Err(scene_error("Penumbra permits one general closed mesh without other optical volumes"));
    }
    Ok(volumes)
}
// Strict containment of analytic boxes; a clearance larger than the
// uploaded coordinate error keeps touching and crossing boxes out.
fn nested_contains(outer_lo: V3, outer_hi: V3, inner_lo: V3, inner_hi: V3) -> bool {
    let magnitude = outer_lo.into_iter().chain(outer_hi).map(f32::abs).fold(1.0, f32::max);
    let margin = 0.001_f32.max(32.0 * f32::EPSILON * magnitude);
    (0..3).all(|k| inner_lo[k] - outer_lo[k] > margin && outer_hi[k] - inner_hi[k] > margin)
}

fn nested_box_material(body: &solidcraft_render::ProductMesh) -> bool {
    body.mesh.triangle_count() == 12
        && body.transmission.is_some_and(|t| {
            t.thin_wall_thickness_mm().is_none()
                && !t.shadow_transmission()
                && t.subsurface().is_none_or(|s| !s.active())
                && t.model().is_none_or(|m| m.roughness == 0.0 && m.thin_film.is_none())
        })
}

// A parent is the smallest fully containing certified box. Prism and mesh
// records never share this descriptor. Parent occurrence 0 denotes air.
fn nested_parent(glass: &[OpticalVolume], child: &OpticalVolume) -> Option<usize> {
    if child.mesh {
        return child.certified_mesh_parent;
    }
    if child.prism_planes.is_some() || child.ideal_opaque_box.is_some() {
        return None;
    }
    glass
        .iter()
        .filter(|g| {
            g.body != child.body
                && !g.mesh
                && g.prism_planes.is_none()
                && g.ideal_opaque_box.is_none()
                && nested_contains(g.lo, g.hi, child.lo, child.hi)
        })
        .min_by(|a, b| {
            let volume = |g: &OpticalVolume| (0..3).map(|k| f64::from(g.hi[k] - g.lo[k])).product::<f64>();
            volume(a).total_cmp(&volume(b)).then(a.body.cmp(&b.body))
        })
        .map(|g| g.body)
}

fn nested_mesh_material(body: &solidcraft_render::ProductMesh) -> bool {
    body.mesh.triangle_count() >= 13
        && body.transmission.is_some_and(|t| {
            t.thin_wall_thickness_mm().is_none()
                && !t.shadow_transmission()
                && t.subsurface().is_none_or(|s| !s.active())
                && t.model().is_none_or(|m| m.roughness == 0.0 && m.thin_film.is_none() && m.dispersion.is_none())
        })
}

fn strict_mesh_containment() -> bool {
    std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_MESH_CONTAINMENT").is_some_and(|v| v == "1")
}

fn nested_mesh_pair(a: &OpticalVolume, b: &OpticalVolume) -> bool {
    let eligible = |g: &OpticalVolume| {
        g.mesh
            && g.alpha == 0.0
            && g.indices[0] == g.indices[2]
            && !g.straight_shadow
            && !g.finite_slab
            && g.subsurface[0] == 0.0
            && g.ideal_opaque_box.is_none()
    };
    eligible(a) && eligible(b) && (nested_contains(a.lo, a.hi, b.lo, b.hi) || nested_contains(b.lo, b.hi, a.lo, a.hi))
}

// TiledFinal already transports GGX at both closed interfaces. Keep
// dispersion, topology and camera admission independent of roughness.
fn supports_rough_shell(workload: Workload) -> bool {
    matches!(workload, Workload::TiledFinal | Workload::RoughClosedMesh)
}

fn optical_volume(
    scene: &ProductScene,
    index: usize,
    request: &ImageRequest,
    o: JobOptions,
    workload: Workload,
    recover: bool,
) -> Result<OpticalVolume> {
    let b = &scene.meshes[index];
    let dielectric = b.transmission.ok_or_else(|| scene_error("missing whole-body optics"))?;
    let valid_surface = |surface: OpaqueSurface| surface.clear_coat().is_none() && !surface.has_flakes() && surface.metallic() == 0.0;
    let surface = b.surface.filter(|s| valid_surface(*s)).ok_or_else(|| scene_error("missing or unsupported glass surface"))?;
    let ior = surface.dielectric_ior();
    let model = dielectric.model().unwrap_or_default();
    if model.thin_film.is_some_and(|film| film.thickness_nm > 0.0) {
        return Err(scene_error("Penumbra glass does not yet support coherent thin-film coatings"));
    }
    // A three-band RGB transport approximation, not a full-spectrum sensor.
    let mut indices = [0.0; 3];
    for (out, nm) in indices.iter_mut().zip([656.2725, 587.5618, 486.1327]) {
        *out = model.ior(ior, nm).map_err(|e| scene_error(format!("invalid dispersion: {e:?}")))? as f32;
    }
    if model.roughness != 0.0 && (!(0.08..=0.70).contains(&model.roughness) || indices.iter().any(|n| *n < 1.06)) {
        return Err(scene_error("Penumbra rough glass requires roughness 0.08..0.70 and refractive index at least 1.06 in every band"));
    }
    if indices[0] != indices[2] && !o.samples.is_multiple_of(3) {
        return Err(invalid("Penumbra dispersion requires a sample count divisible by three"));
    }

    let n = b.mesh.triangle_count();
    let authored_large = workload == Workload::AuthoredLargeOpticalMesh;
    let extended_placement = matches!(workload, Workload::ExtendedOpticalPlacement | Workload::CombinedOpticalPlacement | Workload::TiledFinal);
    let mesh_cap = if authored_large || extended_placement {
        closed_mesh::AUDIT_MAX_FACES
    } else if workload.wide_glass() {
        closed_mesh::LARGE_FACES
    } else {
        closed_mesh::MAX_FACES
    };
    let mesh = (13..=mesh_cap).contains(&n);
    if !mesh && !matches!(n, 8 | 12) {
        return Err(scene_error("Penumbra glass requires a certified cuboid, triangular prism, or bounded closed mesh"));
    }
    let scattering = dielectric.subsurface().filter(|medium| medium.active());
    // An authored scattering medium uses the same qualified closed-boundary
    // transport. Ordinary non-scattering mesh admission remains unchanged.
    let scattering_final = workload == Workload::TiledFinal && scattering.is_some();
    if mesh
        && !scattering_final
        && ((model.roughness != 0.0 && !supports_rough_shell(workload)) || (indices[0] != indices[2] && workload != Workload::DispersiveClosedMesh))
    {
        return Err(scene_error("Penumbra closed mesh roughness or dispersion unsupported by this profile"));
    }
    let finite_slab = workload == Workload::FiniteSlabTransmission;
    let mut subsurface = [0.0; 2];
    if let Some(scattering) = scattering {
        // The extra coefficients reuse unused plane words in closed boxes and
        // meshes. Prism planes and other qualified fixtures retain their ABI.
        if workload != Workload::TiledFinal || n == 8 || indices[0] != indices[2] || dielectric.shadow_transmission() {
            return Err(scene_error(
                "Penumbra subsurface scattering requires a nondispersive closed box or mesh without straight transparent shadows",
            ));
        }
        let rate = scattering.scattering_per_mm as f32;
        let anisotropy = scattering.anisotropy as f32;
        if !rate.is_normal() || !(-1.0 < anisotropy && anisotropy < 1.0) {
            return Err(scene_error("Penumbra subsurface scattering parameters are outside GPU precision"));
        }
        subsurface = [rate, anisotropy];
    }
    if request.transparent_background
        || (request.camera.fov <= 0.0 && !extended_placement)
        || o.lens.is_some_and(|lens| lens.aperture_radius_mm != 0.0)
        || o.max_depth < 3
        || dielectric.thin_wall_thickness_mm().is_some()
        || (dielectric.shadow_transmission()
            && !finite_slab
            && (!matches!(
                workload,
                Workload::CompatibilityShadows
                    | Workload::ManyPolishedOptics
                    | Workload::AuthoredLargeOpticalMesh
                    | Workload::ExtendedOpticalPlacement
                    | Workload::CombinedOpticalPlacement
                    | Workload::TiledFinal
            ) || !mesh))
        || b.faces.iter().any(|f| f.transmission != Some(dielectric) || f.surface.is_none_or(|fs| !valid_surface(fs) || fs.dielectric_ior() != ior))
    {
        return Err(scene_error(
            "Penumbra glass requires a certified boundary, supported camera, 3+ bounces and opaque output; no unqualified straight transparent shadows",
        ));
    }
    let bounds = b.mesh.bounds();
    let target = request.camera.target;
    let lo = bounded(bounds.min - target)?;
    let hi = bounded(bounds.max - target)?;
    let relative_scale = lo.into_iter().chain(hi).map(f32::abs).fold(1.0, f32::max);
    if subsurface[0] > 0.0 && subsurface[0].recip() < relative_scale / 1_048_576.0 {
        return Err(scene_error("Penumbra subsurface mean free path falls below camera-relative GPU position precision"));
    }
    for (j, other) in scene.meshes.iter().enumerate() {
        if index == j || other.mesh.triangle_count() == 0 {
            continue;
        }
        if !recover && other.transmission.is_none() && other.faces.iter().any(|f| f.transmission.is_some()) {
            return Err(scene_error("Penumbra glass requires whole-body optics"));
        }
        let other_bounds = other.mesh.bounds();
        // Certify separation in exactly the coordinate system/precision the GPU traverses.
        let other_lo = bounded(other_bounds.min - target)?;
        let other_hi = bounded(other_bounds.max - target)?;
        let exact_mesh_gate = workload.exact_mesh_separation() && mesh && (other.transmission.is_none() || other.mesh.triangle_count() >= 13);
        let absorber_gate = workload.ideal_contact() && other.transmission.is_none();
        let nested = (recover || o.nested_media)
            && nested_box_material(b)
            && nested_box_material(other)
            && (nested_contains(lo, hi, other_lo, other_hi) || nested_contains(other_lo, other_hi, lo, hi));
        if !exact_mesh_gate && !absorber_gate && !nested && !(0..3).any(|k| other_lo[k] - hi[k] > 0.001 || lo[k] - other_hi[k] > 0.001) {
            return Err(scene_error("experimental smooth glass rejects touching or overlapping body bounds"));
        }
    }
    let [r, g, b] = vec(dielectric.extinction());
    Ok(OpticalVolume {
        body: index,
        attenuation_ior: [r, g, b, ior as f32],
        eye: bounded(request.camera.eye() - target)?,
        indices,
        alpha: (model.roughness * model.roughness) as f32,
        lo,
        hi,
        prism_planes: None,
        ideal_opaque_box: None,
        ideal_contact_mode: 0,
        rough_bond_material: None,
        crossing_opaque_occurrence: None,
        mesh,
        certified_mesh_parent: None,
        straight_shadow: dielectric.shadow_transmission() && !finite_slab,
        finite_slab,
        subsurface,
        authored_large,
        extended_placement,
        tiled_placement: workload == Workload::TiledFinal,
    })
}
fn stable_narrow_triangle<T: Copy>(p: [V3; 3], capture: [Vec3; 3], indices: [T; 3]) -> Option<([V3; 3], [T; 3], V3)> {
    let (order, normal) = cad_geom::retained_triangle::stable_packed_winding(p, capture)?;
    Some((order.map(|i| p[i]), order.map(|i| indices[i]), normal))
}

fn lower_scene(
    scene: &ProductScene,
    origin: Vec3,
    n: usize,
    compensation: bool,
    optical: &mut [OpticalVolume],
    cancel: &CancelToken,
) -> Result<Vec<Triangle>> {
    lower_scene_profile(scene, origin, n, compensation, optical, cancel, false, false, &mut Vec::new())
}

fn lower_scene_profile(
    scene: &ProductScene,
    origin: Vec3,
    n: usize,
    compensation: bool,
    optical: &mut [OpticalVolume],
    cancel: &CancelToken,
    extended_opaque_narrow_triangles: bool,
    recover: bool,
    failed_optical: &mut Vec<usize>,
) -> Result<Vec<Triangle>> {
    let mut triangles = Vec::new();
    triangles.try_reserve_exact(n).map_err(|e| JobError::new(ErrorCode::AllocationFailed, e.to_string()))?;
    for (index, body) in scene.meshes.iter().enumerate() {
        cancel.check()?;
        if body.mesh.triangle_indices().is_empty() {
            continue;
        }
        let glass_slot = optical.iter().position(|entry| entry.body == index);
        let checkpoint = triangles.len();
        let mut lower_body = |glass_slot: Option<usize>, triangles: &mut Vec<Triangle>| -> Result<()> {
            let glass_here = glass_slot.map(|slot| optical[slot]);
            let recover_opaque = recover && glass_here.is_none();
            let base = if glass_here.is_some() {
                Finish { color: [0.0; 3], ggx_alpha: 0.0, dielectric_f0: 0.0, clear_coat: [0.0; 3] }
            } else {
                recover_appearance(&body.name, body.color, body.opacity, body.surface, body.transmission.is_some(), recover_opaque)?
            };
            let start = triangles.len();

            let mut faces = BTreeMap::new();
            if !body.faces.is_empty() && body.mesh.tri_face.len() != body.mesh.triangle_count() {
                if !recover_opaque {
                    return Err(scene_error("experimental Render v2 requires complete native face identity for overrides"));
                }
                log::warn!("Penumbra incomplete face identities on {}; using body appearance for missing faces", body.name);
            }
            for f in body.faces.iter().filter(|_| glass_here.is_none()) {
                let item = recover_appearance(&body.name, f.color, f.opacity, f.surface, f.transmission.is_some(), recover_opaque)?;
                let sheet = if recover_opaque { recovery_sheet(f.transmission, f.surface) } else { None };
                if faces.contains_key(&f.face) {
                    if !recover_opaque {
                        return Err(scene_error("duplicate captured face appearance"));
                    }
                    log::warn!("Penumbra duplicate face appearance on {}; retaining first", body.name);
                    continue;
                }
                faces.insert(f.face, (item, sheet));
            }
            let base_sheet = if recover_opaque { recovery_sheet(body.transmission, body.surface) } else { None };
            let occurrence = u32::try_from(index + 1).map_err(|_| scene_error("invalid occurrence index"))?;
            let mut skipped = 0usize;
            'triangles: for (i, t) in body.mesh.triangle_indices().iter().enumerate() {
                if i % 1024 == 0 {
                    cancel.check()?;
                }
                let mut p = [[0.0; 3]; 3];
                let mut captured = [Vec3::ZERO; 3];
                for ((dst, src), id) in p.iter_mut().zip(captured.iter_mut()).zip(t) {
                    let Some(position) = body.mesh.positions.get(*id as usize) else {
                        if recover_opaque {
                            skipped += 1;
                            continue 'triangles;
                        }
                        return Err(scene_error("invalid triangle vertex"));
                    };
                    *src = *position;
                    match bounded(*src - origin) {
                        Ok(value) => *dst = value,
                        Err(error) if recover_opaque && error.code == ErrorCode::InvalidScene => {
                            skipped += 1;
                            continue 'triangles;
                        }
                        Err(error) => return Err(error),
                    }
                }
                let mut corner_indices = *t;
                let mut n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                if dot(n, n) <= 1e-20 {
                    let restored = if (extended_opaque_narrow_triangles || recover_opaque) && glass_here.is_none() {
                        stable_narrow_triangle(p, captured, corner_indices)
                    } else {
                        None
                    };
                    let Some((q, ids, normal)) = restored else {
                        if recover_opaque {
                            skipped += 1;
                            continue;
                        }
                        return Err(scene_error(format!("degenerate triangle in experimental Render v2 capture: {} triangle {i}", body.name)));
                    };
                    (p, corner_indices, n) = (q, ids, normal);
                }
                let (finish, sheet) = body.mesh.tri_face.get(i).and_then(|face| faces.get(face)).copied().unwrap_or((base, base_sheet));
                let mut shading = [[0.0; 3]; 3];
                // Keep the original corner identity (including cyclic winding
                // repairs). Even rough volumes can become independent sheets
                // after the separation, light or containment proofs below.
                if sheet.is_some() || finish.ggx_alpha > 0.0 || glass_here.is_some_and(|g| recover || g.alpha == 0.0) {
                    let ng = n.map(|x| x / dot(n, n).sqrt());
                    let authored =
                        corner_indices.map(|id| body.mesh.normals.get(id as usize).copied().and_then(UnitVec3::new).map(|normal| vec(normal.vec())));
                    if let [Some(a), Some(b), Some(c)] = authored {
                        let normals = [a, b, c];
                        // Missing, inward or planar normals retain the existing
                        // geometric fallback for the entire triangle.
                        if normals.into_iter().all(|v| dot(v, ng) > 0.0) && normals.into_iter().any(|v| dot(v, ng) < 1.0 - 1e-6) {
                            shading = normals;
                        }
                    }
                }
                triangles.push(Triangle {
                    capture_index: 0,
                    caustic_receiver_front: false,
                    occurrence,
                    ggx_alpha: finish.ggx_alpha,
                    dielectric_f0: finish.dielectric_f0,
                    passive_stage: body.name.starts_with("__render_stage__/"),
                    brush: [0.0; 4],
                    multiple_scattering: compensation && finish.ggx_alpha > 0.0 && finish.dielectric_f0 == 0.0,
                    vertices: p,
                    normals: shading,
                    // The fourth word discriminates glasses from opaque layer
                    // records. Checked optical surfaces never share a coat.
                    optics_or_coat: glass_here.map_or_else(
                        || sheet.unwrap_or([finish.clear_coat[0], finish.clear_coat[1], finish.clear_coat[2], 0.0]),
                        |g| g.attenuation_ior,
                    ),
                    color: [finish.color[0], finish.color[1], finish.color[2], 0.0],
                });
            }
            if skipped > 0 {
                log::warn!("Penumbra omitted {skipped} unrepresentable triangles from {}", body.name);
            }
            if let Some((slot, glass)) = glass_slot.zip(glass_here) {
                let vertices: Vec<_> = triangles[start..].iter().map(|t| t.vertices).collect();
                if glass.mesh {
                    let plane_ids = if glass.tiled_placement {
                        closed_mesh::certify_tiled_placement(&vertices, glass.eye, glass.lo, glass.hi, cancel)?
                    } else if glass.extended_placement {
                        closed_mesh::certify_extended_placement(&vertices, glass.eye, glass.lo, glass.hi, cancel)?
                    } else if glass.authored_large {
                        closed_mesh::certify_authored_large_mesh(&vertices, glass.eye, glass.lo, glass.hi, cancel)?
                    } else if vertices.len() > closed_mesh::MAX_FACES {
                        closed_mesh::certify_large(&vertices, glass.eye, glass.lo, glass.hi, cancel)?
                    } else {
                        closed_mesh::certify(&vertices, glass.eye, glass.lo, glass.hi, cancel)?;
                        closed_mesh::plane_ids(&vertices, cancel)?
                    };
                    for (t, id) in triangles[start..].iter_mut().zip(plane_ids) {
                        t.brush[0] = id; // disjoint from the opaque GGX brush lane
                    }
                } else if vertices.len() == 8 {
                    let mesh: Vec<_> = vertices.iter().map(|t| t.map(|p| p.map(f64::from))).collect();
                    let planes = prism::certify_prism_triangles(&mesh)
                        .and_then(|prism| prism.gpu_planes(glass.eye))
                        .ok_or_else(|| scene_error("Penumbra requires a certified outward triangular prism with camera outside"))?;
                    optical[slot].prism_planes = Some(planes);
                } else {
                    let extent = if glass.tiled_placement { closed_mesh::TILED_PLACEMENT_EXTENT_MM } else { 256.0 };
                    certify_glass_box(&vertices, glass.eye, glass.lo, glass.hi, extent)?;
                }
            }
            Ok(())
        };
        match lower_body(glass_slot, &mut triangles) {
            Err(error) if recover && glass_slot.is_some() && retained_separation::recoverable_optical_proof(&error) => {
                cancel.check()?;
                // Discard only this occurrence. Its failed certificate may
                // have left a partial prefix of triangles in the output.
                triangles.truncate(checkpoint);
                log::warn!("Penumbra optical certificate fallback for {}: {}", body.name, error.message);
                lower_body(None, &mut triangles)?;
                failed_optical.push(index);
            }
            result => result?,
        }
    }
    Ok(triangles)
}

// One recovery policy is shared by whole-film and tiled preflight/execution.
// Do not change the document, occurrence IDs, or certified transport. Optical
// bodies whose proof fails are approximated as independent sheets; no unsafe medium stack
// is uploaded. Retry each failed body once. Only composition errors may require a full retry.
fn prepare_scene_geometry(
    scene: &ProductScene,
    request: &ImageRequest,
    options: JobOptions,
    workload: Workload,
    count: usize,
    cancel: &CancelToken,
    recover: bool,
    check_optics: impl Fn(&[OpticalVolume]) -> Result<()>,
) -> Result<(Vec<Triangle>, Vec<OpticalVolume>)> {
    cancel.check()?;
    let mut glass = if recover {
        let capacity = if workload == Workload::TiledFinal { OPTICAL_VOLUME_CAP } else { NORMAL_OPTICAL_VOLUME_CAP };
        let mut accepted = Vec::new();
        for (index, body) in scene.meshes.iter().enumerate().filter(|(_, b)| b.transmission.is_some()) {
            cancel.check()?;
            if accepted.len() == capacity {
                log::warn!("Penumbra optical capacity: approximating {} as a thin sheet", body.name);
                continue;
            }
            match optical_volume(scene, index, request, options, workload, true) {
                Ok(volume) if !(request.environment.is_some() && volume.straight_shadow) => {
                    if !workload.disjoint_meshes() && !accepted.is_empty() && (volume.mesh || accepted.iter().any(|g: &OpticalVolume| g.mesh)) {
                        log::warn!("Penumbra optical composition: approximating {} as a thin sheet", body.name);
                    } else {
                        accepted.push(volume);
                    }
                }
                Ok(_) => log::warn!("Penumbra HDRI/straight-shadow composition: approximating {} as a thin sheet", body.name),
                Err(error) if matches!(error.code, ErrorCode::InvalidScene | ErrorCode::InvalidRequest) => {
                    log::warn!("Penumbra optical fallback for {}: {}", body.name, error.message);
                }
                Err(error) => return Err(error),
            }
        }
        accepted
    } else {
        optical_volumes(scene, request, options, workload)?
    };
    loop {
        for g in &mut glass {
            g.certified_mesh_parent = None;
        }
        let mut failed_optical = Vec::new();
        let mut geometry = lower_scene_profile(
            scene,
            request.camera.target,
            count,
            options.metal_energy_compensation,
            &mut glass,
            cancel,
            workload.recover_opaque_triangle(),
            recover,
            &mut failed_optical,
        )?;
        if let Some(panel) = options.shadow_catcher {
            // Validate actual retained vertices too, including caller-supplied
            // ProductScene bounds. Never let a hidden stage block the sun.
            let z = (panel.center_mm[2] - request.camera.target.z) as f32;
            for batch in geometry.chunks(1024) {
                cancel.check()?;
                if batch.iter().any(|t| t.passive_stage || t.vertices.iter().any(|v| v[2] <= z + 0.0001)) {
                    return Err(scene_error("Penumbra shadow catcher must be below all retained geometry without stage panels"));
                }
            }
        }
        if !failed_optical.is_empty() {
            glass.retain(|g| failed_optical.binary_search(&g.body).is_err());
        }
        let result = (|| {
            let mut mesh_contains = Vec::new();
            if workload.exact_mesh_separation() && glass.iter().any(|g| g.mesh) {
                if recover {
                    let (rejected, contains) =
                        retained_separation::incompatible_shells(&geometry, &glass, scene, cancel, true, nested_mesh_pair)?;
                    mesh_contains = contains;
                    if !rejected.is_empty() {
                        for triangle in &mut geometry {
                            let index = triangle.occurrence as usize - 1;
                            if rejected.binary_search(&index).is_ok() {
                                let body = &scene.meshes[index];
                                triangle.brush = [0.0; 4];
                                triangle.optics_or_coat = recovery_sheet(body.transmission, body.surface)
                                    .ok_or_else(|| scene_error("missing recovered optical material"))?;
                            }
                        }
                        glass.retain(|g| rejected.binary_search(&g.body).is_err());
                    }
                } else if workload == Workload::TiledFinal && (options.nested_media || strict_mesh_containment()) {
                    // Failure is fatal in strict mode. Only a proven relation
                    // may supply a parent, never the bounds test alone.
                    let (_, contains) =
                        retained_separation::incompatible_shells(&geometry, &glass, scene, cancel, false, nested_mesh_pair)?;
                    mesh_contains = contains;
                } else {
                    retained_separation::validate(&geometry, &glass, scene, cancel)?;
                }
            }
            if recover {
                // A light inside one volume or an unsupported shadow mode
                // must not degrade distant compatible volumes.
                let mut rejected = Vec::new();
                for g in &glass {
                    cancel.check()?;
                    if let Err(error) = check_optics(std::slice::from_ref(g)) {
                        if retained_separation::recoverable_optical_proof(&error) || (g.straight_shadow && error.code == ErrorCode::InvalidRequest) {
                            log::warn!("Penumbra local optical camera/light fallback for {}: {}", scene.meshes[g.body].name, error.message);
                            rejected.push(g.body);
                        } else {
                            return Err(error);
                        }
                    }
                }
                if !rejected.is_empty() {
                    for t in &mut geometry {
                        let i = t.occurrence as usize - 1;
                        if rejected.contains(&i) {
                            let body = &scene.meshes[i];
                            t.brush = [0.0; 4];
                            t.optics_or_coat = recovery_sheet(body.transmission, body.surface)
                                .ok_or_else(|| scene_error("missing camera/light recovery material"))?;
                        }
                    }
                    glass.retain(|g| !rejected.contains(&g.body));
                }
                // A failed child/parent must not leave a sheet inside a
                // certified volume. Propagate only along the nested group.
                loop {
                    let rejected: Vec<_> = glass
                        .iter()
                        .filter(|g| g.prism_planes.is_none())
                        .filter(|g| {
                            scene.meshes.iter().enumerate().any(|(i, other)| {
                                let eligible = if g.mesh { nested_mesh_material(other) } else { nested_box_material(other) };
                                if i == g.body || !eligible || glass.iter().any(|v| v.body == i) {
                                    return false;
                                }
                                let bounds = other.mesh.bounds();
                                let (Ok(lo), Ok(hi)) = (bounded(bounds.min - request.camera.target), bounded(bounds.max - request.camera.target))
                                else {
                                    return false;
                                };
                                nested_contains(g.lo, g.hi, lo, hi) || nested_contains(lo, hi, g.lo, g.hi)
                            })
                        })
                        .map(|g| g.body)
                        .collect();
                    if rejected.is_empty() {
                        break;
                    }
                    for t in &mut geometry {
                        let i = t.occurrence as usize - 1;
                        if rejected.contains(&i) {
                            let body = &scene.meshes[i];
                            t.brush = [0.0; 4];
                            t.optics_or_coat =
                                recovery_sheet(body.transmission, body.surface).ok_or_else(|| scene_error("missing nested recovery material"))?;
                        }
                    }
                    glass.retain(|g| !rejected.contains(&g.body));
                }
            }
            // Compile all proven surviving relations into a laminar parent graph.
            // Every omitted relation has already passed exterior separation.
            if !mesh_contains.is_empty() {
                use retained_separation::ShellRelation;
                let ids: Vec<_> = glass.iter().filter(|g| g.mesh).map(|g| g.body).collect();
                let mut relations = Vec::new();
                for a in 0..ids.len() {
                    for b in a + 1..ids.len() {
                        let relation = if mesh_contains.contains(&(ids[a], ids[b])) {
                            ShellRelation::AContainsB
                        } else if mesh_contains.contains(&(ids[b], ids[a])) {
                            ShellRelation::BContainsA
                        } else {
                            ShellRelation::Separate
                        };
                        relations.push((a, b, relation));
                    }
                }
                let parents = retained_separation::containment_parents(ids.len(), &relations)?;
                for (i, parent) in parents.into_iter().enumerate() {
                    let g = glass.iter_mut().find(|g| g.body == ids[i]).ok_or_else(|| scene_error("missing certified mesh identity"))?;
                    g.certified_mesh_parent = parent.map(|p| ids[p]);
                }
                for t in &mut geometry {
                    if let Some(g) = glass.iter().find(|g| g.mesh && g.body + 1 == t.occurrence as usize) {
                        t.brush[1] = g.certified_mesh_parent.map_or(0.0, |p| (p + 1) as f32);
                    }
                }
            }
            check_optics(&glass)?;
            if recover {
                // Lowering emits contiguous occurrences in scene order. Restore
                // the geometric-only contract for surviving rough boundaries
                // without scanning unrelated geometry or allocating a sidecar.
                for g in glass.iter().filter(|g| g.alpha > 0.0) {
                    let occurrence = g.body + 1;
                    let first = geometry.partition_point(|t| (t.occurrence as usize) < occurrence);
                    let count = geometry[first..].partition_point(|t| t.occurrence as usize == occurrence);
                    for batch in geometry[first..first + count].chunks_mut(1024) {
                        cancel.check()?;
                        for t in batch {
                            t.normals = [[0.0; 3]; 3];
                        }
                    }
                }
            }
            if recover && geometry.is_empty() {
                // A zero-area, finite BVH leaf is guaranteed to miss the
                // determinant test. Keep GPU storage nonempty without adding
                // any visible primitive to an otherwise empty film.
                geometry.try_reserve_exact(1).map_err(|e| JobError::new(ErrorCode::AllocationFailed, e.to_string()))?;
                geometry.push(Triangle {
                    capture_index: 0,
                    caustic_receiver_front: false,
                    occurrence: 1,
                    ggx_alpha: 0.0,
                    dielectric_f0: 0.0,
                    passive_stage: false,
                    brush: [0.0; 4],
                    multiple_scattering: false,
                    vertices: [[0.0; 3]; 3],
                    normals: [[0.0; 3]; 3],
                    optics_or_coat: [0.0; 4],
                    color: [0.0; 4],
                });
            }
            Ok(geometry)
        })();
        match result {
            Ok(geometry) => return Ok((geometry, glass)),
            Err(error)
                if recover
                    && !glass.is_empty()
                    && (retained_separation::recoverable_optical_proof(&error)
                        || (error.code == ErrorCode::InvalidRequest && glass.iter().any(|g| g.straight_shadow))) =>
            {
                log::warn!("Penumbra optical composition fallback ({} remaining bodies): {}", glass.len(), error.message);
                glass.clear();
            }
            Err(error) => return Err(error),
        }
        cancel.check()?;
    }
}

fn certify_ideal_contact(
    scene: &ProductScene,
    geometry: &mut [Triangle],
    glass: &mut [OpticalVolume],
    origin: Vec3,
    workload: Workload,
) -> Result<()> {
    let mode = workload.ideal_contact_mode();
    let crossing = workload.ideal_crossing();
    let [g] = glass else {
        return Err(scene_error("Penumbra absorber fixture needs one glass box"));
    };
    if scene.meshes.len() == 1 {
        return Ok(());
    } // no-absorber control
    let idx = 1 - g.body;
    let opaque = &scene.meshes[idx];
    let b = opaque.mesh.bounds();
    let lo = bounded(b.min - origin)?;
    let hi = bounded(b.max - origin)?;
    let occurrence = (idx + 1) as u32;
    let vertices: Vec<_> = geometry.iter().filter(|t| t.occurrence == occurrence).map(|t| t.vertices).collect();
    certify_glass_box(&vertices, g.eye, lo, hi, 256.0)?;
    const CLEARANCE: f32 = 0.25;
    let inset = |k: usize| lo[k] - g.lo[k] >= CLEARANCE && g.hi[k] - hi[k] >= CLEARANCE;
    let enclosed = (0..3).all(inset);
    // Closed volumes on opposite sides of one exact support plane, with an
    // inset positive-area overlap. Not an interpenetrating-solid rule.
    let bonded = (0..3).any(|axis| (hi[axis] == g.lo[axis] || lo[axis] == g.hi[axis]) && (0..3).filter(|k| *k != axis).all(inset));
    if mode == 4 && !bonded {
        return Err(scene_error("Penumbra rough-conductor control requires one exact inset bonded face"));
    }
    if crossing {
        // Exactly one transverse slice: a front cap is strictly in glass,
        // its opposite cap is strictly beyond one glass support plane, and
        // the other two dimensions are inset. No common face or grazing.
        let provable = (0..3).any(|axis| {
            let at_high = lo[axis] - g.lo[axis] >= CLEARANCE && g.hi[axis] - lo[axis] >= CLEARANCE && hi[axis] - g.hi[axis] >= CLEARANCE;
            let at_low = hi[axis] - g.lo[axis] >= CLEARANCE && g.hi[axis] - hi[axis] >= CLEARANCE && g.lo[axis] - lo[axis] >= CLEARANCE;
            (at_high || at_low) && (0..3).filter(|k| *k != axis).all(inset)
        });
        if !provable {
            return Err(scene_error("Penumbra crossing requires exactly one inset transverse slab cut"));
        }
        g.crossing_opaque_occurrence = Some(occurrence);
    } else if !enclosed && !bonded {
        return Err(scene_error("Penumbra absorber requires strict enclosure or one exact inset bonded face"));
    }
    g.ideal_opaque_box = Some([lo, hi]);
    g.ideal_contact_mode = mode;
    if let Workload::RoughBondedContact(material) = workload {
        g.rough_bond_material = Some(material);
    }
    for t in geometry.iter_mut().filter(|t| t.occurrence == occurrence) {
        t.color[3] = -f32::from(mode); // only the paired analytic box owns interior hits
    }
    Ok(())
}

/// Proves that every direct ray segment stays within the slab's lateral
/// support, and that no other opaque geometry can occlude it. Receiver and
/// emitters must be on opposite sides and parallel to the single Z slab.
fn certify_finite_slab_fixture(scene: &ProductScene, request: &ImageRequest, glass: &[OpticalVolume], studio: &Studio) -> Result<()> {
    let fail = || scene_error("Penumbra finite slab fixture requires one parallel matte receiver, fully supported slab and finite source");
    let [g] = glass else {
        return Err(fail());
    };
    if studio.lights.is_empty() || studio.lights.len() > core::LIGHT_CAP {
        return Err(fail());
    }
    if scene.meshes.len() != 2 || g.mesh || g.prism_planes.is_some() || studio.environment != [0.; 3] {
        return Err(fail());
    }
    let origin = request.camera.target;
    let receiver = &scene.meshes[1 - g.body];
    let b = receiver.mesh.bounds();
    let lo = bounded(b.min - origin)?;
    let hi = bounded(b.max - origin)?;
    let pad = 0.25;
    if lo[2] != hi[2]
        || (0..2).any(|k| hi[k] - lo[k] < pad || lo[k] - g.lo[k] < pad || g.hi[k] - hi[k] < pad)
        || g.lo[2] - hi[2] < pad
        || g.hi[2] - g.lo[2] < pad
    {
        return Err(fail());
    }
    let corners = [[lo[0], lo[1], lo[2]], [hi[0], lo[1], lo[2]], [hi[0], hi[1], lo[2]], [lo[0], hi[1], lo[2]]];
    let mut seen = [false; 2];
    let get = |i: u32| receiver.mesh.positions.get(i as usize).copied().ok_or_else(fail).and_then(|p| bounded(p - origin));
    for triangle in receiver.mesh.triangle_indices() {
        let q = [get(triangle[0])?, get(triangle[1])?, get(triangle[2])?];
        let mut matched = None;
        for (i, f) in [[0, 1, 2], [0, 2, 3]].into_iter().enumerate() {
            if (0..3).any(|j| (0..3).all(|k| q[k] == corners[f[(j + k) % 3]])) {
                matched = Some(i);
            }
        }
        let i = matched.ok_or_else(fail)?;
        if seen[i] {
            return Err(fail());
        }
        seen[i] = true;
    }
    if seen != [true; 2] {
        return Err(fail());
    }
    for light in &studio.lights {
        let (position, extent) = match *light {
            Light::Rectangle { position, half_u, half_v, .. } => {
                if half_u[2] != 0.0 || half_v[2] != 0.0 || cross(half_u, half_v)[2] >= 0.0 {
                    return Err(fail());
                }
                (position, std::array::from_fn::<_, 3, _>(|k| half_u[k].abs() + half_v[k].abs()))
            }
            Light::Punctual { position, minimum_sq, .. } => {
                if (position[2] - lo[2]).powi(2) <= minimum_sq {
                    return Err(fail());
                }
                (position, [0.0; 3])
            }
        };
        if position[2] - g.hi[2] < pad || (0..2).any(|k| position[k] - extent[k] - g.lo[k] < pad || g.hi[k] - position[k] - extent[k] < pad) {
            return Err(fail());
        }
    }
    let camera = &request.camera;
    let eye = bounded(camera.eye() - origin)?;
    let (right, up, back) = camera.basis();
    let height = (camera.fov * 0.5).tan();
    let horizontal = height * f64::from(request.width) / f64::from(request.height);
    if eye[2] - lo[2] < pad || g.lo[2] - eye[2] < pad || cad_geom::mesh_qualification::frustum_reaches_upper_z(right, up, back, horizontal, height) {
        return Err(scene_error("Penumbra finite slab fixture camera must stay between receiver and slab and look toward receiver"));
    }
    Ok(())
}

fn image_lighting_options(mut o: JobOptions, r: &ImageRequest) -> JobOptions {
    if r.environment.is_some() && o.lighting.is_none() {
        o.lighting = Some(Default::default());
    }
    o
}

fn benchmark_lighting(o: JobOptions, origin: Vec3, gpu: &Device) -> Result<(Studio, V3, V3)> {
    let Some(panels) = gpu.benchmark_panels.as_deref() else {
        return lighting(o, origin);
    };
    let Some(studio) = o.lighting else {
        return Err(invalid("panel benchmark needs explicit empty light settings"));
    };
    if studio.sun.is_some()
        || !studio.directional_lights.is_empty()
        || !studio.punctual_lights.is_empty()
        || studio.area_lights.iter().next().is_some()
        || studio.environment != [0.; 3]
    {
        return Err(invalid("panel benchmark owns all light and environment settings"));
    }
    let lights = panels
        .iter()
        .map(|l| {
            Ok(Light::Rectangle {
                position: bounded(Vec3::new(l.center[0], l.center[1], l.center[2]) - origin)?,
                half_u: l.u.map(|v| v as f32),
                half_v: l.v.map(|v| v as f32),
                radiance: l.radiance.map(|v| v as f32),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((Studio { environment: [0.; 3], lights, glossy_direct_mis: true }, [0., 0.6, 0.8], [0.; 3]))
}

fn lighting(o: JobOptions, origin: Vec3) -> Result<(Studio, V3, V3)> {
    let Some(s) = o.lighting else {
        return Ok((Studio { environment: [0.08; 3], lights: Vec::new(), glossy_direct_mis: false }, [0.0, 0.6, 0.8], [1.4; 3]));
    };
    s.validate()?;
    let mut lights = s
        .area_lights
        .iter()
        .map(|l| {
            Ok(Light::Rectangle {
                position: bounded(Vec3::new(l.center[0], l.center[1], l.center[2]) - origin)?,
                half_u: l.u.map(|v| v as f32),
                half_v: l.v.map(|v| v as f32),
                radiance: l.radiance.map(|v| v as f32),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    for l in s.punctual_lights.iter() {
        l.validate_gpu()?;
        let p = Vec3::new(l.position_mm[0], l.position_mm[1], l.position_mm[2]);
        let ratio = l.reference_distance_mm / l.minimum_distance_mm;
        let strength = l.color.map(|color| color * l.intensity);
        if strength.into_iter().any(|c| c * ratio * ratio > 1.0e12) {
            return Err(invalid("Penumbra punctual light exceeds the bounded incident radiance"));
        }
        let (axis, cone) = if let Some(c) = l.cone {
            let [x, y, z] = c.emitted_axis;
            let unit = UnitVec3::new(Vec3::new(x, y, z)).ok_or_else(|| invalid("invalid spot emitted axis"))?;
            (vec(unit.vec()), Some([c.outer_half_angle_radians.cos() as f32, c.inner_half_angle_radians.cos() as f32]))
        } else {
            ([0.; 3], None)
        };
        lights.push(Light::Punctual {
            position: bounded(p - origin)?,
            strength: strength.map(|c| c as f32),
            reference_sq: l.reference_distance_mm.powi(2) as f32,
            minimum_sq: l.minimum_distance_mm.powi(2) as f32,
            axis,
            cone,
        });
    }
    if lights.len() > core::LIGHT_CAP {
        return Err(invalid("Penumbra supports at most 16 finite emitters"));
    }
    let (direction, rgb) = if let Some(disk) = s.sun {
        (vec(disk.direction()), disk.radiance.map(|v| v as f32))
    } else if let Some(l) = s.directional_lights.iter().next() {
        let d = UnitVec3::new(Vec3::new(l.direction[0], l.direction[1], l.direction[2])).ok_or_else(|| invalid("invalid directional light"))?;
        (vec(d.vec()), l.color.map(|c| (c * l.intensity) as f32))
    } else {
        ([0.0, 0.6, 0.8], [0.0; 3])
    };
    Ok((Studio { environment: s.environment.map(|v| v as f32), lights, glossy_direct_mis: true }, direction, rgb))
}
/// The packed orthographic origin rectangle, including every subpixel and
/// tile, must be wholly on the eye side of the packed closed-shell AABB.
fn ortho_origins_outside(eye: V3, right: V3, up: V3, back: V3, lo: V3, hi: V3) -> bool {
    let (eye, right, up, back, lo, hi) =
        (eye.map(f64::from), right.map(f64::from), up.map(f64::from), back.map(f64::from), lo.map(f64::from), hi.map(f64::from));
    let forward_support: f64 = (0..3).map(|i| back[i] * if back[i] >= 0.0 { hi[i] } else { lo[i] }).sum();
    let dot = |a: [f64; 3]| (0..3).map(|i| a[i] * back[i]).sum::<f64>();
    let nearest_origin = dot(eye) - dot(right).abs() - dot(up).abs();
    // Bound Float32 pixel offsets and additions conservatively, in mm along
    // the packed viewing direction. An uncertain origin plane must refuse.
    let magnitude: f64 = (0..3).map(|i| back[i].abs() * (eye[i].abs() + right[i].abs() + up[i].abs() + hi[i].abs().max(lo[i].abs()))).sum();
    nearest_origin - forward_support > 0.01_f64.max(128.0 * f64::from(f32::EPSILON) * magnitude)
}

fn camera(request: &ImageRequest, o: JobOptions, studio: &Studio, sun: V3, sun_rgb: V3, glass: &[OpticalVolume]) -> Result<Vec<u8>> {
    camera_window(request, o, studio, sun, sun_rgb, glass, [request.width, request.height, 0, 0])
}

fn camera_window(
    request: &ImageRequest,
    o: JobOptions,
    studio: &Studio,
    sun: V3,
    sun_rgb: V3,
    glass: &[OpticalVolume],
    film: [u32; 4],
) -> Result<Vec<u8>> {
    camera_window_aspect(request, o, studio, sun, sun_rgb, glass, film, [film[0], film[1]])
}

fn camera_window_aspect(
    request: &ImageRequest,
    o: JobOptions,
    studio: &Studio,
    sun: V3,
    sun_rgb: V3,
    glass: &[OpticalVolume],
    film: [u32; 4],
    sensor: [u32; 2],
) -> Result<Vec<u8>> {
    if glass.iter().any(|g| g.straight_shadow) && (!studio.lights.is_empty() || !sun_rgb.iter().any(|c| *c > 0.0)) {
        return Err(invalid("Penumbra straight-shadow compatibility is directional only; rectangular emitters need a non-overlapping estimator"));
    }
    for g in glass {
        for light in &studio.lights {
            let (position, extent) = match *light {
                Light::Rectangle { position, half_u, half_v, .. } => {
                    (position, std::array::from_fn::<_, 3, _>(|k| half_u[k].abs() + half_v[k].abs()))
                }
                Light::Punctual { position, .. } => (position, [0.0; 3]),
            };
            if (0..3).any(|k| position[k] + extent[k] < g.lo[k] || position[k] - extent[k] > g.hi[k]) {
                continue;
            }
            if let Light::Rectangle { position, half_u, half_v, .. } = *light
                && cad_geom::mesh_qualification::rectangle_plane_separates_box(position, half_u, half_v, g.lo, g.hi)
            {
                continue;
            }
            return Err(scene_error("Penumbra requires finite emitter bounds disjoint from the glass volume"));
        }
    }
    let c = &request.camera;
    let (right, up, back) = c.basis();
    let half_vertical = if c.fov > 0.0 { (c.fov * 0.5).tan() } else { c.half_height() };
    let half_horizontal = half_vertical * f64::from(sensor[0]) / f64::from(sensor[1]);
    if !(0.00001..=10_000.0).contains(&half_vertical) || !(0.00001..=10_000.0).contains(&half_horizontal) {
        return Err(invalid("camera projection outside experimental Render v2 limits"));
    }
    let eye = bounded(c.eye() - c.target)?;
    let right = vec(right * half_horizontal);
    let up = vec(up * half_vertical);
    let back = vec(back);
    if c.fov <= 0.0 && glass.iter().any(|g| !g.extended_placement || !ortho_origins_outside(eye, right, up, back, g.lo, g.hi)) {
        return Err(scene_error("Penumbra cannot certify all orthographic ray origins outside the optical shell"));
    }
    let mut b = Vec::new();
    vec4(&mut b, eye, if c.fov > 0.0 { 1.0 } else { 0.0 });
    vec4(&mut b, right, 1.0); // fixed Sobol for this registered producer
    vec4(&mut b, up, o.lens.map_or(0.0, |l| l.focus_distance_mm as f32));
    vec4(&mut b, back, studio.lights.len() as f32);
    vec4(&mut b, sun, 0.0);
    vec4(&mut b, sun_rgb, o.lens.map_or(0.0, |l| l.aperture_radius_mm as f32));
    vec4(&mut b, studio.environment, 1.0); // scene-linear premultiplied master, display owns backplate
    for v in [request.width, request.height, o.seed, 0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    let mut shadow_slots = [0u32; 2];
    for (slot, g) in glass.iter().enumerate() {
        if g.straight_shadow {
            shadow_slots[slot / 32] |= 1u32 << (slot % 32);
        }
    }
    for v in [
        glass.len() as u32,
        u32::from(glass.iter().any(|g| g.indices[0] != g.indices[2]))
            | (u32::from(glass.iter().any(|g| g.mesh && g.alpha > 0.0)) << 1)
            | (u32::from(glass.iter().any(|g| g.finite_slab)) << 2)
            | (u32::from(glass.iter().any(|g| g.subsurface[0] > 0.0)) << 3),
        glass.iter().filter(|g| g.mesh).count() as u32,
        shadow_slots[0],
    ] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for g in (0..OPTICAL_VOLUME_CAP).map(|k| glass.get(k)) {
        vec4(&mut b, g.map_or([0.0; 3], |g| g.indices), g.map_or(0.0, |g| g.alpha));
        vec4(&mut b, g.map_or([0.0; 3], |g| g.lo), g.map_or(0.0, |g| (g.body + 1) as f32));
        let tag = g.map_or(0.0, |g| {
            if g.mesh {
                -1.0
            } else if g.prism_planes.is_some() {
                1.0
            } else {
                0.0
            }
        });
        vec4(&mut b, g.map_or([0.0; 3], |g| g.hi), tag);
        let [r, g_ext, blue, ior] = g.map_or([0.0; 4], |g| g.attenuation_ior);
        vec4(&mut b, [r, g_ext, blue], ior);
        let mut planes = g.and_then(|g| g.prism_planes).unwrap_or([[0.0; 4]; 5]);
        if let Some(g) = g
            && let Some([lo, hi]) = g.ideal_opaque_box
        {
            // Box-only descriptor; prism plane interpretation is unchanged.
            planes[0] = [lo[0], lo[1], lo[2], f32::from(g.ideal_contact_mode)];
            planes[1] = [hi[0], hi[1], hi[2], 0.0];
            if let Some(occurrence) = g.crossing_opaque_occurrence {
                planes[4] = [occurrence as f32, 0.0, 0.0, 1.0];
            }
            match g.ideal_contact_mode {
                // Prescribed passive power fractions.
                2 => planes[2] = [0.25, 0.5, 0.75, 0.0],
                // Explicit synthetic absolute complex indices n+i*k, not
                // a reconstruction from a material's existing RGB F0.
                3 => {
                    planes[2] = [0.20, 0.82, 1.35, 0.0];
                    planes[3] = [3.1, 2.4, 1.9, 0.0];
                }
                4 => {
                    let material = g.rough_bond_material.ok_or_else(|| scene_error("Penumbra rough bond has no explicit optical material"))?;
                    [planes[2], planes[3]] = material.gpu_planes();
                }
                _ => {}
            }
        }
        if let Some(g) = g
            && let Some(parent) = nested_parent(glass, g)
        {
            planes[3][3] = (parent + 1) as f32;
        }
        if let Some(g) = g.filter(|g| g.subsurface[0] > 0.0) {
            planes[4][1] = g.subsurface[0];
            planes[4][2] = g.subsurface[1];
        }
        for [x, y, z, offset] in planes {
            vec4(&mut b, [x, y, z], offset);
        }
    }
    for value in film {
        b.extend_from_slice(&value.to_le_bytes());
    }
    let aging = if o.aging.active() {
        o.aging.gpu_layers([c.target.x, c.target.y, c.target.z])?
    } else {
        [[0.0; 20]; solidcraft_render::job::aging::MAX_AGING_LAYERS]
    };
    for value in aging.into_iter().flatten() {
        b.extend_from_slice(&value.to_le_bytes());
    }
    // Keep the first directional in the original fast path. Extra slots
    // are always present so tiled camera updates retain the same layout.
    let rig = o.lighting.unwrap_or_default();
    // A disk occupies the first slot when present. Its radiance is
    // integrated over solid angle only when sampling direct illumination.
    let skip = usize::from(rig.sun.is_none());
    let extra = rig.directional_lights.iter().count().saturating_sub(skip);
    if extra > 7 {
        return Err(invalid("Penumbra supports at most eight directional lights"));
    }
    for value in [
        shadow_slots[1],
        u32::from(glass.iter().any(|g| g.mesh && g.tiled_placement)),
        u32::from(glass.iter().any(|g| nested_parent(glass, g).is_some())),
        extra as u32,
    ] {
        b.extend_from_slice(&value.to_le_bytes());
    }
    for light in rig.directional_lights.iter().skip(skip) {
        let [x, y, z] = light.direction;
        let d = UnitVec3::new(Vec3::new(x, y, z)).ok_or_else(|| invalid("invalid directional light"))?;
        vec4(&mut b, vec(d.vec()), 0.0);
        vec4(&mut b, light.color.map(|c| (c * light.intensity) as f32), 0.0);
    }
    if let Some(panel) = o.shadow_catcher {
        if o.lighting.is_some() || extra != 0 || !glass.is_empty() {
            return Err(invalid("incompatible Penumbra receiver camera"));
        }
        b.resize(b.len() + 6 * 32, 0);
        shadow_catcher::pack(&mut b, panel, c.target)?;
    } else {
        b.resize(b.len() + (7 - extra) * 32, 0);
    }
    let omega = rig.sun.map_or(0.0, |disk| disk.solid_angle());
    vec4(&mut b, [omega as f32, (omega / std::f64::consts::TAU) as f32, 0.0], 0.0);
    Ok(b)
}

impl ImageExecutor for Executor {
    fn supports_shadow_catcher(&self) -> bool {
        self.supports_surface_emission() && self.gpu.benchmark_panels.is_none()
    }
    fn supports_aging(&self) -> bool {
        self.brush.is_empty() && self.caustic.is_none()
    }

    fn supports_linear_exr(&self) -> bool {
        true
    }
    fn supports_glass_models(&self) -> bool {
        self.caustic.as_ref().is_none_or(|f| f.allows_glass()) && !self.workload.opaque_only()
    }
    fn supports_subsurface(&self) -> bool {
        self.workload == Workload::TiledFinal
    }
    fn preview_samples(&self, o: JobOptions) -> Option<u32> {
        (o.samples > 3).then_some(o.samples)
    }
    fn sparse_preview_passes(&self, o: JobOptions) -> Option<[u32; 2]> {
        self.preview_samples(o).map(|samples| [3, if samples > 12 { 12 } else { 0 }])
    }
    fn preview_unavailable_reason(&self, o: JobOptions) -> Option<&'static str> {
        (o.samples <= 3).then_some("Penumbra needs more than three samples for a provisional image")
    }
    fn memory_limit_bytes(&self) -> u64 {
        let layout_reserve = self.layout.as_ref().filter(|(_, enabled)| *enabled).map_or(0, |(cache, _)| cache.reserve_bytes());
        let limit = if self.workload == Workload::TiledFinal {
            // The outer image host leases the full checked estimate,
            // including the tiled encoder and retained request.
            film::TILED_HOST_POOL_CEILING
        } else if self.workload.larger_budget() {
            LARGE_GEOMETRY_BENCHMARK_BYTES
        } else {
            LIMITS.max_scratch_bytes
        };
        limit.saturating_sub(layout_reserve).saturating_sub(self.gpu.scanline_reserve_bytes())
    }
    fn descriptor(&self) -> Result<ExecutorDescriptor> {
        Ok(ExecutorDescriptor {
            id: ExecutorId::new(EXECUTOR_ID).map_err(|e| invalid(e.to_string()))?,
            availability: if self.gpu.available() {
                Availability::Available
            } else {
                Availability::Unavailable { reason: "experimental Render v2 device is unavailable".into() }
            },
            limits: RenderLimits {
                max_pixels: if self.workload.large_atlas() || self.workload.enlarged_meshes() { BENCHMARK_MAX_PIXELS } else { LIMITS.max_pixels },
                max_scratch_bytes: self.memory_limit_bytes(),
                ..LIMITS
            },
            profiles: [RenderMode::Preview, RenderMode::Final]
                .into_iter()
                .map(|mode| RenderProfile {
                    mode,
                    operation: RenderOperation::Image,
                    formats: vec![RenderFormat::Png],
                    features: {
                        let mut features = vec![RenderFeature::Progressive, RenderFeature::Pbr];
                        if self.supports_glass_models() {
                            features.push(RenderFeature::Refraction);
                        }
                        if self.caustic.is_none() && self.gpu.supports_hdr_storage(false) {
                            features.push(RenderFeature::Hdri);
                        }
                        features
                    },
                })
                .collect(),
            scratch: ScratchLayout {
                sample_scale: 1,
                sample_bytes_per_pixel: 192 + if self.gpu.recovers_scene() { 32 } else { 0 },
                output_bytes_per_pixel: 20,
                encoding_bytes_per_pixel: 24,
            },
        })
    }
    fn supports_surface_emission(&self) -> bool {
        matches!(self.workload, Workload::Standard | Workload::TiledFinal) && self.caustic.is_none() && self.brush.is_empty()
    }
    fn admit(&self, scene: &ProductScene, request: &ImageRequest, o: JobOptions) -> Result<Admission> {
        if let Some(panel) = o.shadow_catcher {
            if !self.supports_shadow_catcher() {
                return Err(invalid("shadow catcher requires an ordinary Penumbra film"));
            }
            shadow_catcher::validate(scene, request, panel)?;
        }
        if request.raytrace.is_some() && !self.supports_surface_emission() {
            return Err(invalid("surface emission requires an ordinary Penumbra film"));
        }
        let _ = surface_emission::resolve(scene, request)?;
        if !self.gpu.available() {
            return Err(device_error("experimental Render v2 device is unavailable"));
        }
        if o.nested_media {
            if self.workload != Workload::TiledFinal || self.gpu.recovers_scene() {
                return Err(invalid("certified nested media requires strict tiled Penumbra"));
            }
            if scene.meshes.iter().any(|b| {
                b.transmission.is_some() && !(nested_mesh_material(b) || nested_box_material(b))
            }) {
                return Err(scene_error("certified nested media requires polished closed meshes or boxes without scattering or transparent shadows"));
            }
            // Only the generic legacy-options gate consumes a copy. Geometry
            // preparation below still receives the original certificate request.
            check_request(request, JobOptions { nested_media: false, ..o })?;
        } else {
            check_request(request, o)?;
        }
        if o.aging.active() && !self.supports_aging() {
            return Err(invalid("Penumbra aging is not yet qualified with brushed overrides or fixture caustics"));
        }
        o.aging.validate_scene(scene)?;
        for brush in &self.brush {
            brush.validate(scene, request, o)?;
        }
        if self.gpu.benchmark_panels.is_some() && (scene.has_transmission() || request.textures.is_some() || o.lens.is_some()) {
            return Err(invalid("studio benchmark admits only bounded opaque pinhole scenes without maps"));
        }
        if let Some(fixture) = &self.caustic {
            fixture.validate(scene, request, o)?;
        }
        if scene.meshes.len() > 4096 || (!self.supports_glass_models() && self.caustic.is_some() && scene.has_transmission()) {
            return Err(scene_error("experimental Render v2 requires a bounded scene; fixture caustics cannot be combined with glass"));
        }
        let mut triangles = 0u64;
        let mut faces = 0u64;
        let mut vertices = 0u64;
        for b in &scene.meshes {
            triangles = triangles.saturating_add(b.mesh.triangle_count() as u64);
            faces = faces.saturating_add(b.faces.len() as u64);
            vertices = vertices.saturating_add(b.mesh.positions.len() as u64);
        }
        // Fixture/interactive profiles retain their qualified domains; tiled
        // Final uses actual buffer and working-memory admission below.
        if (triangles == 0 && !self.gpu.recovers_scene())
            || self.workload.qualified_geometry_limit().is_some_and(|limit| triangles > limit || faces > limit || vertices > 3 * limit)
        {
            return Err(JobError::new(ErrorCode::LimitExceeded, "experimental Render v2 geometry is empty or over its admission bound"));
        }
        let pixels = u64::from(request.width) * u64::from(request.height);
        let sample_cap = self.workload.benchmark_samples();
        if self.workload == Workload::TiledFinal && pixels > BENCHMARK_MAX_PIXELS {
            return Err(JobError::new(ErrorCode::LimitExceeded, "Penumbra tiled final exceeded its per-tile pixel ceiling"));
        }
        if self.workload != Workload::TiledFinal
            && triangles > LIMIT_TRIANGLES
            && (pixels > BENCHMARK_MAX_PIXELS || o.samples > sample_cap || o.max_depth > BENCHMARK_MAX_DEPTH)
        {
            return Err(JobError::new(
                ErrorCode::LimitExceeded,
                format!("Penumbra large-geometry benchmark is limited to 131072 pixels, {sample_cap} samples, and 12 bounces"),
            ));
        }
        if self.workload.large_atlas()
            && (pixels > BENCHMARK_MAX_PIXELS
                || o.samples > sample_cap
                || o.max_depth > BENCHMARK_MAX_DEPTH
                || o.lens.is_some()
                || (self.workload.opaque_only() && scene.has_transmission()))
        {
            return Err(JobError::new(
                ErrorCode::LimitExceeded,
                format!(
                    "Penumbra {} benchmark requires {}pinhole work at up to 131072 pixels, {sample_cap} samples, and 12 bounces",
                    if self.workload.opaque_only() { "large-atlas" } else { "mixed authored" },
                    if self.workload.opaque_only() { "opaque " } else { "" }
                ),
            ));
        }
        if self.workload.mixed_authored() {
            if scene.meshes.len() > 512 || request.textures.is_none() {
                return Err(invalid("Penumbra mixed authored benchmark requires an opaque atlas and at most 512 bodies"));
            }
            let mut media = scene.meshes.iter().filter(|b| b.transmission.is_some()).map(|b| b.mesh.triangle_count());
            let (Some(a), b, None) = (media.next(), media.next(), media.next()) else {
                return Err(scene_error("Penumbra mixed authored benchmark requires one or two optical bodies"));
            };
            if ![Some(a), b].into_iter().flatten().all(|n| (13..=closed_mesh::LARGE_FACES).contains(&n)) || a + b.unwrap_or(0) > 8192 {
                return Err(scene_error(
                    "Penumbra mixed authored glass requires closed shells of 13..5120 faces and at most 8192 optical faces total",
                ));
            }
        }
        if self.workload == Workload::ManyPolishedOptics
            && (pixels > BENCHMARK_MAX_PIXELS
                || o.samples > BENCHMARK_MAX_SAMPLES
                || o.max_depth > BENCHMARK_MAX_DEPTH
                || scene.meshes.len() > 64
                || request.textures.is_some()
                || request.environment.is_some())
        {
            return Err(JobError::new(
                ErrorCode::LimitExceeded,
                "Penumbra optical-array fixture requires at most 64 total bodies, 131072 pixels, 48 samples, 12 bounces and no maps or HDRI",
            ));
        }
        if self.workload == Workload::FiniteSlabTransmission {
            if pixels > BENCHMARK_MAX_PIXELS
                || o.samples > BENCHMARK_MAX_SAMPLES
                || o.max_depth > BENCHMARK_MAX_DEPTH
                || scene.meshes.len() != 2
                || request.textures.is_some()
                || request.environment.is_some()
                || o.aging.active()
                || o.lighting.is_none_or(|l| {
                    l.sun.is_some()
                        || l.directional_lights.iter().next().is_some()
                        || l.environment != [0.; 3]
                        || !(1..=core::LIGHT_CAP).contains(&(l.area_lights.iter().count() + l.punctual_lights.iter().count()))
                })
            {
                return Err(invalid("Penumbra finite slab fixture allows a single finite source and no other illumination"));
            }
            if scene.meshes.iter().filter(|b| b.transmission.is_some()).count() != 1
                || scene.meshes.iter().any(|b| {
                    b.opacity != 1.0
                        || !b.faces.is_empty()
                        || if let Some(t) = b.transmission {
                            b.mesh.triangle_count() != 12 || t.model().is_some() || !t.shadow_transmission()
                        } else {
                            b.mesh.triangle_count() != 2 || b.surface.is_some()
                        }
                })
            {
                return Err(scene_error("Penumbra finite slab fixture requires one polished twelve-triangle glass box and a plain matte quad"));
            }
        }
        if self.workload.ideal_contact() {
            if pixels > BENCHMARK_MAX_PIXELS
                || o.samples > BENCHMARK_MAX_SAMPLES
                || o.max_depth > BENCHMARK_MAX_DEPTH
                || scene.meshes.len() > 2
                || request.textures.is_some()
                || request.environment.is_some()
                || o.aging.active()
                || o.lighting.is_some_and(|l| {
                    !l.punctual_lights.is_empty()
                        || l.area_lights.iter().next().is_some()
                        || l.directional_lights.iter().next().is_some()
                        || l.sun.is_some()
                })
            {
                return Err(invalid("Penumbra absorber fixture needs bounded environment-only lighting without maps, HDRI or aging"));
            }
            if self.workload.ideal_crossing() && (scene.meshes.len() != 2 || o.lighting.is_none()) {
                return Err(invalid("Penumbra crossing fixture requires both boxes and explicit environment lighting"));
            }
            if scene.meshes.iter().filter(|b| b.transmission.is_some()).count() != 1
                || scene.meshes.iter().any(|b| {
                    b.mesh.triangle_count() != 12
                        || b.opacity != 1.0
                        || !b.faces.is_empty()
                        || if let Some(t) = b.transmission {
                            t.model().is_some() || t.shadow_transmission()
                        } else {
                            b.color != [0; 3] || b.surface.is_some()
                        }
                })
            {
                return Err(scene_error("Penumbra absorber fixture needs one polished glass box and at most one ideal-black box"));
            }
        }
        if self.workload == Workload::CombinedOpticalPlacement {
            if pixels > BENCHMARK_MAX_PIXELS
                || o.samples > BENCHMARK_MAX_SAMPLES
                || o.max_depth > BENCHMARK_MAX_DEPTH
                || scene.meshes.len() > 64
                || request.textures.is_some()
                || request.environment.is_some()
                || o.aging.active()
            {
                return Err(JobError::new(
                    ErrorCode::LimitExceeded,
                    "Penumbra combined optical fixture requires at most 64 total bodies, 131072 pixels, 48 samples, 12 bounces and no maps, HDRI or aging",
                ));
            }
            let mut volumes = scene.meshes.iter().filter(|b| b.transmission.is_some()).peekable();
            if volumes.peek().is_none() || volumes.any(|b| !(13..=closed_mesh::AUDIT_MAX_FACES).contains(&b.mesh.triangle_count())) {
                return Err(scene_error("Penumbra combined optical fixture requires certified closed meshes of 13..100000 triangles each"));
            }
        }
        if matches!(self.workload, Workload::AuthoredLargeOpticalMesh | Workload::ExtendedOpticalPlacement) {
            if pixels > BENCHMARK_MAX_PIXELS
                || o.samples > BENCHMARK_MAX_SAMPLES
                || o.max_depth > BENCHMARK_MAX_DEPTH
                || scene.meshes.len() > 8
                || request.textures.is_some()
                || request.environment.is_some()
                || o.aging.active()
            {
                return Err(JobError::new(
                    ErrorCode::LimitExceeded,
                    "Penumbra authored-scale shell fixture needs at most eight bodies, 131072 pixels, 48 samples, 12 bounces, no maps, HDRI or aging",
                ));
            }
            let mut volumes = scene.meshes.iter().filter(|b| b.transmission.is_some());
            let min_faces = if self.workload == Workload::ExtendedOpticalPlacement { 13 } else { closed_mesh::LARGE_FACES + 1 };
            if !volumes.next().is_some_and(|b| (min_faces..=closed_mesh::AUDIT_MAX_FACES).contains(&b.mesh.triangle_count()))
                || volumes.next().is_some()
            {
                return Err(scene_error(format!(
                    "Penumbra authored-scale shell fixture requires exactly one {min_faces}..100000 triangle optical body"
                )));
            }
        }
        if self.workload.enlarged_meshes() {
            if pixels > BENCHMARK_MAX_PIXELS
                || o.samples > BENCHMARK_MAX_SAMPLES
                || o.max_depth > BENCHMARK_MAX_DEPTH
                || o.lens.is_some()
                || request.textures.is_some()
                || scene.meshes.len() > 16
            {
                return Err(JobError::new(
                    ErrorCode::LimitExceeded,
                    "Penumbra large polished glass requires pinhole, no maps, at most 16 bodies, 131072 pixels, 48 samples, 12 bounces",
                ));
            }
            let mut media = scene.meshes.iter().filter(|b| b.transmission.is_some()).map(|b| b.mesh.triangle_count());
            if self.workload == Workload::CompatibilityShadows {
                let (Some(a), b, None) = (media.next(), media.next(), media.next()) else {
                    return Err(scene_error("Penumbra straight-shadow compatibility requires one or two closed optical meshes"));
                };
                if ![Some(a), b].into_iter().flatten().all(|n| (13..=closed_mesh::LARGE_FACES).contains(&n)) || a + b.unwrap_or(0) > 8192 {
                    return Err(scene_error(
                        "Penumbra straight-shadow compatibility requires closed shells of 13..5120 faces and at most 8192 optical faces total",
                    ));
                }
            } else if matches!(self.workload, Workload::DispersiveClosedMesh | Workload::RoughClosedMesh) {
                if !media.next().is_some_and(|n| (13..=closed_mesh::LARGE_FACES).contains(&n)) || media.next().is_some() {
                    return Err(scene_error("Penumbra mesh optics qualification requires exactly one certified 13..5120 triangle optical mesh"));
                }
            } else if self.workload == Workload::LargePolishedGlass {
                if !media.next().is_some_and(|n| (closed_mesh::MAX_FACES + 1..=closed_mesh::LARGE_FACES).contains(&n)) || media.next().is_some() {
                    return Err(scene_error("Penumbra large polished glass requires exactly one optical body with 129..5120 triangles"));
                }
            } else {
                let (Some(a), Some(b), None) = (media.next(), media.next(), media.next()) else {
                    return Err(scene_error("Penumbra disjoint polished glass requires exactly two optical bodies"));
                };
                if ![a, b].into_iter().all(|n| (13..=closed_mesh::LARGE_FACES).contains(&n)) || a.max(b) <= closed_mesh::MAX_FACES {
                    return Err(scene_error(
                        "Penumbra disjoint polished glass requires two closed meshes of 13..5120 faces, including one large shell",
                    ));
                }
            }
        }
        // Binding-level caps and total admission answer different questions.
        // Each buffer must fit independently even when the host lease fits.
        geometry_admission::check_bindings(triangles, self.gpu.geometry_binding_limit()).map_err(|error| {
            let message = match error {
                geometry_admission::BindingError::AddressSpace => "Penumbra geometry exceeds packed triangle or BVH address space".to_owned(),
                geometry_admission::BindingError::Binding { triangle_bytes, node_bytes, limit } => format!(
                    "Penumbra geometry buffers exceed the device binding envelope: triangle upper bound {triangle_bytes} B, node upper bound {node_bytes} B, binding {limit} B"
                ),
            };
            JobError::new(ErrorCode::LimitExceeded, message)
        })?;
        let geometry_bytes = geometry_admission::retained_bytes(triangles, vertices, faces)
            .ok_or_else(|| JobError::new(ErrorCode::LimitExceeded, "Penumbra geometry memory estimate overflow"))?;
        let pixel_scratch_bytes = pixels * shadow_catcher::scratch_stride(self.gpu.recovers_scene(), o.shadow_catcher.is_some(), o.linear_exr);
        let adaptive_bytes = if self.caustic.as_ref().and_then(|f| f.adaptive()).is_some() { pixels * 5 } else { 0 };
        let optical_bytes = if self.caustic.is_some() {
            2 * (16 + 128 * 128 * 4)
        } else if matches!(self.workload, Workload::AuthoredLargeOpticalMesh | Workload::ExtendedOpticalPlacement) {
            128 << 20
        } else if self.workload == Workload::ManyPolishedOptics {
            2 * closed_mesh::LARGE_PREPARATION_BYTES + (8 << 20)
        } else if self.workload == Workload::CombinedOpticalPlacement || (self.workload == Workload::TiledFinal && scene.has_transmission()) {
            // Topology certificate is sequential; charge the per-shell
            // bound and the retained-pair copies including Vec growth.
            (128 << 20) + triangles * 144 + (16 << 20)
        } else if self.workload.disjoint_meshes() {
            2 * closed_mesh::LARGE_PREPARATION_BYTES
        } else if matches!(self.workload, Workload::LargePolishedGlass | Workload::DispersiveClosedMesh | Workload::RoughClosedMesh) {
            closed_mesh::LARGE_PREPARATION_BYTES
        } else {
            0
        };
        let texture_bytes = if let Some(maps) = request.textures.as_deref() {
            if self.caustic.is_some() || !self.workload.maps_allowed() {
                return Err(invalid("Penumbra planar maps are only admitted on experimental hosts with planar-map storage"));
            }
            let policy = self.workload.atlas_for(maps);
            let selected = textured::select_maps(&self.gpu, maps, scene, request.camera.target, o, policy, self.gpu.recovers_scene(), None)?;
            let bytes =
                selected.as_ref().map(|m| textured::validate(&self.gpu, m, scene, request.camera.target, o, policy)).transpose()?.unwrap_or(0);
            let uncertain = selected.is_some()
                && maps
                    .bindings()
                    .iter()
                    .any(|b| b.metallic.is_some() && scene.meshes.get(b.body_index).and_then(|b| b.surface).is_some_and(is_opaque_dielectric));
            if self.gpu.recovers_scene() && uncertain {
                // A later decode-time refusal may change the selected
                // atlas. Preserve the prior healthy-map budget when there
                // is no such uncertainty; otherwise reserve the source bound.
                bytes.max(maps.working_bytes()).max(crate::path::textures::atlas_plan(maps, scene.meshes.len(), true).compact_working_bytes(maps)?)
            } else {
                bytes
            }
        } else {
            0
        };
        let hdr_bytes = if let Some(environment) = request.environment.as_deref() {
            if self.caustic.is_some() || (!self.gpu.recovers_scene() && glass_has_straight_shadow(scene)) {
                return Err(invalid("Penumbra HDRI does not admit fixture caustics or compatibility straight shadows"));
            }
            hdr_environment::admit(&self.gpu, environment, request.textures.is_some())?
        } else {
            0
        };
        let proposal_bytes = if self.gpu.uses_finite_tree() { light_tree::PREPARATION_BYTES } else { 0 };
        let preparation_bytes = triangles * 488
            + (1 << 20)
            + optical_bytes
            + adaptive_bytes
            + texture_bytes
            + hdr_bytes
            + proposal_bytes
            + self.gpu.threaded_reserve_bytes(triangles)
            + self.gpu.timestamp_reserve_bytes()
            + self.gpu.sparse_tail_reserve_bytes();
        let encoded_limit = pixels * 8 + 65536;
        let exr = if o.linear_exr { solidcraft_render::job::linear_exr::encoded_limit(request.width, request.height)? } else { 0 };
        let estimated_total_bytes = geometry_bytes
            .checked_add(pixel_scratch_bytes + preparation_bytes + encoded_limit + exr)
            .ok_or_else(|| JobError::new(ErrorCode::LimitExceeded, "Penumbra working-memory estimate overflow"))?;
        if estimated_total_bytes > self.memory_limit_bytes() {
            return Err(JobError::new(
                ErrorCode::LimitExceeded,
                format!("experimental Render v2 work exceeds its {} MiB admission", self.memory_limit_bytes() >> 20),
            ));
        }
        Ok(Admission {
            triangles,
            face_appearances: faces,
            projected_pixel_tests: None,
            caustic_work: None,
            estimated_work_units: None,
            cpu_workers: None,
            host_memory: None,
            geometry_bytes,
            pixel_scratch_bytes,
            preparation_bytes,
            estimated_total_bytes,
            encoded_limit,
        })
    }
    fn validate_prepared(&self, scene: &ProductScene, request: &ImageRequest, o: JobOptions, cancel: &CancelToken) -> Result<()> {
        cancel.check()?;
        let limits = self.admit(scene, request, o)?;
        if let Some(maps) = request.textures.as_deref() {
            let _ = textured::select_maps(
                &self.gpu,
                maps,
                scene,
                request.camera.target,
                o,
                self.workload.atlas_for(maps),
                self.gpu.recovers_scene(),
                Some(cancel),
            )?;
        }
        let (studio, d, rgb) = benchmark_lighting(image_lighting_options(o, request), request.camera.target, &self.gpu)?;
        let _ = self.gpu.pack_studio(&studio, &surface_emission::resolve(scene, request)?).map_err(|e| invalid(e.to_string()))?;
        let (mut geometry, mut glass) =
            prepare_scene_geometry(scene, request, o, self.workload, limits.triangle_count() as usize, cancel, self.gpu.recovers_scene(), |glass| {
                if self.gpu.recovers_scene() { camera(request, o, &studio, d, rgb, glass).map(|_| ()) } else { Ok(()) }
            })?;
        if self.workload.ideal_contact() {
            certify_ideal_contact(scene, &mut geometry, &mut glass, request.camera.target, self.workload)?;
        }
        if self.workload == Workload::FiniteSlabTransmission {
            certify_finite_slab_fixture(scene, request, &glass, &studio)?;
        }
        let _ = camera(request, o, &studio, d, rgb, &glass)?;
        if let Some(hdr) = request.environment.as_deref() {
            let _ = hdr_environment::pack(hdr, cancel)?;
        }
        cancel.check()
    }
    fn begin(&self, scene: ProductScene, request: ImageRequest, o: JobOptions, cancel: CancelToken) -> Result<Box<dyn ImageWork>> {
        let limits = self.admit(&scene, &request, o)?;

        let (studio, d, rgb) = benchmark_lighting(image_lighting_options(o, &request), request.camera.target, &self.gpu)?;
        let lights = self.gpu.pack_studio(&studio, &surface_emission::resolve(&scene, &request)?).map_err(|e| invalid(e.to_string()))?;
        let (mut geometry, mut glass) = prepare_scene_geometry(
            &scene,
            &request,
            o,
            self.workload,
            limits.triangle_count() as usize,
            &cancel,
            self.gpu.recovers_scene(),
            |glass| if self.gpu.recovers_scene() { camera(&request, o, &studio, d, rgb, glass).map(|_| ()) } else { Ok(()) },
        )?;
        if let Some(fixture) = &self.caustic {
            fixture.mark_front_triangles(&scene, &mut geometry)?;
        }
        if self.workload.ideal_contact() {
            certify_ideal_contact(&scene, &mut geometry, &mut glass, request.camera.target, self.workload)?;
        }
        for brush in &self.brush {
            brush.lower(&mut geometry, request.camera.target)?;
        }
        if self.workload == Workload::FiniteSlabTransmission {
            certify_finite_slab_fixture(&scene, &request, &glass, &studio)?;
        }
        let camera = camera(&request, o, &studio, d, rgb, &glass)?;
        let texture_data = request
            .textures
            .as_deref()
            .map(|maps| {
                let policy = self.workload.atlas_for(maps);
                let selected =
                    textured::select_maps(&self.gpu, maps, &scene, request.camera.target, o, policy, self.gpu.recovers_scene(), Some(&cancel))?;
                selected.as_ref().map(|m| textured::pack(&self.gpu, m, scene.meshes.len(), request.camera.target, &cancel, policy)).transpose()
            })
            .transpose()?
            .flatten();
        let hdr = request.environment.as_deref().map(|source| hdr_environment::pack(source, &cancel)).transpose()?;
        drop(scene);
        cancel.check()?;
        let caustic = self.caustic.as_ref().map(|fixture| fixture.pack(&request)).transpose()?;
        let layout = self.layout.as_ref().map(|(cache, enable)| (cache.as_ref(), *enable && glass.is_empty()));
        let adaptive = self.caustic.as_ref().and_then(|f| f.adaptive());
        let run = Run::new(
            self.gpu.clone(),
            camera,
            lights,
            caustic,
            geometry,
            request.width * request.height,
            o.max_depth,
            layout,
            texture_data,
            adaptive,
            o.aging.active(),
            hdr,
            &cancel,
        )
        .map_err(core_setup_error)?;
        cancel.check()?;
        let coverage = shadow_catcher::coverage(o.shadow_catcher.is_some(), (request.width * request.height) as usize)?;
        Ok(Box::new(Work {
            coverage,
            complete: false,
            run: Some(run),
            request,
            options: o,
            cancel,
            exr: None,
            exr_bytes: None,
            png: None,
            checkpoint: None,
            preview: None,
        }))
    }
}

struct Work {
    coverage: Option<Vec<f32>>,
    complete: bool,
    run: Option<Run>,
    request: ImageRequest,
    options: JobOptions,
    cancel: CancelToken,
    exr: Option<ExrTask>,
    exr_bytes: Option<Vec<u8>>,
    png: Option<PngTask>,
    checkpoint: Option<(u32, PngTask)>,
    preview: Option<ImageWorkPreview>,
}
fn encode_png(request: &ImageRequest, options: JobOptions, linear: &[[f32; 4]], coverage: Option<&[f32]>, cancel: &CancelToken) -> Result<PngTask> {
    let presentation = Presentation {
        exposure_ev: options.exposure_ev,
        tone_map: options.tone_map,
        background: request.background,
        transparent_background: request.transparent_background,
        ..Default::default()
    };
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(linear.len() * 4).map_err(|e| JobError::new(ErrorCode::AllocationFailed, e.to_string()))?;
    rgba.resize(linear.len() * 4, 0);
    presentation.display(request.width, request.height)?.encode_coverage_at(linear, &mut rgba, cancel, 0, coverage)?;
    PngTask::new(request, rgba, cancel.clone())
}
impl ImageWork for Work {
    fn diagnostic_queue_empty(&self) -> Option<bool> {
        self.run.as_ref()?.diagnostic_queue_empty()
    }

    fn take_preview(&mut self) -> Option<ImageWorkPreview> {
        self.preview.take()
    }
    fn take_product_coverage(&mut self) -> Option<Vec<f32>> {
        if self.complete && self.options.linear_exr { self.coverage.take() } else { None }
    }
    fn take_linear_exr(&mut self) -> Option<Vec<u8>> {
        self.exr_bytes.take()
    }
    fn step(&mut self, units: usize) -> Result<TaskPoll> {
        self.cancel.check()?;
        self.preview = None;
        if let Some((sample, mut png)) = self.checkpoint.take() {
            match png.step(units)? {
                TaskPoll::Complete(png) => self.preview = Some(ImageWorkPreview { png, samples_per_pixel: sample }),
                TaskPoll::Pending(_) => self.checkpoint = Some((sample, png)),
            }
            return Ok(TaskPoll::Pending(Progress { phase: Phase::Running, done: u64::from(sample), total: u64::from(self.options.samples) }));
        }
        if let Some(png) = &mut self.png {
            let poll = png.step(units)?;
            self.complete = matches!(&poll, TaskPoll::Complete(_));
            return Ok(poll);
        }
        let total = u64::from(self.request.height);
        if let Some(mut exr) = self.exr.take() {
            if !exr.step(4)? {
                let done = exr.completed_rows();
                self.exr = Some(exr);
                return Ok(TaskPoll::Pending(Progress { phase: Phase::Encoding, done, total }));
            }
            let (bytes, linear) = exr.finish()?;
            self.exr_bytes = Some(bytes);
            self.png = Some(encode_png(&self.request, self.options, &linear, self.coverage.as_deref(), &self.cancel)?);
            return Ok(TaskPoll::Pending(Progress { phase: Phase::Encoding, done: 0, total }));
        }
        let run = self.run.as_mut().ok_or_else(|| device_error("experimental Render v2 has no work"))?;
        if run.sample < self.options.samples {
            run.pass_until(self.options.samples, true).map_err(device_error)?;
            self.cancel.check()?;
            // Triplets keep all three hero lanes balanced. Readbacks are
            // bounded to at most two non-final passes. The host prepays PNG
            // slots, and the renderer never writes provisional data to EXR.
            if run.sample < self.options.samples && matches!(run.sample, 3 | 12) {
                let linear = run.snapshot(self.coverage.as_deref_mut()).map_err(device_error)?;
                self.checkpoint = Some((run.sample, encode_png(&self.request, self.options, &linear, self.coverage.as_deref(), &self.cancel)?));
            }
            return Ok(TaskPoll::Pending(Progress { phase: Phase::Running, done: u64::from(run.sample), total: u64::from(self.options.samples) }));
        }
        let linear = run.snapshot(self.coverage.as_deref_mut()).map_err(device_error)?;
        self.run.take();
        if self.options.linear_exr {
            self.exr = Some(ExrTask::new(self.request.width, self.request.height, linear, self.cancel.clone())?);
        } else {
            self.png = Some(encode_png(&self.request, self.options, &linear, self.coverage.as_deref(), &self.cancel)?);
        }
        Ok(TaskPoll::Pending(Progress { phase: Phase::Encoding, done: 0, total }))
    }
}

#[cfg(test)]
mod tests {
    mod recovery_sheet_normals;

    #[test]
    fn rough_shell_final_keeps_qualification_boundaries() {
        assert!(supports_rough_shell(Workload::TiledFinal));
        assert!(supports_rough_shell(Workload::RoughClosedMesh));
        assert!(!supports_rough_shell(Workload::Standard));
        assert!(!supports_rough_shell(Workload::DispersiveClosedMesh));
    }

    #[test]
    fn orthographic_optical_origin_guard_rejects_an_overlapping_plane() {
        let lo = [-4.0, -512.0, -4.0];
        let hi = [4.0, -480.0, 4.0];
        let r = [22.0, 0.0, 0.0];
        let u = [0.0, 0.0, 22.0];
        let b = [0.0, -1.0, 0.0];
        assert!(super::ortho_origins_outside([0.0, -600.0, 0.0], r, u, b, lo, hi));
        assert!(!super::ortho_origins_outside([0.0, -510.0, 0.0], r, u, b, lo, hi));
        assert!(!super::ortho_origins_outside([0.0, -512.005, 0.0], r, u, b, lo, hi));
        assert!(!super::ortho_origins_outside([0.0, -514.0, 0.0], [22.0, 10.0, 0.0], u, b, lo, hi));
    }

    use super::*;
    use solidcraft_geom::{Aabb3, Mesh};
    use solidcraft_render::{FaceAppearance, ProductMesh};

    fn single(face_color: [u8; 3], origin: Vec3) -> ProductScene {
        let mesh =
            Mesh { positions: vec![origin, origin + Vec3::X, origin + Vec3::Y], triangles: vec![[0, 1, 2]], tri_face: vec![42], ..Mesh::default() };
        let face = FaceAppearance { face: 42, color: face_color, opacity: 1.0, surface: None, transmission: None };
        let part = ProductMesh {
            name: "Face identity test".into(),
            mesh: Arc::new(mesh),
            color: [255, 255, 255],
            opacity: 1.0,
            surface: None,
            transmission: None,
            faces: vec![face],
        };
        ProductScene { meshes: vec![part], bounds: Aabb3::EMPTY }
    }
    fn recovery_request() -> ImageRequest {
        serde_json::from_value(serde_json::json!({
            "width": 64, "height": 48, "background": [0,0,0], "transparent_background": false,
            "camera": {"target": [0,0,0], "yaw": 0.0, "pitch": 1.0, "distance": 30.0, "fov": 0.52}
        }))
        .unwrap()
    }

    #[test]
    fn shadow_catcher_uses_only_unused_camera_slots_and_requires_clearance() -> Result<()> {
        let mut scene = single([255; 3], Vec3::ZERO);
        scene.bounds = Aabb3 { min: Vec3::ZERO, max: Vec3::new(1.0, 1.0, 0.0) };
        let mut r = recovery_request();
        let panel = solidcraft_render::job::ShadowCatcher { center_mm: [2., 3., -1.], half_extent_mm: [5., 6.], opacity: 0.375 };
        assert!(shadow_catcher::validate(&scene, &r, panel).is_err());
        r.transparent_background = true;
        shadow_catcher::validate(&scene, &r, panel)?;
        let mut touching = panel;
        touching.center_mm[2] = 0.;
        assert!(shadow_catcher::validate(&scene, &r, touching).is_err());
        let ordinary = JobOptions::default();
        let o = JobOptions { shadow_catcher: Some(panel), ..ordinary };
        let (studio, d, rgb) = lighting(o, r.camera.target)?;
        let a = camera(&r, ordinary, &studio, d, rgb, &[])?;
        let b = camera(&r, o, &studio, d, rgb, &[])?;
        assert!(!shadow_catcher::active(&a));
        assert!(shadow_catcher::active(&b));
        assert_eq!(a.len(), b.len());
        let start = a.len() - 48;
        assert_eq!(a[..start], b[..start]);
        assert_eq!(a[start + 32..], b[start + 32..]);
        assert!(a[start..start + 32].iter().all(|v| *v == 0));
        let words: Vec<_> = b[start..start + 32].chunks_exact(4).map(|p| f32::from_le_bytes(p.try_into().unwrap())).collect();
        assert_eq!(words, [2., 3., -1., 0., 5., 6., 0.375, 1.]);
        let cancel = CancelToken::default();
        prepare_scene_geometry(&scene, &r, o, Workload::TiledFinal, 1, &cancel, false, |_| Ok(()))?;
        let mut stale = single([255; 3], Vec3::new(0., 0., -2.));
        stale.bounds = scene.bounds;
        assert!(prepare_scene_geometry(&stale, &r, o, Workload::TiledFinal, 1, &cancel, false, |_| Ok(())).is_err());
        scene.meshes[0].faces[0].opacity = 0.5;
        assert!(shadow_catcher::validate(&scene, &r, panel).is_err());
        Ok(())
    }

    #[test]
    fn nested_box_clearance_rejects_touching_and_crossing() {
        let lo = [-4.0; 3];
        let hi = [4.0; 3];
        assert!(nested_contains(lo, hi, [-2.0; 3], [2.0; 3]));
        assert!(!nested_contains(lo, hi, [-4.0, -2.0, -2.0], [2.0; 3]));
        assert!(!nested_contains(lo, hi, [-4.1, -2.0, -2.0], [2.0; 3]));
        assert!(!nested_contains(lo, hi, [-3.9999, -2.0, -2.0], [2.0; 3]));
        assert!(!nested_contains([-2.0; 3], [2.0; 3], lo, hi));
        // At large coordinates the representational margin is larger.
        assert!(!nested_contains([7990.0; 3], [8000.0; 3], [7990.005; 3], [7999.0; 3]));
        assert!(nested_contains([7990.0; 3], [8000.0; 3], [7991.0; 3], [7999.0; 3]));
    }

    #[test]
    fn nested_nearest_parent_is_independent_of_slot_order() {
        fn box_at(body: usize, r: f32) -> OpticalVolume {
            OpticalVolume {
                body,
                attenuation_ior: [0.0, 0.0, 0.0, 1.5],
                eye: [0.0, 0.0, 40.0],
                indices: [1.5; 3],
                alpha: 0.0,
                lo: [-r; 3],
                hi: [r; 3],
                prism_planes: None,
                ideal_opaque_box: None,
                ideal_contact_mode: 0,
                rough_bond_material: None,
                crossing_opaque_occurrence: None,
                mesh: false,
                certified_mesh_parent: None,
                straight_shadow: false,
                finite_slab: false,
                subsurface: [0.0; 2],
                authored_large: false,
                extended_placement: false,
                tiled_placement: false,
            }
        }
        let outer = box_at(4, 8.0);
        let middle = box_at(2, 4.0);
        let inner = box_at(9, 1.0);
        for volumes in [[outer, middle, inner], [inner, outer, middle], [middle, inner, outer]] {
            assert_eq!(nested_parent(&volumes, &inner), Some(2));
            assert_eq!(nested_parent(&volumes, &middle), Some(4));
            assert_eq!(nested_parent(&volumes, &outer), None);
        }
        let mesh = OpticalVolume { mesh: true, ..middle };
        assert_eq!(nested_parent(&[outer, mesh, inner], &inner), Some(4));
        assert_eq!(nested_parent(&[outer, mesh, inner], &mesh), None);
    }

    #[test]
    fn desktop_recovery_keeps_good_triangles_and_face_identity() -> Result<()> {
        let mut scene = single([128, 30, 0], Vec3::ZERO);
        let mesh = Arc::make_mut(&mut scene.meshes[0].mesh);
        mesh.triangles.extend([[0, 0, 1], [0, 1, 999]]);
        mesh.tri_face.extend([42, 42]);
        let cancel = CancelToken::default();
        assert!(lower_scene(&scene, Vec3::ZERO, 3, false, &mut [], &cancel).is_err());
        let (geometry, glass) =
            prepare_scene_geometry(&scene, &recovery_request(), JobOptions::default(), Workload::Standard, 3, &cancel, true, |_| Ok(()))?;
        assert_eq!(geometry.len(), 1);
        assert!(glass.is_empty());
        assert_eq!(geometry[0].occurrence, 1);
        assert_eq!(geometry[0].color, [srgb8_to_linear(128) as f32, srgb8_to_linear(30) as f32, 0.0, 0.0]);
        assert_eq!(scene.meshes[0].mesh.triangles.len(), 3);
        Ok(())
    }

    #[test]
    fn desktop_recovery_uses_independent_sheet_for_unclosed_optical_face() -> Result<()> {
        let mut scene = single([128, 30, 0], Vec3::ZERO);
        let body = &mut scene.meshes[0];
        let transmission = solidcraft_render::transmission::Transmission::new(Vec3::new(0.1, 0.2, 0.3), Some(2.0)).unwrap();
        let surface = OpaqueSurface::new(Vec3::ZERO, 0.0, 0.5, 1.5).unwrap();
        body.transmission = Some(transmission);
        body.surface = Some(surface);
        body.faces[0].transmission = Some(transmission);
        body.faces[0].surface = Some(surface);
        let cancel = CancelToken::default();
        let (geometry, glass) =
            prepare_scene_geometry(&scene, &recovery_request(), JobOptions::default(), Workload::Standard, 1, &cancel, true, |_| Ok(()))?;
        assert_eq!(geometry.len(), 1);
        assert!(glass.is_empty());
        assert_eq!(geometry[0].optics_or_coat, [0.2, 0.4, 0.6, -1.5]);
        cancel.cancel();
        let error = prepare_scene_geometry(&scene, &recovery_request(), JobOptions::default(), Workload::Standard, 1, &cancel, true, |_| Ok(()))
            .err()
            .unwrap();
        assert_eq!(error.code, ErrorCode::Cancelled);
        Ok(())
    }

    #[test]
    fn desktop_recovery_isolates_crossed_shell_pair() -> Result<()> {
        fn shell(x: f64) -> ProductMesh {
            let p = [[-4., -4., -2.], [4., -4., -2.], [4., 4., -2.], [-4., 4., -2.], [-4., -4., 2.], [4., -4., 2.], [4., 4., 2.], [-4., 4., 2.]]
                .map(|[a, b, c]| Vec3::new(a + x, b, c));
            let mut mesh = Mesh::default();
            for f in
                [[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]]
            {
                let [a, b, c] = f.map(|i| p[i]);
                let (ab, bc, ca) = ((a + b) * 0.5, (b + c) * 0.5, (c + a) * 0.5);
                for vertices in [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]] {
                    let i = mesh.positions.len() as u32;
                    mesh.positions.extend(vertices);
                    mesh.triangles.push([i, i + 1, i + 2]);
                    mesh.tri_face.push(0);
                }
            }
            ProductMesh {
                name: format!("Shell {x}"),
                mesh: Arc::new(mesh),
                color: [180; 3],
                opacity: 1.0,
                surface: Some(OpaqueSurface::new(Vec3::ZERO, 0.0, 0.5, 1.5).unwrap()),
                transmission: Some(solidcraft_render::transmission::Transmission::new(Vec3::new(0.1, 0.2, 0.3), None).unwrap()),
                faces: vec![],
            }
        }
        let scene = ProductScene { meshes: vec![shell(-2.0), shell(2.0), shell(18.0)], bounds: Aabb3::EMPTY };
        let request = recovery_request();
        let options: JobOptions = serde_json::from_value(serde_json::json!({"samples":8,"max_depth":8})).unwrap();
        let cancel = CancelToken::default();
        assert!(prepare_scene_geometry(&scene, &request, options, Workload::TiledFinal, 144, &cancel, false, |_| Ok(())).is_err());
        let (geometry, glass) = prepare_scene_geometry(&scene, &request, options, Workload::TiledFinal, 144, &cancel, true, |_| Ok(()))?;
        assert_eq!(geometry.len(), 144);
        assert_eq!(glass.len(), 1);
        assert_eq!(glass[0].body, 2);
        for triangle in geometry {
            if triangle.occurrence == 3 {
                assert!(triangle.optics_or_coat[3] > 0.0 && triangle.brush[0] > 0.0);
            } else {
                assert_eq!(triangle.optics_or_coat[3], -1.5);
                assert_eq!(triangle.brush, [0.0; 4]);
            }
        }
        // A late defect in each of two independent shells must not
        // duplicate earlier faces or downgrade the third certified body.
        let mut damaged = ProductScene { meshes: vec![shell(-18.0), shell(0.0), shell(18.0)], bounds: Aabb3::EMPTY };
        for body in &mut damaged.meshes[..2] {
            let mesh = Arc::make_mut(&mut body.mesh);
            mesh.triangles[47] = [0, 0, 0];
        }
        assert!(prepare_scene_geometry(&damaged, &request, options, Workload::TiledFinal, 144, &cancel, false, |_| Ok(())).is_err());
        let (repaired, retained) = prepare_scene_geometry(&damaged, &request, options, Workload::TiledFinal, 144, &cancel, true, |_| Ok(()))?;
        assert_eq!(retained.iter().map(|g| g.body).collect::<Vec<_>>(), [2]);
        assert_eq!(repaired.len(), 142);
        for id in [1, 2] {
            assert_eq!(repaired.iter().filter(|t| t.occurrence == id && t.optics_or_coat[3] < 0.0).count(), 47);
        }
        assert_eq!(repaired.iter().filter(|t| t.occurrence == 3 && t.brush[0] > 0.0).count(), 48);
        // The same mesh profile admits actual containment, with an explicit
        // parent occurrence in both the CPU descriptor and packed triangle.
        let mut outer = shell(0.0);
        let mut inner = shell(0.0);
        for p in &mut Arc::make_mut(&mut outer.mesh).positions {
            *p = Vec3::new(2.0 * p.x + 0.5 * p.z, 2.0 * p.y, 2.0 * p.z);
        }
        for p in &mut Arc::make_mut(&mut inner.mesh).positions {
            *p = Vec3::new(p.x + 0.25 * p.z, p.y, p.z);
        }
        let nested = ProductScene { meshes: vec![inner, outer, shell(18.0)], bounds: Aabb3::EMPTY };
        let strict = prepare_scene_geometry(&nested, &request, options, Workload::TiledFinal, 144, &cancel, false, |_| Ok(()));
        if strict_mesh_containment() {
            let (triangles, volumes) = strict?;
            assert_eq!(volumes.len(), 3);
            assert_eq!(volumes.iter().find(|g| g.body == 0).unwrap().certified_mesh_parent, Some(1));
            assert!(triangles.iter().all(|t| t.optics_or_coat[3] > 0.0 && t.brush[1] == if t.occurrence == 1 { 2.0 } else { 0.0 }));
        } else {
            assert!(strict.is_err());
        }
        let (geometry, glass) = prepare_scene_geometry(&nested, &request, options, Workload::TiledFinal, 144, &cancel, true, |_| Ok(()))?;
        assert_eq!(glass.len(), 3);
        assert_eq!(glass.iter().find(|g| g.body == 0).unwrap().certified_mesh_parent, Some(1));
        assert!(glass.iter().filter(|g| g.body != 0).all(|g| g.certified_mesh_parent.is_none()));
        assert!(geometry.iter().all(|t| t.optics_or_coat[3] > 0.0 && t.brush[0] > 0.0 && t.brush[1] == if t.occurrence == 1 { 2.0 } else { 0.0 }));
        Ok(())
    }

    #[test]
    fn desktop_recovery_all_degenerate_scene_has_only_invisible_leaf() -> Result<()> {
        let mut scene = single([128, 30, 0], Vec3::ZERO);
        Arc::make_mut(&mut scene.meshes[0].mesh).triangles[0] = [0, 0, 0];
        let (geometry, glass) =
            prepare_scene_geometry(&scene, &recovery_request(), JobOptions::default(), Workload::Standard, 1, &CancelToken::default(), true, |_| {
                Ok(())
            })?;
        assert!(glass.is_empty());
        assert_eq!(geometry.len(), 1);
        assert_eq!(geometry[0].vertices, [[0.0; 3]; 3]);
        assert_eq!(geometry[0].optics_or_coat, [0.0; 4]);
        Ok(())
    }

    #[test]
    fn captured_gpu_cancellation_preserves_the_typed_error_only() {
        let cancel = CancelToken::default();
        cancel.cancel();
        let error = cancel.check().unwrap_err();
        assert_eq!(core_setup_error(Box::new(error.clone())), error);
        assert_eq!(core_setup_error("cancelled".into()).code, ErrorCode::HostUnavailable);
    }

    #[test]
    fn captured_host_reservation_failure_preserves_the_memory_domain() {
        // Capacity overflow is deterministic and never allocates.
        let failure = Vec::<u8>::new().try_reserve_exact(usize::MAX).unwrap_err();
        let job = core_setup_error(Box::new(failure));
        assert_eq!(job.code, ErrorCode::AllocationFailed);
        assert!(job.to_string().contains("host memory"));
        assert!(!job.to_string().contains("GPU"));
        let text = std::io::Error::other("could not reserve host memory");
        assert_eq!(core_setup_error(Box::new(text)).code, ErrorCode::HostUnavailable);
    }

    #[test]
    fn captured_gpu_allocation_failure_is_job_local() {
        let oom = wgpu::Error::OutOfMemory { source: std::io::Error::other("allocation refused").into() };
        assert_eq!(core_setup_error(Box::new(oom)).code, ErrorCode::AllocationFailed);
        let unrelated = std::io::Error::other("unrelated device error");
        assert_eq!(core_setup_error(Box::new(unrelated)).code, ErrorCode::HostUnavailable);
    }

    #[test]
    fn captured_face_overrides_keep_identity_and_rebase_from_world_once() -> Result<()> {
        let origin = Vec3::new(1.0e8, -1.0e8, 1.0e6);
        let scene = single([128, 30, 0], origin);
        let got = lower_scene(&scene, origin, 1, false, &mut [], &CancelToken::default())?;
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].vertices, [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        assert_eq!(got[0].color, [srgb8_to_linear(128) as f32, srgb8_to_linear(30) as f32, 0.0, 0.0]);
        assert_eq!(got[0].occurrence, 1);
        Ok(())
    }
    #[test]
    fn refuses_unsupported_and_cancels_without_building_triangles() -> Result<()> {
        let mut scene = single([255, 0, 0], Vec3::ZERO);
        scene.meshes[0].faces[0].opacity = 0.5;
        let err =
            lower_scene(&scene, Vec3::ZERO, 1, false, &mut [], &CancelToken::default()).err().ok_or_else(|| invalid("alpha was not rejected"))?;
        assert_eq!(err.code, ErrorCode::InvalidScene);
        let token = CancelToken::default();
        token.cancel();
        let err = lower_scene(&scene, Vec3::ZERO, 1, false, &mut [], &token).err().ok_or_else(|| invalid("cancel was not observed"))?;
        assert_eq!(err.code, ErrorCode::Cancelled);
        Ok(())
    }
}
