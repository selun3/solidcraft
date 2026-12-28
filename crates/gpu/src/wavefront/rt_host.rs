//! Optional Vulkan traversal for the isolated full-image benchmark.
//! Keep the original buffers and shader available for a setup fallback.
use super::{Device, Pipelines, Result, TRIANGLE_BYTES, finish_setup_scopes, rt_bounds, rt_shader};
use solidcraft_render::job::PreparedTraversal;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use wgpu as w;

#[path = "rt_vram.rs"]
mod rt_vram;

const MAX_TRIANGLES: u32 = 262_144;
static TOKEN: OnceLock<w::ExperimentalFeatures> = OnceLock::new();

/// Supply wgpu's explicit experimental opt-in before opening the benchmark
/// device. This cannot enable features on an existing device. Ordinary app
/// and CLI launches do not register a token.
#[doc(hidden)]
pub fn enable_experimental_rt(token: w::ExperimentalFeatures) -> bool {
    token.is_enabled() && TOKEN.set(token).is_ok()
}

fn diagnostics() -> bool {
    std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some()
}

pub(super) fn fallback(reason: &dyn std::fmt::Display) {
    if diagnostics() {
        eprintln!("PERF_ROUTE,rt_fallback,{reason}");
    }
}

fn negotiated(mut limits: w::Limits, caps: &w::Limits, mode: Mode) -> Option<w::Limits> {
    // wgpu validates the unindexed vertex count against this limit.
    let requested = if mode == Mode::Budget {
        // Never need more query vertices than the packed binding can address.
        let triangles = limits.max_storage_buffer_binding_size / TRIANGLE_BYTES;
        triangles.saturating_mul(3).min(u64::from(u32::MAX)) as u32
    } else {
        3 * MAX_TRIANGLES
    };
    limits.max_blas_primitive_count = requested.min(caps.max_blas_primitive_count);
    limits.max_blas_geometry_count = 1;
    limits.max_tlas_instance_count = 1;
    limits.max_acceleration_structures_per_shader_stage = 1;
    limits.max_buffers_and_acceleration_structures_per_shader_stage =
        limits.max_buffers_and_acceleration_structures_per_shader_stage.max(limits.max_storage_buffers_per_shader_stage + 3);
    (limits.max_blas_primitive_count >= 3 && limits.check_limits(caps)).then_some(limits)
}

// Reserve the caller's adapter for ordinary Penumbra. Even a failed
// request_device consumes an adapter under WebGPU's single-use contract.
// A separate listing through pick_path preserves the platform's Vulkan
// startup and lifetime guards. With DEBUG the list is cached (#18368),
// so another selection would only clone an existing handle.
fn dedicated<A, T>(
    original: &w::AdapterInfo,
    flags: w::InstanceFlags,
    select: impl FnOnce() -> Option<(A, w::AdapterInfo)>,
    open: impl FnOnce(A) -> Result<T>,
) -> Result<T> {
    if flags.contains(w::InstanceFlags::DEBUG) || original.device_pci_bus_id.is_empty() {
        return Err("cannot identify a fresh RT adapter".into());
    }
    let (fresh, info) = select().ok_or("RT adapter no longer available")?;
    if info != *original {
        return Err("RT adapter changed".into());
    }
    open(fresh)
}

pub(super) fn request(adapter: &w::Adapter, limits: &w::Limits, required: w::Features, mode: Mode) -> Option<(w::Device, w::Queue)> {
    if std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_RT").is_none_or(|v| v != "1") {
        return None;
    }
    let Some(&token) = TOKEN.get() else {
        fallback(&"no benchmark token");
        return None;
    };
    let features = required | w::Features::EXPERIMENTAL_RAY_QUERY;
    if adapter.get_info().backend != w::Backend::Vulkan || !adapter.features().contains(features) {
        fallback(&"unsupported adapter");
        return None;
    }
    if negotiated(limits.clone(), &adapter.limits(), mode).is_none() {
        fallback(&"adapter limits");
        return None;
    }
    let info = adapter.get_info();
    let flags = w::InstanceDescriptor::new_without_display_handle_from_env().flags;
    let select = || {
        let policy = crate::env::policy().ok()?;
        let (fresh, _) = solidcraft_viewport_gpu::select::pick_path(policy, |candidate| candidate == &info)?;
        let current = fresh.get_info();
        Some((fresh, current))
    };
    let open = |fresh: w::Adapter| -> Result<_> {
        if !fresh.features().contains(features) {
            return Err("RT features changed".into());
        }
        let required_limits = negotiated(limits.clone(), &fresh.limits(), mode).ok_or("adapter limits")?;
        Ok(pollster::block_on(fresh.request_device(&w::DeviceDescriptor {
            label: Some("Penumbra experimental Vulkan queries"),
            required_limits,
            required_features: features,
            experimental_features: token,
            ..Default::default()
        }))?)
    };
    match dedicated(&info, flags, select, open) {
        Ok(pair) => Some(pair),
        Err(error) => {
            fallback(&error);
            None
        }
    }
}

fn enabled(gpu: &Device) -> bool {
    gpu.tiled_final && gpu.device.features().contains(w::Features::EXPERIMENTAL_RAY_QUERY)
}

const BELOW_THRESHOLD: &str = "below automatic RT work threshold";
const AUTO_OPAQUE: u64 = 65_536;
const LEAF_CAMERA: &str = "leaf queries require a camera without optical volumes";
const MESH_CAMERA: &str = "requires optical mesh volumes and a known camera layout";

// A controlled comparison across distinct scene families. The ordinary
// application supplies no experimental token and cannot enter this path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Triangles,
    Leaves,
    Auto,
    Film,
    Budget,
}

impl Mode {
    pub(super) fn requested() -> Self {
        match std::env::var("SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES").as_deref() {
            Ok("budget") => Self::Budget,
            Ok("film") => Self::Film,
            Ok("auto") => Self::Auto,
            Ok("1") => Self::Leaves,
            _ => Self::Triangles,
        }
    }

    fn plan(self, recover: bool, incompatible: bool, triangles: u64, limit: u32, optics: impl Iterator<Item = usize>) -> Plan {
        let mut optics = optics.peekable();
        let leaves = match self {
            Self::Budget => {
                let leaves = optics.peek().is_none();
                // One box per packed node (at most one per triangle) or
                // three vertices per triangle. Do not rely on later recovery
                // reducing the bound. Decline rather than partially reserve.
                let cap = if leaves { limit } else { limit / 3 };
                if triangles > u64::from(cap) {
                    return Plan::Skip("RT input exceeds device capacity");
                }
                return match Plan::select_bounded(leaves, recover, incompatible, triangles, cap, optics) {
                    Plan::Candidate { leaves, bound } => Plan::BudgetFilm { leaves, bound },
                    other => other,
                };
            }
            Self::Leaves => true,
            Self::Triangles => false,
            Self::Auto | Self::Film => {
                // Use the source bound for both admission and setup. Never
                // choose opaque traversal for an uncertain optical capture.
                let opaque = optics.peek().is_none();
                let minimum = if opaque { AUTO_OPAQUE } else { 8_192 };
                if !incompatible && triangles < minimum {
                    if self == Self::Film && opaque && triangles >= 1024 {
                        return Plan::SmallFilm { triangles };
                    }
                    return Plan::Skip(BELOW_THRESHOLD);
                }
                opaque
            }
        };
        Plan::select(leaves, recover, incompatible, triangles, limit, optics)
    }
}

// Admission and setup use the same immutable device policy and source scene.
// Recovery can discard triangles or turn every volume into a sheet. The
// packed camera may veto a reservation, never upgrade an unbudgeted run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Plan {
    Disabled,
    SmallFilm { triangles: u64 },
    BudgetFilm { leaves: bool, bound: u64 },
    Skip(&'static str),
    Candidate { leaves: bool, bound: u64 },
}

impl Plan {
    pub(in super::super) fn for_scene(gpu: &Device, scene: &solidcraft_render::ProductScene, triangles: u64, fixture: bool) -> Self {
        if !enabled(gpu) {
            return Self::Disabled;
        }
        let optics = scene.meshes.iter().filter(|body| body.transmission.is_some()).map(|body| body.mesh.triangle_count());
        gpu.rt_mode.plan(gpu.recovers_scene(), gpu.threaded_bvh || fixture, triangles, gpu.device.limits().max_blas_primitive_count, optics)
    }

    fn select(leaves: bool, recover: bool, incompatible: bool, triangles: u64, limit: u32, optics: impl Iterator<Item = usize>) -> Self {
        let cap = if leaves { MAX_TRIANGLES } else { MAX_TRIANGLES.min(limit / 3) };
        Self::select_bounded(leaves, recover, incompatible, triangles, cap, optics)
    }

    fn select_bounded(leaves: bool, recover: bool, incompatible: bool, triangles: u64, cap: u32, optics: impl Iterator<Item = usize>) -> Self {
        if incompatible {
            return Self::Skip("incompatible traversal or fixture");
        }
        if triangles == 0 || (!recover && triangles > u64::from(cap)) {
            return Self::Skip("unsupported RT triangle count");
        }
        let mut mesh = false;
        for faces in optics {
            if leaves && !recover {
                return Self::Skip(LEAF_CAMERA);
            }
            if (13..=super::super::closed_mesh::AUDIT_MAX_FACES).contains(&faces) {
                mesh = true;
            } else if !recover {
                return Self::Skip(MESH_CAMERA);
            }
        }
        if !leaves && !mesh {
            return Self::Skip(MESH_CAMERA);
        }
        Self::Candidate { leaves, bound: triangles.min(u64::from(cap)) }
    }

    // Only the tiled executor knows the full number of primary samples.
    // The provisional route is uncharged and cannot issue a query until
    // both the full-film and mesh-density checks pass. The latter keeps
    // collections of simple boxes on ordinary traversal.
    fn extend_film(self, samples: u64, bodies: usize, opaque: impl FnOnce() -> bool) -> Option<Self> {
        if let Self::BudgetFilm { leaves, bound } = self {
            // Experimental work proxy. Amortize both a fixed setup and
            // construction proportional to input size. The existing film
            // planner must still fund the entire optional reservation.
            if bodies == 0
                || samples < 7_500_000_u64.checked_add(bound.checked_mul(16)?)?
                || (leaves && bodies as u64 > bound / 256)
                || leaves != opaque()
            {
                return None;
            }
            return Some(Self::Candidate { leaves, bound });
        }
        let Self::SmallFilm { triangles } = self else { return None };
        if samples < 7_500_000 || bodies == 0 || bodies as u64 > triangles / 256 || !opaque() {
            return None;
        }
        Some(Self::Candidate { leaves: true, bound: triangles })
    }

    pub(in super::super) fn film_extension(self, scene: &solidcraft_render::ProductScene, samples: u64) -> Option<Self> {
        self.extend_film(samples, scene.meshes.len(), || !scene.has_transmission())
    }

    pub(in super::super) fn check_vram(self, gpu: &Device, film: u64) -> Self {
        if gpu.rt_mode != Mode::Budget || self.reserve() == 0 {
            return self;
        }
        let free = rt_vram::available(&gpu.info);
        if diagnostics() {
            eprintln!("PERF_VRAM,free={free:?},film={film},optional={}", self.reserve());
        }
        self.with_available(film, free)
    }

    fn with_available(self, film: u64, free: Option<u64>) -> Self {
        match free {
            Some(bytes) if film.checked_add(self.reserve()).is_some_and(|need| need <= bytes) => self,
            Some(_) => Self::Skip("insufficient free VRAM for optional RT"),
            None => Self::Skip("optional RT VRAM telemetry unavailable"),
        }
    }

    pub(in super::super) fn reserve(self) -> u64 {
        // Packed vertices, upload, build scratch and both acceleration structures.
        match self {
            Self::Candidate { bound, .. } => (2 << 20) + 256 * bound,
            _ => 0,
        }
    }

    pub(super) fn route(self, packed: usize, camera: &[u8]) -> Option<bool> {
        use super::traversal_specialization::{rt_camera_eligible, rt_leaf_camera_eligible};
        let reason = match self {
            Self::Disabled => return None,
            Self::SmallFilm { .. } | Self::BudgetFilm { .. } => BELOW_THRESHOLD,
            Self::Skip(reason) => reason,
            Self::Candidate { bound, .. } if packed == 0 || packed as u64 > bound => "unsupported RT triangle count",
            Self::Candidate { leaves: true, .. } if !rt_leaf_camera_eligible(camera) => LEAF_CAMERA,
            Self::Candidate { leaves: false, .. } if !rt_camera_eligible(camera) => MESH_CAMERA,
            Self::Candidate { leaves, .. } => return Some(leaves),
        };
        fallback(&reason);
        None
    }
}

// Bound CPU work between cancellation checks, not the size of the scene.
// One block reads 576 KiB of packed triangles or 128 KiB of nodes.
pub(super) const PACK_BLOCK: usize = 4096;

fn vertices(geometry: &[u8], limit: u32, mut check: impl FnMut() -> Result<()>) -> Result<Vec<u8>> {
    let count = geometry.len() / TRIANGLE_BYTES as usize;
    if !geometry.len().is_multiple_of(TRIANGLE_BYTES as usize) || count == 0 || count > (limit / 3) as usize {
        return Err("unsupported RT triangle count".into());
    }
    let mut bytes = Vec::new();
    check()?;
    bytes.try_reserve_exact(count * 36)?;
    // Use the *packed* order, after the software BVH permutation. The
    // primitive index must still address the matching shading record.
    for (block, batch) in geometry.chunks(PACK_BLOCK * TRIANGLE_BYTES as usize).enumerate() {
        if block != 0 {
            check()?;
        }
        for tri in batch.chunks_exact(TRIANGLE_BYTES as usize) {
            for v in tri[..48].chunks_exact(16) {
                for word in v[..12].chunks_exact(4) {
                    if !f32::from_le_bytes(word.try_into()?).is_finite() {
                        return Err("nonfinite RT vertex".into());
                    }
                }
                bytes.extend_from_slice(&v[..12]);
            }
        }
    }
    Ok(bytes)
}

fn checked<T>(device: &w::Device, create: impl FnOnce() -> T) -> Result<T> {
    let internal = device.push_error_scope(w::ErrorFilter::Internal);
    let allocation = device.push_error_scope(w::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(w::ErrorFilter::Validation);
    let value = create();
    let result = finish_setup_scopes(validation, allocation);
    let driver_error = pollster::block_on(internal.pop());
    result?;
    if let Some(error) = driver_error {
        return Err(error.into());
    }
    Ok(value)
}

fn checked_setup<T>(gpu: &Device, create: impl FnOnce() -> T) -> Result<T> {
    gpu.ensure_available()?;
    let value = checked(&gpu.device, create)?;
    // A loss callback can run independently of the scoped API errors.
    gpu.ensure_available()?;
    Ok(value)
}

// Setup can retry on the ordinary pipeline before submission or after a
// confirmed fence. Once submit starts, even an error from its scopes can
// leave work in flight. Invalidate all Device clones before returning such
// an error to the fallback gate in core.rs, including on unwind.
fn submit_and_fence<T>(healthy: &AtomicBool, submit: impl FnOnce() -> Result<T>, wait: impl FnOnce(T) -> Result<w::PollStatus>) -> Result<()> {
    struct Pending<'a> {
        healthy: &'a AtomicBool,
        confirmed: bool,
    }
    impl Drop for Pending<'_> {
        fn drop(&mut self) {
            if !self.confirmed {
                self.healthy.store(false, Ordering::Release);
            }
        }
    }

    if !healthy.load(Ordering::Acquire) {
        return Err("RT device unavailable before submission".into());
    }
    let mut pending = Pending { healthy, confirmed: false };
    // Even if device loss races submit, wait for the returned index before
    // dropping the build inputs. A poll alone is not a completion receipt.
    if !wait(submit()?)?.wait_finished() {
        return Err("RT build fence not confirmed".into());
    }
    if !healthy.load(Ordering::Acquire) {
        return Err("RT device lost during build".into());
    }
    // Never set healthy to true: device loss may have raced the fence.
    pending.confirmed = true;
    Ok(())
}

fn submit_build<T>(
    healthy: &AtomicBool,
    check: impl Fn(&'static str) -> Result<()>,
    submit: impl FnOnce() -> Result<T>,
    wait: impl FnOnce(T) -> Result<w::PollStatus>,
) -> Result<()> {
    // Check outside the pending guard. Once submitted we must wait, even
    // when the user has cancelled. Cancelling by itself never retires a device.
    check("rt_submit")?;
    submit_and_fence(healthy, submit, wait)?;
    check("rt_pipelines")
}

// Bound the host copy between cancellation checks, not the size of the
// upload. Both traversal modes still record a single GPU copy.
const UPLOAD_BLOCK: usize = PACK_BLOCK * 36;

fn stage_upload(bytes: &[u8], mut check: impl FnMut() -> Result<()>, mut copy: impl FnMut(usize, &[u8])) -> Result<()> {
    for (i, chunk) in bytes.chunks(UPLOAD_BLOCK).enumerate() {
        check()?;
        copy(i * UPLOAD_BLOCK, chunk);
    }
    check()
}

// A mapped-at-creation BLAS_INPUT without MAP_WRITE leaves an implicit
// pending write on the queue until the next submit, even when setup is
// cancelled. Map the staging buffer directly and put the transfer in the
// build's command buffer. Dropping that command now drops both sides.
fn encode_upload(
    device: &w::Device,
    encoder: &mut w::CommandEncoder,
    dest: &w::Buffer,
    bytes: &[u8],
    check: impl FnMut() -> Result<()>,
) -> Result<()> {
    let size = u64::try_from(bytes.len())?;
    if size == 0 || !size.is_multiple_of(w::COPY_BUFFER_ALIGNMENT) || size != dest.size() {
        return Err("invalid RT geometry upload size".into());
    }
    let upload = device.create_buffer(&w::BufferDescriptor {
        label: Some("Penumbra query geometry upload"),
        size,
        usage: w::BufferUsages::MAP_WRITE | w::BufferUsages::COPY_SRC,
        mapped_at_creation: true,
    });
    let staged = {
        let mut view = upload.get_mapped_range_mut(..)?;
        stage_upload(bytes, check, |start, chunk| view.slice(start..start + chunk.len()).copy_from_slice(chunk))
    };
    upload.unmap();
    staged?;
    encoder.copy_buffer_to_buffer(&upload, 0, dest, 0, size);
    Ok(())
}

// CPU packing and shader specialization can outlive the earlier VRAM
// sample. Let cancellation win, then sample again before creating buffers.
fn before_rt_buffers(check: impl Fn(&'static str) -> Result<()>, refresh: impl FnOnce() -> Plan) -> Result<()> {
    check("rt_buffers")?;
    if let Plan::Skip(reason) = refresh() {
        return Err(reason.into());
    }
    Ok(())
}

fn build(gpu: &Device, candidate: Plan, bytes: &[u8], leaves: bool, check: impl Fn(&'static str) -> Result<()>) -> Result<w::Tlas> {
    let device = &gpu.device;
    let boxes = w::BlasAABBGeometrySizeDescriptor {
        primitive_count: u32::try_from(bytes.len() / 24)?,
        flags: w::AccelerationStructureGeometryFlags::empty(),
    };
    let triangles = w::BlasTriangleGeometrySizeDescriptor {
        vertex_format: w::VertexFormat::Float32x3,
        vertex_count: u32::try_from(bytes.len() / 12)?,
        index_format: None,
        index_count: None,
        flags: w::AccelerationStructureGeometryFlags::empty(),
    };
    before_rt_buffers(&check, || candidate.check_vram(gpu, 0))?;
    let (verts, blas, mut tlas) = checked_setup(gpu, || {
        let verts = device.create_buffer(&w::BufferDescriptor {
            label: Some("Penumbra packed query geometry"),
            size: bytes.len() as u64,
            usage: w::BufferUsages::BLAS_INPUT | w::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let blas = device.create_blas(
            &w::CreateBlasDescriptor {
                label: Some("Penumbra query geometry"),
                flags: w::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: w::AccelerationStructureUpdateMode::Build,
            },
            if leaves {
                w::BlasGeometrySizeDescriptors::AABBs { descriptors: vec![boxes.clone()] }
            } else {
                w::BlasGeometrySizeDescriptors::Triangles { descriptors: vec![triangles.clone()] }
            },
        );
        let tlas = device.create_tlas(&w::CreateTlasDescriptor {
            label: Some("Penumbra scene"),
            max_instances: 1,
            flags: w::AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: w::AccelerationStructureUpdateMode::Build,
        });
        (verts, blas, tlas)
    })?;
    tlas[0] = Some(w::TlasInstance::new(&blas, [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.], 0, 255));
    check("rt_commands")?;
    let commands = checked_setup(gpu, || -> Result<_> {
        let mut encoder = device.create_command_encoder(&Default::default());
        encode_upload(device, &mut encoder, &verts, bytes, || check("rt_upload"))?;
        let entry = w::BlasBuildEntry {
            blas: &blas,
            geometry: if leaves {
                w::BlasGeometries::AabbGeometries(vec![w::BlasAabbGeometry { size: &boxes, stride: 24, aabb_buffer: &verts, primitive_offset: 0 }])
            } else {
                w::BlasGeometries::TriangleGeometries(vec![w::BlasTriangleGeometry {
                    size: &triangles,
                    vertex_buffer: &verts,
                    first_vertex: 0,
                    vertex_stride: 12,
                    index_buffer: None,
                    first_index: None,
                    transform_buffer: None,
                    transform_buffer_offset: None,
                }])
            },
        };
        encoder.build_acceleration_structures([&entry], [&tlas]);
        Ok(encoder.finish())
    })??;
    submit_build(&gpu.healthy, check, || checked(device, || gpu.queue.submit([commands])), |submitted| wait_for_build(device, submitted))?;
    Ok(tlas)
}

fn wait_for_build(device: &w::Device, submitted: w::SubmissionIndex) -> Result<w::PollStatus> {
    Ok(device.poll(w::PollType::Wait { submission_index: Some(submitted), timeout: Some(Duration::from_secs(8)) })?)
}

pub(super) struct Prepared {
    pub(super) traversal: PreparedTraversal,
    pub(super) scene: w::Tlas,
    pub(super) fixed_leaf_meta: bool,
    pub(super) source: String,
    pub(super) pipelines: Arc<Pipelines>,
    pub(super) miss: bool,
}

fn query_inputs(
    geometry: &[u8],
    nodes: Option<&[u8]>,
    source: &str,
    bindings: u32,
    limit: u32,
    check: impl Fn(&'static str) -> Result<()>,
) -> Result<(String, Vec<u8>, PreparedTraversal)> {
    let triangles = geometry.len() / TRIANGLE_BYTES as usize;
    let unsupported = "unsupported shader variant";
    if let Some(tree) = nodes {
        let shader = rt_shader::compose_leaves(source, bindings).ok_or(unsupported)?;
        let bytes = rt_bounds::boxes(tree, triangles, limit, || check("rt_pack_bounds"))?;
        Ok((shader, bytes, PreparedTraversal::RayQueryLeaves))
    } else {
        let shader = rt_shader::compose(source, bindings).ok_or(unsupported)?;
        let bytes = vertices(geometry, limit, || check("rt_pack_vertices"))?;
        Ok((shader, bytes, PreparedTraversal::RayQueryTriangles))
    }
}

pub(super) fn prepare(
    gpu: &Device,
    geometry: &[u8],
    nodes: Option<&[u8]>,
    source: &str,
    bindings: u32,
    retain: bool,
    check: impl Fn(&'static str) -> Result<()> + Copy,
) -> Result<Prepared> {
    gpu.ensure_available()?;
    let start = Instant::now();
    let limit = gpu.device.limits().max_blas_primitive_count;
    let triangles = geometry.len() / TRIANGLE_BYTES as usize;
    if (gpu.rt_mode != Mode::Budget && triangles > MAX_TRIANGLES as usize) || !geometry.len().is_multiple_of(TRIANGLE_BYTES as usize) {
        return Err("unsupported RT triangle count".into());
    }
    // The full film was checked at admission. Recheck the incremental
    // charge before spending CPU time on optional geometry.
    let candidate = Plan::Candidate { leaves: nodes.is_some(), bound: triangles as u64 };
    if let Plan::Skip(reason) = candidate.check_vram(gpu, 0) {
        return Err(reason.into());
    }
    let (source, bytes, traversal) = query_inputs(geometry, nodes, source, bindings, limit, check)?;
    let (source, fixed_leaf_meta) = if nodes.is_some()
        && (matches!(gpu.rt_mode, Mode::Film | Mode::Budget) || std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_RT_FIXED_META").is_some_and(|v| v == "1"))
        && let Some(specialized) = rt_shader::fixed_leaf_meta(&source)
    {
        (specialized, true)
    } else {
        (source, false)
    };
    if matches!(gpu.rt_mode, Mode::Film | Mode::Budget) && nodes.is_some() && !fixed_leaf_meta {
        return Err("unavailable fixed replay for film RT".into());
    }
    let scene = build(gpu, candidate, &bytes, nodes.is_some(), check)?;
    let build_us = start.elapsed().as_micros();
    let cached = if retain { gpu.pipelines.lookup(&source, bindings) } else { None };
    let miss = cached.is_none();
    let pipelines = match cached {
        Some(pipeline) => pipeline,
        None => Arc::new(checked_setup(gpu, || {
            Pipelines::new(&gpu.device, &source, bindings, true, |stage| {
                check(stage)?;
                gpu.ensure_available()
            })
        })??),
    };
    gpu.ensure_available()?;
    check("rt_ready")?;
    if diagnostics() {
        if fixed_leaf_meta {
            eprintln!("PERF_ROUTE,leaf_fixed_meta");
        }
        let traversal = if nodes.is_some() { "leaves" } else { "triangles" };
        eprintln!(
            "PERF_ROUTE,rt_query,triangles={triangles},pack_build_fence_us={build_us},setup_us={},traversal={traversal}",
            start.elapsed().as_micros()
        );
    }
    Ok(Prepared { scene, traversal, fixed_leaf_meta, source, pipelines, miss })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rt_budget_requires_an_affordable_film_and_a_device_upper_bound() {
        let n = 300_000_u32;
        let film = Mode::Budget.plan(false, false, n.into(), n, [].into_iter());
        assert_eq!(film.reserve(), 0);
        assert!(film.route(n as usize, &[]).is_none());
        let work = 7_500_000 + u64::from(n) * 16;
        assert!(film.extend_film(work - 1, 1, || true).is_none());
        assert!(film.extend_film(work, 1, || false).is_none());
        assert!(film.extend_film(work, 5000, || true).is_none());
        let candidate = film.extend_film(work, 1, || true).unwrap();
        assert_eq!(candidate.reserve(), (2 << 20) + u64::from(n) * 256);
        assert!(candidate.route(n as usize + 1, &[]).is_none());
        for recover in [true, false] {
            assert!(matches!(Mode::Budget.plan(recover, false, n.into(), n - 1, [].into_iter()), Plan::Skip(_)));
            assert!(matches!(Mode::Budget.plan(recover, false, n.into(), 3 * n - 1, [4096].into_iter()), Plan::Skip(_)));
        }
        let glass = Mode::Budget.plan(false, false, n.into(), 3 * n, [4096].into_iter());
        assert_eq!(glass.reserve(), 0);
        assert_eq!(glass.extend_film(work, 3, || false), Some(Plan::Candidate { leaves: false, bound: n.into() }));
        assert!(glass.extend_film(work, 3, || true).is_none());
        assert!(matches!(Mode::Budget.plan(false, true, 4096, u32::MAX, [].into_iter()), Plan::Skip(_)));
        assert!(matches!(Mode::Budget.plan(false, false, 4096, u32::MAX, [12].into_iter()), Plan::Skip(_)));
        assert!(matches!(Mode::Film.plan(false, false, n.into(), u32::MAX, [].into_iter()), Plan::Skip(_)));
    }

    #[test]
    fn rt_auto_film_extension_is_only_for_an_unreserved_opaque_film() {
        let plan = |n| Mode::Film.plan(false, false, n, u32::MAX, [].into_iter());
        let below = plan(4096);
        assert_eq!(below.reserve(), 0);
        assert_eq!(below.route(4096, &[0; 8256]), None);
        let extension = below.extend_film(7_500_000, 1, || true).unwrap();
        assert_eq!(extension, Plan::Candidate { leaves: true, bound: 4096 });
        assert_eq!(extension.reserve(), (2 << 20) + 4096 * 256);
        assert!(below.extend_film(7_500_000, 1, || false).is_none());
        assert!(plan(1822).extend_film(7_500_000, 4, || true).is_some());
        assert!(plan(1536).extend_film(7_500_000, 128, || panic!("box assembly")).is_none());
        assert!(below.extend_film(7_499_999, 1, || panic!("too small")).is_none());
        assert!(below.extend_film(7_500_000, 0, || panic!("empty")).is_none());
        for base in [
            Plan::Disabled,
            Plan::Skip(LEAF_CAMERA),
            Plan::Skip(MESH_CAMERA),
            extension,
            plan(1023),
            plan(65536),
            Mode::Auto.plan(false, false, 4096, u32::MAX, [].into_iter()),
            Mode::Film.plan(false, true, 4096, u32::MAX, [].into_iter()),
            Mode::Film.plan(false, false, 4096, u32::MAX, [4096].into_iter()),
        ] {
            assert!(base.extend_film(7_500_000, 1, || panic!("unexpected upgrade")).is_none());
        }
        for (n, mesh) in [(65536, None), (8192, Some(8192)), (98_304, Some(12))] {
            let ordinary = Mode::Auto.plan(false, false, n, u32::MAX, mesh.into_iter());
            assert_eq!(ordinary, Mode::Film.plan(false, false, n, u32::MAX, mesh.into_iter()));
        }
    }

    #[test]
    fn rt_auto_chooses_by_source_class_before_any_reservation() {
        let auto = |n, faces: Option<usize>| Mode::Auto.plan(false, false, n, u32::MAX, faces.into_iter());
        let below = Plan::Skip("below automatic RT work threshold");
        assert_eq!(auto(65_535, None), below);
        assert_eq!(auto(8_191, Some(7820)), below);
        assert_eq!(below.reserve(), 0);
        assert_eq!(auto(65_536, None), Plan::Candidate { leaves: true, bound: 65_536 });
        assert_eq!(auto(8_192, Some(7820)), Plan::Candidate { leaves: false, bound: 8_192 });
        assert_eq!(auto(98_304, Some(1800)), Plan::Candidate { leaves: false, bound: 98_304 });
        assert_eq!(auto(98_304, Some(12)), Plan::Skip(MESH_CAMERA));
        assert_eq!(auto(300_000, None).reserve(), 0);
    }

    #[test]
    fn rt_auto_keeps_existing_vetoes_and_manual_probes() {
        assert_eq!(Mode::Auto.plan(false, true, 12, u32::MAX, [].into_iter()), Plan::Skip("incompatible traversal or fixture"));
        assert_eq!(Mode::Auto.plan(false, false, 8192, 24575, [7200].into_iter()).reserve(), 0);
        assert_eq!(Mode::Auto.plan(false, false, 8192, u32::MAX, [12, 1800].into_iter()).reserve(), 0);
        assert_eq!(Mode::Auto.plan(true, false, 98_304, u32::MAX, [12].into_iter()).reserve(), 0);
        assert!(Mode::Leaves.plan(false, false, 12, u32::MAX, [].into_iter()).reserve() > 0);
        assert!(Mode::Triangles.plan(false, false, 1800, u32::MAX, [1800].into_iter()).reserve() > 0);
    }

    #[test]
    fn rt_admission_never_charges_or_upgrades_a_known_fallback() {
        let camera = [0; 8256]; // packed opaque camera
        for plan in [
            Plan::Disabled,
            Plan::select(false, false, false, 98_304, u32::MAX, [].into_iter()),
            Plan::select(true, false, false, 1722, u32::MAX, [1722].into_iter()),
            Plan::select(true, true, true, 98_304, u32::MAX, [].into_iter()),
            Plan::select(false, false, false, 48, u32::MAX, [12, 36].into_iter()),
            Plan::select(false, true, false, 12, u32::MAX, [12].into_iter()),
            Plan::select(false, false, false, 36, 107, [36].into_iter()),
            Plan::select(true, false, false, u64::from(MAX_TRIANGLES) + 1, u32::MAX, [].into_iter()),
        ] {
            assert_eq!(plan.reserve(), 0);
            assert_eq!(plan.route(1, &camera), None);
        }
    }

    #[test]
    fn rt_admission_covers_every_accepted_packed_triangle() {
        let mut camera = [0; 8256];
        let leaves = Plan::select(true, false, false, 98_304, u32::MAX, [].into_iter());
        assert_eq!(leaves.reserve(), 27_262_976);
        assert_eq!(leaves.route(98_304, &camera), Some(true));
        assert_eq!(leaves.route(98_305, &camera), None);
        // Desktop recovery can drop invalid triangles and all optical volumes.
        let recovered = Plan::select(true, true, false, u64::MAX, u32::MAX, [1722].into_iter());
        assert_eq!(recovered.reserve(), (2 << 20) + 256 * u64::from(MAX_TRIANGLES));
        assert_eq!(recovered.route(1722, &camera), Some(true));
        let shells = Plan::select(false, true, false, 1734, 3 * 1722, [12, 1722].into_iter());
        assert_eq!(shells.reserve(), 2_537_984);
        assert_eq!(shells.route(1722, &camera), None);
        camera[128] = 1;
        camera[136] = 1;
        assert_eq!(recovered.route(1722, &camera), None);
        assert_eq!(shells.route(1722, &camera), Some(false));
        assert_eq!(shells.route(1723, &camera), None);
        assert_eq!(shells.route(1722, &camera[..8255]), None);
    }

    #[test]
    fn rt_dedicated_request_leaves_the_selected_handle_unused_on_error() {
        let mut info = w::AdapterInfo::new(w::DeviceType::DiscreteGpu, w::Backend::Vulkan);
        info.device_pci_bus_id = "0000:03:00.0".into();
        let mut requests = Vec::new();
        let open = |handle: u32| -> Result<()> {
            requests.push(handle);
            Err("request failed".into())
        };
        let result = dedicated(&info, w::InstanceFlags::empty(), || Some((2, info.clone())), open);
        assert_eq!(result.unwrap_err().to_string(), "request failed");
        assert_eq!(requests, [2]);
        let ok = dedicated(&info, w::InstanceFlags::empty(), || Some((3, info.clone())), Ok);
        assert_eq!(ok.unwrap(), 3);
    }

    #[test]
    fn rt_dedicated_request_refuses_cached_unknown_or_different_adapters() {
        let mut info = w::AdapterInfo::new(w::DeviceType::DiscreteGpu, w::Backend::Vulkan);
        let never = || -> Option<((), w::AdapterInfo)> { panic!("no enumeration") };
        let no_open = |()| -> Result<()> { panic!("no request") };
        let ordinary = w::InstanceFlags::empty();
        assert!(dedicated(&info, ordinary, never, no_open).is_err());
        info.device_pci_bus_id = "0000:03:00.0".into();
        assert!(dedicated(&info, w::InstanceFlags::DEBUG, never, no_open).is_err());
        assert!(dedicated(&info, ordinary, || None, no_open).is_err());
        let mut other = info.clone();
        other.device_pci_bus_id = "0000:08:00.0".into();
        assert!(dedicated(&info, ordinary, || Some(((), other)), no_open).is_err());
    }

    #[test]
    fn rt_cancelled_build_never_abandons_a_submitted_fence() {
        use solidcraft_render::job::{CancelToken, ErrorCode, JobError};
        for before in [true, false] {
            let token = CancelToken::default();
            let healthy = AtomicBool::new(true);
            let mut waited = None;
            if before {
                token.cancel();
            }
            let error = submit_build(
                &healthy,
                |_| token.check().map_err(Into::into),
                || {
                    assert!(!before);
                    token.cancel();
                    Ok(42)
                },
                |index| {
                    waited = Some(index);
                    Ok(w::PollStatus::WaitSucceeded)
                },
            )
            .unwrap_err();
            assert_eq!(error.downcast_ref::<JobError>().unwrap().code, ErrorCode::Cancelled);
            assert_eq!(waited, (!before).then_some(42));
            assert!(healthy.load(Ordering::Acquire));
        }
    }

    #[test]
    fn rt_cancellation_cannot_hide_a_failed_fence_from_the_device() {
        let token = solidcraft_render::job::CancelToken::default();
        let healthy = AtomicBool::new(true);
        let result = submit_build(
            &healthy,
            |_| token.check().map_err(Into::into),
            || Ok(()),
            |()| {
                token.cancel();
                Err("fence lost".into())
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "fence lost");
        assert!(!healthy.load(Ordering::Acquire));
    }

    #[test]
    fn rt_failed_submission_or_fence_disables_fallback() {
        let healthy = AtomicBool::new(true);
        let err = submit_and_fence(&healthy, || Err("submit".into()), |_: ()| panic!("no submission to wait on")).unwrap_err();
        assert_eq!(err.to_string(), "submit");
        assert!(!healthy.load(Ordering::Acquire));

        let healthy = AtomicBool::new(true);
        let err = submit_and_fence(
            &healthy,
            || Ok(42),
            |index| {
                assert_eq!(index, 42);
                Err("poll timeout".into())
            },
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "poll timeout");
        assert!(!healthy.load(Ordering::Acquire));
    }

    #[test]
    fn rt_completed_fence_preserves_device_health() {
        let healthy = AtomicBool::new(true);
        for status in [w::PollStatus::QueueEmpty, w::PollStatus::WaitSucceeded] {
            submit_and_fence(&healthy, || Ok(()), |()| Ok(status)).unwrap();
            assert!(healthy.load(Ordering::Acquire));
        }
    }

    #[test]
    fn rt_poll_without_a_completion_receipt_retires_device() {
        let healthy = AtomicBool::new(true);
        assert!(submit_and_fence(&healthy, || Ok(()), |()| Ok(w::PollStatus::Poll)).is_err());
        assert!(!healthy.load(Ordering::Acquire));
        assert!(submit_and_fence(&healthy, || -> Result<()> { panic!("submitted on retired device") }, |()| panic!("no wait")).is_err());
    }

    #[test]
    fn rt_loss_during_submit_still_waits_and_refuses_the_result() {
        let healthy = Arc::new(AtomicBool::new(true));
        let callback = healthy.clone();
        let mut waited = None;
        let result = submit_and_fence(
            &healthy,
            || {
                callback.store(false, Ordering::Release);
                Ok(42)
            },
            |index| {
                waited = Some(index);
                Ok(w::PollStatus::WaitSucceeded)
            },
        );
        assert_eq!(waited, Some(42));
        assert!(result.is_err());
        assert!(!healthy.load(Ordering::Acquire));
    }

    #[cfg(panic = "unwind")]
    #[test]
    fn rt_unwind_before_completion_retires_all_views() {
        for during_wait in [false, true] {
            let healthy = Arc::new(AtomicBool::new(true));
            let view = healthy.clone();
            let result = std::panic::catch_unwind(|| {
                submit_and_fence(
                    &healthy,
                    || {
                        assert!(during_wait, "injected submit failure");
                        Ok(())
                    },
                    |()| panic!("injected wait failure"),
                )
            });
            assert!(result.is_err());
            assert!(!view.load(Ordering::Acquire));
        }
    }

    #[test]
    fn rt_upload_checks_before_each_block_and_before_recording() {
        let bytes: Vec<_> = (0..2 * UPLOAD_BLOCK + 24).map(|i| (i % 251) as u8).collect();
        for stop in 0..=4 {
            let mut out = vec![0; bytes.len()];
            let mut checks = 0;
            let result = stage_upload(
                &bytes,
                || {
                    checks += 1;
                    if checks == stop {
                        return Err("cancelled".into());
                    }
                    Ok(())
                },
                |start, chunk| out[start..start + chunk.len()].copy_from_slice(chunk),
            );
            assert_eq!(result.is_ok(), stop == 0);
            assert_eq!(checks, if stop == 0 { 4 } else { stop });
            let n = if stop == 0 { bytes.len() } else { ((stop - 1) * UPLOAD_BLOCK).min(bytes.len()) };
            assert_eq!(out[..n], bytes[..n]);
            assert!(out[n..].iter().all(|&b| b == 0));
        }
    }

    #[test]
    #[ignore = "requires an isolated native GPU queue"]
    fn rt_discarded_upload_is_not_part_of_the_next_submission() -> Result<()> {
        // Read the same destination after a dropped command and then after
        // a real upload. Exercise one AABB and one triangle without RT features.
        let gpu = Device::open_tiled_final()?;
        let device = &gpu.device;
        for size in [24, 36, UPLOAD_BLOCK as u64 + 36] {
            let buffer = |usage| device.create_buffer(&w::BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
            let dest = buffer(w::BufferUsages::COPY_DST | w::BufferUsages::COPY_SRC);
            let read = buffer(w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ);
            let bytes = vec![0x47; size as usize];
            let mut dropped = device.create_command_encoder(&Default::default());
            assert!(encode_upload(device, &mut dropped, &dest, &bytes[1..], || Ok(())).is_err());
            encode_upload(device, &mut dropped, &dest, &bytes, || Ok(()))?;
            drop(dropped.finish());
            for upload in [false, true] {
                let mut encoder = device.create_command_encoder(&Default::default());
                if !upload {
                    // Submit this same encoder after cancellation. Even the
                    // already staged prefix must be absent from the queue.
                    let mut checks = 0;
                    let result = encode_upload(device, &mut encoder, &dest, &bytes, || {
                        checks += 1;
                        if checks == 2 {
                            return Err("cancelled upload".into());
                        }
                        Ok(())
                    });
                    assert_eq!(result.unwrap_err().to_string(), "cancelled upload");
                } else {
                    encode_upload(device, &mut encoder, &dest, &bytes, || Ok(()))?;
                }
                encoder.copy_buffer_to_buffer(&dest, 0, &read, 0, size);
                let submitted = gpu.queue.submit([encoder.finish()]);
                let (tx, rx) = std::sync::mpsc::channel();
                read.slice(..).map_async(w::MapMode::Read, move |r| {
                    let _ = tx.send(r);
                });
                assert!(wait_for_build(device, submitted)?.wait_finished());
                rx.recv_timeout(Duration::from_secs(5))??;
                assert_eq!(&*read.slice(..).get_mapped_range()?, vec![if upload { 0x47 } else { 0 }; size as usize]);
                read.unmap();
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires an isolated native GPU queue"]
    fn rt_destroyed_device_rejects_build_and_both_views() -> Result<()> {
        // Use the ordinary device and a marker submission. Exercise the
        // actual loss callback and fence without requesting experimental
        // features or inducing a fault in the graphics driver.
        let gpu = Device::open_tiled_final()?;
        let view = gpu.strict_view();
        // An invalid descriptor is caught before submission. The scope must
        // absorb it, leaving the shared device usable for the marker.
        let rejected = checked_setup(&gpu, || {
            gpu.device.create_buffer(&w::BufferDescriptor {
                label: Some("invalid setup witness"),
                size: 4,
                usage: w::BufferUsages::empty(),
                mapped_at_creation: false,
            })
        });
        assert!(rejected.is_err());
        assert!(gpu.available() && view.available());
        let result = submit_and_fence(
            &gpu.healthy,
            || checked(&gpu.device, || gpu.queue.submit([])),
            |index| {
                view.device.destroy();
                let status = wait_for_build(&gpu.device, index)?;
                assert!(status.wait_finished());
                assert!(!view.available());
                Ok(status)
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "RT device lost during build");
        assert!(!gpu.available());
        assert!(checked_setup::<()>(&view, || panic!("setup on retired device")).is_err());
        Ok(())
    }

    #[test]
    fn rt_packing_stops_before_reading_the_next_block() {
        use solidcraft_render::job::{CancelToken, ErrorCode, JobError};
        let count = PACK_BLOCK + 1;
        let mut geometry = vec![0; count * TRIANGLE_BYTES as usize];
        let mut tree = vec![0; count * 32];
        for (i, node) in tree.chunks_exact_mut(32).enumerate() {
            node[12..16].copy_from_slice(&(i as u32).to_le_bytes());
            node[28] = 1;
        }
        let base = super::super::SHADER;
        for (nodes, stride) in [(Some(tree.as_slice()), 24), (None, 36)] {
            let (_, bytes, _) = query_inputs(&geometry, nodes, base, 8, u32::MAX, |_| Ok(())).unwrap();
            assert_eq!(bytes.len(), count * stride);
        }
        // If either loop reads one more record, validation fails with a different error.
        geometry[PACK_BLOCK * TRIANGLE_BYTES as usize..][..4].copy_from_slice(&f32::NAN.to_le_bytes());
        tree[PACK_BLOCK * 32..][..4].copy_from_slice(&f32::NAN.to_le_bytes());
        for (nodes, stage) in [(Some(tree.as_slice()), "rt_pack_bounds"), (None, "rt_pack_vertices")] {
            for stop in [1, 2] {
                let cancel = CancelToken::default();
                let calls = std::cell::Cell::new(0);
                let result = query_inputs(&geometry, nodes, base, 8, u32::MAX, |at| {
                    assert_eq!(stage, at);
                    calls.set(calls.get() + 1);
                    if calls.get() == stop {
                        cancel.cancel();
                    }
                    cancel.check().map_err(Into::into)
                });
                assert_eq!(result.unwrap_err().downcast_ref::<JobError>().unwrap().code, ErrorCode::Cancelled);
                assert_eq!(calls.get(), stop);
            }
        }
    }

    #[test]
    fn rt_prepared_traversal_matches_the_shader_and_upload() {
        let geometry = [0; TRIANGLE_BYTES as usize];
        let mut leaf = [0; 32];
        leaf[28] = 1;
        let base = super::super::SHADER;
        let (source, bytes, traversal) = query_inputs(&geometry, Some(&leaf), base, 8, 3, |_| Ok(())).unwrap();
        assert_eq!(traversal, PreparedTraversal::RayQueryLeaves);
        assert!(source.contains("fn rt_opaque("));
        assert_eq!(bytes.len(), 24);
        let (source, bytes, traversal) = query_inputs(&geometry, None, base, 8, 3, |_| Ok(())).unwrap();
        assert_eq!(traversal, PreparedTraversal::RayQueryTriangles);
        assert!(source.contains("fn rt_candidate("));
        assert_eq!(bytes.len(), 36);
        assert!(query_inputs(&geometry, Some(&[]), base, 8, 3, |_| Ok(())).is_err());
        assert!(query_inputs(&geometry, None, "", 8, 3, |_| Ok(())).is_err());
    }

    #[test]
    fn rt_vertex_stream_uses_packed_order_and_skips_metadata() {
        let mut geo = vec![0u8; 288];
        for i in 0..6 {
            let at = (i / 3) * 144 + (i % 3) * 16;
            geo[at..at + 4].copy_from_slice(&(i as f32).to_le_bytes());
            geo[at + 12..at + 16].copy_from_slice(&f32::NAN.to_le_bytes());
        }
        let bytes = vertices(&geo, 6, || Ok(())).unwrap();
        assert_eq!(bytes.len(), 72);
        for i in 0..6 {
            assert_eq!(bytes[i * 12..i * 12 + 4], (i as f32).to_le_bytes());
        }
        assert!(vertices(&geo, 5, || Ok(())).is_err());
        assert!(vertices(&geo[1..], 6, || Ok(())).is_err());
        geo[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(vertices(&geo, 6, || Ok(())).is_err());
    }

    #[test]
    fn rt_negotiation_uses_complete_packed_triangles_and_adapter_capacity() {
        let mut base = w::Limits::downlevel_defaults();
        let mut caps = base.clone();
        caps.max_blas_geometry_count = 1;
        caps.max_tlas_instance_count = 1;
        caps.max_acceleration_structures_per_shader_stage = 1;
        caps.max_blas_primitive_count = u32::MAX;
        let count = MAX_TRIANGLES + 1;
        base.max_storage_buffer_binding_size = (u64::from(count) + 1) * TRIANGLE_BYTES - 1;
        assert_eq!(negotiated(base.clone(), &caps, Mode::Budget).unwrap().max_blas_primitive_count, 3 * count);
        assert_eq!(negotiated(base.clone(), &caps, Mode::Film).unwrap().max_blas_primitive_count, 3 * MAX_TRIANGLES);
        caps.max_blas_primitive_count = 3 * count - 1;
        assert_eq!(negotiated(base.clone(), &caps, Mode::Budget).unwrap().max_blas_primitive_count, 3 * count - 1);
        base.max_storage_buffer_binding_size = TRIANGLE_BYTES - 1;
        assert!(negotiated(base, &caps, Mode::Budget).is_none());
    }

    #[test]
    fn rt_negotiation_requires_both_acceleration_levels_and_keeps_buffers() {
        let base = w::Limits::downlevel_defaults();
        let mut caps = base.clone();
        assert!(negotiated(base.clone(), &caps, Mode::Budget).is_none());
        caps.max_blas_primitive_count = 1234;
        caps.max_blas_geometry_count = 1;
        caps.max_acceleration_structures_per_shader_stage = 1;
        assert!(negotiated(base.clone(), &caps, Mode::Budget).is_none());
        caps.max_tlas_instance_count = 1;
        let got = negotiated(base.clone(), &caps, Mode::Budget).unwrap();
        assert_eq!(got.max_blas_primitive_count, 1234);
        assert_eq!(got.max_storage_buffers_per_shader_stage, base.max_storage_buffers_per_shader_stage);
    }
}

#[test]
fn rt_vram_optional_charge_rechecks_pressure_without_overflow() {
    let plan = Plan::Candidate { leaves: true, bound: 327680 };
    let need = plan.reserve() + 100;
    assert_eq!(plan.with_available(100, Some(need)), plan);
    for free in [None, Some(0), Some(need - 1)] {
        assert!(matches!(plan.with_available(100, free), Plan::Skip(_)));
    }
    assert!(matches!(plan.with_available(u64::MAX, Some(u64::MAX)), Plan::Skip(_)));
    assert!(matches!(plan.with_available(0, Some(plan.reserve() - 1)), Plan::Skip(_)));
}

#[test]
fn rt_vram_refresh_vetoes_pressure_after_packing() {
    for leaves in [false, true] {
        let plan = Plan::Candidate { leaves, bound: 524288 };
        let need = plan.reserve();
        assert_eq!(plan.with_available(0, Some(need)), plan);
        let check = |stage| {
            assert_eq!(stage, "rt_buffers");
            Ok(())
        };
        for (free, reason) in [(Some(need - 1), "insufficient free VRAM for optional RT"), (None, "optional RT VRAM telemetry unavailable")] {
            let error = before_rt_buffers(check, || plan.with_available(0, free)).unwrap_err();
            assert_eq!(error.to_string(), reason);
        }
        before_rt_buffers(check, || plan.with_available(0, Some(need))).unwrap();
    }
}

#[test]
fn rt_vram_refresh_preserves_cancellation_before_telemetry() {
    let error = before_rt_buffers(|_| Err("cancelled".into()), || panic!("read VRAM after cancellation")).unwrap_err();
    assert_eq!(error.to_string(), "cancelled");
}
