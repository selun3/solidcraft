//! Bounded wavefront work, stepped one complete pass at a time by the image host.
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use wgpu::util::DeviceExt;
pub(super) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub(super) type V3 = [f32; 3];
/// Pop both setup scopes even when allocation failed. An invalid resource
/// can also trigger a validation error in a later binding; report the
/// original allocation failure rather than that secondary symptom.
fn finish_setup_scopes(validation: wgpu::ErrorScopeGuard, allocation: wgpu::ErrorScopeGuard) -> Result<()> {
    let validation = validation.pop();
    let allocation = allocation.pop();
    let validation = pollster::block_on(validation);
    let allocation = pollster::block_on(allocation);
    match allocation.or(validation) {
        Some(error) => Err(error.into()),
        None => Ok(()),
    }
}

fn aging_program() -> Result<&'static str> {
    // Reuse the exact periodic mask code; the subsequent legacy closure is
    // specific to the other Triangle ABI and is never imported here.
    include_str!("../path/aging.wgsl")
        .split_once("fn aged_surface(")
        .map(|(shared, _)| shared)
        .ok_or_else(|| "missing legacy aging mask boundary".into())
}

const SHADER: &str = concat!(
    include_str!("wavefront.wgsl"),
    "\n",
    include_str!("smooth_interface.wgsl"),
    "\n",
    include_str!("rough_interface.wgsl"),
    "\n",
    include_str!("hdr_stub.wgsl")
);
pub(super) const LIGHT_CAP: usize = 16;
use super::geometry_admission::{NODE_BYTES, TRIANGLE_BYTES};

#[derive(Clone, Copy)]
pub(super) enum Light {
    Rectangle { position: V3, half_u: V3, half_v: V3, radiance: V3 },
    Punctual { position: V3, strength: V3, reference_sq: f32, minimum_sq: f32, axis: V3, cone: Option<[f32; 2]> },
}
pub(super) struct Studio {
    pub(super) environment: V3,
    pub(super) lights: Vec<Light>,
    pub(super) glossy_direct_mis: bool,
}
#[derive(Clone, Copy)]
pub(super) struct Triangle {
    pub(super) capture_index: u32, // CPU layout permutation; never serialized
    pub(super) occurrence: u32,
    pub(super) ggx_alpha: f32,
    pub(super) dielectric_f0: f32,
    pub(super) passive_stage: bool,
    pub(super) multiple_scattering: bool,
    pub(super) caustic_receiver_front: bool,
    pub(super) brush: [f32; 4],
    pub(super) vertices: [V3; 3],
    pub(super) color: [f32; 4],
    pub(super) normals: [V3; 3],
    pub(super) optics_or_coat: [f32; 4],
}
#[derive(Clone, Copy, Default)]
struct Node {
    lo: V3,
    hi: V3,
    start: u32,
    count: u32,
}

pub(super) fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] - b[i])
}
pub(super) fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub(super) fn dot(a: V3, b: V3) -> f32 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}
fn words(v: &mut Vec<u8>, values: impl IntoIterator<Item = f32>) {
    for x in values {
        v.extend_from_slice(&x.to_le_bytes());
    }
}
pub(super) fn vec4(v: &mut Vec<u8>, a: V3, w: f32) {
    words(v, a.into_iter().chain([w]));
}

fn triangle_bounds<'a>(tri: impl IntoIterator<Item = &'a Triangle>) -> (V3, V3) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for t in tri {
        for v in t.vertices {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
    }
    (lo, hi)
}
fn split_axis(lo: V3, hi: V3) -> usize {
    let span = sub(hi, lo);
    let mut axis = 0;
    for i in 1..3 {
        if span[i] > span[axis] {
            axis = i;
        }
    }
    axis
}
fn centroid(t: &Triangle, axis: usize) -> f32 {
    t.vertices.iter().map(|v| v[axis]).sum::<f32>()
}
fn build_node(tri: &mut [Triangle], nodes: &mut Vec<Node>, at: usize, base: u32) {
    let (lo, hi) = triangle_bounds(tri.iter());
    let mut node = Node { lo, hi, start: base, count: tri.len() as u32 };
    if tri.len() > 4 {
        let axis = split_axis(lo, hi);
        let m = tri.len() / 2;
        tri.select_nth_unstable_by(m, |a, b| centroid(a, axis).total_cmp(&centroid(b, axis)));
        node.start = nodes.len() as u32;
        node.count = 0;
        nodes.extend([Node::default(); 2]);
        let (left, right) = tri.split_at_mut(m);
        build_node(left, nodes, node.start as usize, base);
        build_node(right, nodes, node.start as usize + 1, base + m as u32);
    }
    nodes[at] = node;
}
fn build_layout(triangles: &mut [Triangle]) -> Result<Vec<u8>> {
    let mut nodes = Vec::new();
    nodes.try_reserve_exact(triangles.len() * 2)?;
    nodes.push(Node::default());
    build_node(triangles, &mut nodes, 0, 0);
    let mut tree = Vec::new();
    tree.try_reserve_exact(nodes.len() * NODE_BYTES as usize)?;
    for n in nodes {
        words(&mut tree, n.lo);
        tree.extend_from_slice(&n.start.to_le_bytes());
        words(&mut tree, n.hi);
        tree.extend_from_slice(&n.count.to_le_bytes());
    }
    Ok(tree)
}
fn pack_triangles(len: usize, triangles: impl IntoIterator<Item = Triangle>) -> Result<Vec<u8>> {
    let mut geom = Vec::new();
    geom.try_reserve_exact(len * TRIANGLE_BYTES as usize)?;
    for t in triangles {
        for (index, v) in t.vertices.into_iter().enumerate() {
            vec4(
                &mut geom,
                v,
                match index {
                    0 => t.occurrence as f32,
                    1 => t.ggx_alpha,
                    _ => f32::from(u8::from(t.multiple_scattering)),
                },
            );
        }
        words(&mut geom, t.color);
        words(&mut geom, t.brush);
        for (index, n) in t.normals.into_iter().enumerate() {
            let metadata = match index {
                0 => t.dielectric_f0,
                1 => f32::from(u8::from(t.passive_stage)),
                2 => f32::from(u8::from(t.caustic_receiver_front)),
                _ => 0.0,
            };
            vec4(&mut geom, n, metadata);
        }
        words(&mut geom, t.optics_or_coat);
    }
    Ok(geom)
}
// The bounded parallel route handles large captures only. Keep the explicit
// serial override for A/B tests and recovery without changing a document.
fn parallel_preparation_enabled() -> bool {
    std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_PARALLEL_PREPARATION").as_deref() != Some(std::ffi::OsStr::new("0"))
}

fn pack_cached_order(triangles: &[Triangle], order: &[u32]) -> Result<Vec<u8>> {
    let enabled = parallel_preparation_enabled();
    if enabled && let Some(result) = parallel_layout::try_pack_indexed(triangles, order) {
        return result;
    }
    pack_triangles(triangles.len(), order.iter().map(|&i| triangles[i as usize]))
}

fn pack(triangles: Vec<Triangle>) -> Result<(Vec<u8>, Vec<u8>)> {
    let enabled = parallel_preparation_enabled();
    pack_with_parallel_preparation(triangles, enabled)
}

fn pack_with_parallel_preparation(mut triangles: Vec<Triangle>, enabled: bool) -> Result<(Vec<u8>, Vec<u8>)> {
    if enabled && let Some(result) = parallel_layout::try_pack(&mut triangles) {
        return result;
    }
    let tree = build_layout(&mut triangles)?;
    Ok((pack_triangles(triangles.len(), triangles)?, tree))
}

const LAYOUT_TRIANGLES: usize = 8_192;
const LAYOUT_BYTES: usize = 1 << 20;
/// At most one resident entry and one new entry during replacement. This
/// reservation is outside, and deducted from, the normal host job budget.
pub(super) const LAYOUT_RESERVE_BYTES: u64 = 2 * LAYOUT_BYTES as u64;
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct LayoutStats {
    pub bvh_builds: u64,
    pub layout_hits: u64,
    pub refits: u64,
    pub bypasses: u64,
    pub triangle_records_packed: u64,
    pub tree_buffers_prepared: u64,
    pub retained_bytes: usize,
}
pub struct LayoutCache {
    state: Mutex<LayoutState>,
    max_triangles: usize,
    max_bytes: usize,
}
impl Default for LayoutCache {
    fn default() -> Self {
        Self { state: Mutex::default(), max_triangles: LAYOUT_TRIANGLES, max_bytes: LAYOUT_BYTES }
    }
}
#[derive(Default)]
struct LayoutState {
    stats: LayoutStats,
    entry: Option<LayoutEntry>,
}
struct LayoutEntry {
    key: Vec<[u32; 10]>,
    order: Vec<u32>,
    tree: Vec<u8>,
    ranked: Option<[Vec<u32>; 3]>,
}
fn geometry_key(t: &Triangle) -> [u32; 10] {
    [
        t.occurrence,
        t.vertices[0][0].to_bits(),
        t.vertices[0][1].to_bits(),
        t.vertices[0][2].to_bits(),
        t.vertices[1][0].to_bits(),
        t.vertices[1][1].to_bits(),
        t.vertices[1][2].to_bits(),
        t.vertices[2][0].to_bits(),
        t.vertices[2][1].to_bits(),
        t.vertices[2][2].to_bits(),
    ]
}
// A refit is accepted only if it reproduces the fresh builder's traversal
// order, not merely a valid geometric superset. Equal-distance opaque hits
// can depend on that order, so the unstable median partition must see the
// same comparisons (including ties), and each node must choose the same axis.
// Constant-topology refit: Wald, Boulos & Shirley, ACM TOG 26(1), section 3.2.
const SAME_CENTROID_AS_PREVIOUS: u32 = 1 << 31;

fn rank_centroids(key: &[[u32; 10]]) -> Result<[Vec<u32>; 3]> {
    let mut ranked = std::array::from_fn(|_| Vec::new());
    for (axis, order) in ranked.iter_mut().enumerate() {
        order.try_reserve_exact(key.len())?;
        order.extend(0..key.len() as u32);
        let value = |i: u32| -> f32 { [1, 4, 7].into_iter().map(|j| f32::from_bits(key[i as usize][j + axis])).sum() };
        order.sort_unstable_by(|&a, &b| value(a).total_cmp(&value(b)));
        for i in (1..order.len()).rev() {
            if value(order[i - 1]).total_cmp(&value(order[i])).is_eq() {
                order[i] |= SAME_CENTROID_AS_PREVIOUS;
            }
        }
    }
    Ok(ranked)
}

fn same_centroid_order(tri: &[Triangle], ranked: &[Vec<u32>; 3]) -> bool {
    ranked.iter().enumerate().all(|(axis, order)| {
        let mut previous: Option<f32> = None;
        for &encoded in order {
            let at = (encoded & !SAME_CENTROID_AS_PREVIOUS) as usize;
            let value = centroid(&tri[at], axis);
            if let Some(prior) = previous {
                let relation = prior.total_cmp(&value);
                let tied = encoded & SAME_CENTROID_AS_PREVIOUS != 0;
                if if tied { !relation.is_eq() } else { !relation.is_lt() } {
                    return false;
                }
            }
            previous = Some(value);
        }
        true
    })
}

fn compatible_capture(entry: &LayoutEntry, tri: &[Triangle]) -> bool {
    !(tri.len() != entry.key.len()
        || tri.iter().zip(&entry.key).any(|(t, key)| {
            t.occurrence != key[0]
                // Min/max of signed zero can depend on scan order. Fail closed
                // instead of changing a bit of the canonical node buffer.
                || t.vertices.iter().flatten().any(|v| v.to_bits() == (-0.0_f32).to_bits() || !v.is_finite())
        }))
}

fn refit_same_splits(entry: &LayoutEntry, tri: &[Triangle], ranked: &[Vec<u32>; 3]) -> Result<Option<Vec<u8>>> {
    if !same_centroid_order(tri, ranked) {
        return Ok(None);
    }
    let mut tree = Vec::new();
    tree.try_reserve_exact(entry.tree.len())?;
    tree.extend_from_slice(&entry.tree);
    let (nodes, _) = entry.tree.as_chunks::<{ NODE_BYTES as usize }>();
    let (refitted, _) = tree.as_chunks_mut::<{ NODE_BYTES as usize }>();
    let word = |node: &[u8; NODE_BYTES as usize], slot: usize| {
        let i = slot * 4;
        u32::from_le_bytes([node[i], node[i + 1], node[i + 2], node[i + 3]])
    };
    let bounds = |node: &[u8; NODE_BYTES as usize], slot: usize| -> V3 { std::array::from_fn(|axis| f32::from_bits(word(node, slot + axis))) };
    // Parent indices are strictly below both child indices in build_node.
    for i in (0..nodes.len()).rev() {
        let old = &nodes[i];
        let start = word(old, 3) as usize;
        let count = word(old, 7) as usize;
        let (lo, hi) = if count > 0 {
            triangle_bounds(entry.order[start..start + count].iter().map(|&j| &tri[j as usize]))
        } else {
            let left = &refitted[start];
            let right = &refitted[start + 1];
            let low_l = bounds(left, 0);
            let low_r = bounds(right, 0);
            let high_l = bounds(left, 4);
            let high_r = bounds(right, 4);
            let lo = std::array::from_fn(|k| low_l[k].min(low_r[k]));
            let hi = std::array::from_fn(|k| high_l[k].max(high_r[k]));
            if split_axis(lo, hi) != split_axis(bounds(old, 0), bounds(old, 4)) {
                return Ok(None);
            }
            (lo, hi)
        };
        let new = &mut refitted[i];
        for k in 0..3 {
            new[k * 4..k * 4 + 4].copy_from_slice(&lo[k].to_le_bytes());
            new[(k + 4) * 4..(k + 4) * 4 + 4].copy_from_slice(&hi[k].to_le_bytes());
        }
    }
    Ok(Some(tree))
}

impl LayoutCache {
    /// Expanded cache only for an explicitly sequential scanline session.
    /// The ordinary application-host cache keeps its original limits.
    pub(super) fn scanline() -> Self {
        Self { state: Mutex::default(), max_triangles: 131_072, max_bytes: 12 << 20 }
    }
    pub(super) fn reserve_bytes(&self) -> u64 {
        // Old resident entry plus a bounded replacement, excluding current
        // job data already charged by the ordinary admission estimate.
        if self.max_bytes == LAYOUT_BYTES { LAYOUT_RESERVE_BYTES } else { 2 * self.max_bytes as u64 }
    }
    pub fn snapshot(&self) -> std::result::Result<LayoutStats, &'static str> {
        self.state.lock().map(|s| s.stats).map_err(|_| "Penumbra layout cache poisoned")
    }
    fn pack(&self, mut triangles: Vec<Triangle>, eligible: bool) -> Result<(Vec<u8>, Vec<u8>)> {
        let n = triangles.len();
        if !eligible || n > self.max_triangles {
            let data = pack(triangles)?;
            let mut s = self.state.lock().map_err(|_| "Penumbra layout cache poisoned")?;
            s.stats.bypasses += 1;
            s.stats.bvh_builds += 1;
            s.stats.triangle_records_packed += n as u64;
            s.stats.tree_buffers_prepared += 1;
            return Ok(data);
        }
        let mut s = self.state.lock().map_err(|_| "Penumbra layout cache poisoned")?;
        if let Some(e) = &s.entry
            && e.key.len() == n
            && triangles.iter().map(geometry_key).eq(e.key.iter().copied())
        {
            // No old appearance travels through the cache. Use the permutation
            // against the new capture and reserve this job's private BVH bytes.
            let geom = pack_cached_order(&triangles, &e.order)?;
            let mut tree = Vec::new();
            tree.try_reserve_exact(e.tree.len())?;
            tree.extend_from_slice(&e.tree);
            s.stats.layout_hits += 1;
            s.stats.triangle_records_packed += n as u64;
            s.stats.tree_buffers_prepared += 1;
            return Ok((geom, tree));
        }
        let retained_bytes = s.stats.retained_bytes;
        if let Some(e) = s.entry.as_mut()
            && compatible_capture(e, &triangles)
        {
            // Keep the exact static-cache path cheap. Only build the
            // certificate on the first frame that actually changes vertices.
            let new_ranks = if e.ranked.is_none() { Some(rank_centroids(&e.key)?) } else { None };
            let extra_bytes = new_ranks.as_ref().map_or(0, |ranked| ranked.iter().map(|r| r.capacity() * std::mem::size_of::<u32>()).sum::<usize>());
            if retained_bytes + extra_bytes <= self.max_bytes
                && let Some(ranked) = e.ranked.as_ref().or(new_ranks.as_ref())
                && let Some(tree) = refit_same_splits(e, &triangles, ranked)?
            {
                let geom = pack_cached_order(&triangles, &e.order)?;
                if new_ranks.is_some() {
                    e.ranked = new_ranks;
                }
                s.stats.retained_bytes += extra_bytes;
                s.stats.refits += 1;
                s.stats.triangle_records_packed += n as u64;
                s.stats.tree_buffers_prepared += 1;
                return Ok((geom, tree));
            }
        }
        let mut key = Vec::new();
        key.try_reserve_exact(n)?;
        key.extend(triangles.iter().map(geometry_key));
        for (i, t) in triangles.iter_mut().enumerate() {
            t.capture_index = i as u32;
        }
        // The parallel route leaves the canonical permutation in the input
        // slice. Reuse its packed bytes and tree rather than packing twice.
        let parallel = parallel_preparation_enabled();
        let (parallel_geom, tree) = if parallel && let Some(result) = parallel_layout::try_pack(&mut triangles) {
            let (geom, tree) = result?;
            (Some(geom), tree)
        } else {
            (None, build_layout(&mut triangles)?)
        };
        let mut order = Vec::new();
        order.try_reserve_exact(n)?;
        order.extend(triangles.iter().map(|t| t.capture_index));
        let geom = match parallel_geom {
            Some(geom) => geom,
            None => pack_triangles(n, triangles)?,
        };
        let bytes = key.capacity() * std::mem::size_of::<[u32; 10]>() + order.capacity() * 4 + tree.capacity();
        if bytes <= self.max_bytes {
            let mut retained_tree = Vec::new();
            retained_tree.try_reserve_exact(tree.len())?;
            retained_tree.extend_from_slice(&tree);
            let actual = key.capacity() * std::mem::size_of::<[u32; 10]>() + order.capacity() * 4 + retained_tree.capacity();
            if actual <= self.max_bytes {
                s.entry = Some(LayoutEntry { key, order, tree: retained_tree, ranked: None });
                s.stats.retained_bytes = actual;
            }
        }
        s.stats.bvh_builds += 1;
        s.stats.triangle_records_packed += n as u64;
        s.stats.tree_buffers_prepared += 1;
        Ok((geom, tree))
    }
}

pub(super) fn pack_lights(studio: Option<&Studio>) -> Result<Vec<u8>> {
    pack_studio(studio, &[])
}

pub(super) fn pack_studio(studio: Option<&Studio>, emissions: &[super::surface_emission::Packed]) -> Result<Vec<u8>> {
    if emissions.len() > super::surface_emission::CAP {
        return Err("studio surface emission binding overflow".into());
    }
    let mut data = Vec::new();
    if let Some(studio) = studio {
        let bounded = |v: V3| v.into_iter().all(|v| v.is_finite() && v.abs() <= 10_000.0);
        let nonnegative = |v: V3| bounded(v) && v.into_iter().all(|v| v >= 0.0);
        if studio.lights.len() > LIGHT_CAP || !nonnegative(studio.environment) {
            return Err("studio exceeds 16 lights or has invalid environment radiance".into());
        }
        for light in &studio.lights {
            if let Light::Punctual { position, strength, reference_sq, minimum_sq, axis, cone } = *light {
                if !bounded(position)
                    || !nonnegative(strength)
                    || !reference_sq.is_finite()
                    || !minimum_sq.is_finite()
                    || minimum_sq <= 0.0
                    || reference_sq < minimum_sq
                    || !bounded(axis)
                    || cone.is_some_and(|[out, inner]| !out.is_finite() || !inner.is_finite() || inner <= out)
                {
                    return Err("invalid or unrepresentable punctual emitter".into());
                }
                // Fourth component zero marks a point; it cannot be hit by
                // camera/BSDF continuations or enter area-light MIS.
                vec4(&mut data, position, 0.0);
                vec4(&mut data, strength, 0.0);
                vec4(&mut data, axis, minimum_sq);
                let [out, inner] = cone.unwrap_or([0.0, 1.0]);
                vec4(&mut data, [reference_sq, out, inner], f32::from(u8::from(cone.is_some())));
                continue;
            }
            let (pos, rgb, u, v, area) = match *light {
                Light::Rectangle { position, half_u, half_v, radiance } => {
                    let n = cross(half_u, half_v);
                    let area = 4.0 * dot(n, n).sqrt();
                    if !bounded(half_u)
                        || !bounded(half_v)
                        || !(0.000001..=1.0e8).contains(&area)
                        || dot(half_u, half_v).abs() > 0.0001 * dot(half_u, half_u).sqrt() * dot(half_v, half_v).sqrt()
                    {
                        return Err("rectangle needs finite perpendicular axes and nonzero area".into());
                    }
                    (position, radiance, half_u, half_v, area)
                }
                Light::Punctual { .. } => return Err("punctual emitter reached the area light packing".into()),
            };
            if !bounded(pos) || !nonnegative(rgb) {
                return Err("invalid light position, intensity or radiance".into());
            }
            vec4(&mut data, pos, area);
            vec4(&mut data, rgb, f32::from(u8::from(studio.glossy_direct_mis)));
            vec4(&mut data, u, 0.0);
            vec4(&mut data, v, 0.0);
        }
    }
    data.resize(64 * LIGHT_CAP, 0);
    data.extend_from_slice(include_bytes!("ggx-energy.bin"));
    let end = data.len() + 16 * super::surface_emission::CAP;
    for emission in emissions {
        vec4(&mut data, emission.rgb, emission.signed_occurrence);
    }
    data.resize(end, 0);
    data.extend_from_slice(&(emissions.len() as u32).to_le_bytes());
    data.extend_from_slice(&[0; 12]);
    Ok(data)
}

pub(super) struct BondDiagnosticHit {
    pub(super) occurrence: u32,
    pub(super) ordinal: usize,
    pub(super) point: V3,
    pub(super) bond_ordinal: Option<usize>,
}

#[path = "pipeline_cache.rs"]
mod pipeline_cache;
use pipeline_cache::{PipelineCache, Pipelines};
#[path = "atlas_delta.rs"]
mod atlas_delta;
#[path = "scanline_atlas.rs"]
mod scanline_atlas;
use scanline_atlas::{AtlasEntry, ScanlineAtlas, ScanlineGeometry};
pub use scanline_atlas::{ScanlineAtlasStats, ScanlineGeometryStats};
#[path = "gpu_timestamps.rs"]
mod gpu_timestamps;
#[path = "sparse_tail.rs"]
mod sparse_tail;
#[path = "threaded_bvh.rs"]
mod threaded_bvh;
#[path = "traversal_specialization.rs"]
mod traversal_specialization;

pub(super) struct Device {
    importance_lights: bool,
    occlusion_hint: bool,
    light_tree: bool,
    scene_recovery: bool,
    pub(super) benchmark_panels: Option<Box<[solidcraft_render::job::AreaLight]>>,
    pub(super) info: wgpu::AdapterInfo,
    healthy: Arc<AtomicBool>,
    pipelines: PipelineCache,
    scanline_atlas: Option<ScanlineAtlas>,
    scanline_geometry: Option<ScanlineGeometry>,
    tiled_final: bool,
    threaded_bvh: bool,
    sparse_tail: bool,
    threaded_conversions: AtomicU64,
    device: wgpu::Device,
    queue: wgpu::Queue,
}
impl Device {
    /// Strict jobs share the existing physical device, queue and loss guard.
    /// Keep mutable caches separate so a recovered layout cannot satisfy a proof.
    pub(super) fn strict_view(&self) -> Self {
        Self {
            scene_recovery: false,
            device: self.device.clone(),
            queue: self.queue.clone(),
            healthy: self.healthy.clone(),
            info: self.info.clone(),
            pipelines: PipelineCache::default(),
            scanline_atlas: None,
            scanline_geometry: None,
            threaded_conversions: AtomicU64::new(0),
            sparse_tail: self.sparse_tail,
            tiled_final: self.tiled_final,
            threaded_bvh: self.threaded_bvh,
            importance_lights: self.importance_lights,
            occlusion_hint: self.occlusion_hint,
            light_tree: self.light_tree,
            benchmark_panels: self.benchmark_panels.clone(),
        }
    }

    pub(super) fn open() -> Result<Self> {
        Self::open_with_storage_buffers(6)
    }
    pub(super) fn open_normal() -> Result<Self> {
        Self::open_device(8, 6, false)
    }
    pub(super) fn open_tiled_final() -> Result<Self> {
        Self::open_device(8, 6, true)
    }
    pub(super) fn open_importance_lights() -> Result<Self> {
        let mut engine = Self::open_normal()?;
        engine.importance_lights = true;
        Ok(engine)
    }
    pub(super) fn open_panel_benchmark(
        panels: Box<[solidcraft_render::job::AreaLight]>,
        weighted: bool,
        occlusion_hint: bool,
        light_tree: bool,
    ) -> Result<Self> {
        let mut engine = Self::open_normal()?;
        engine.importance_lights = weighted;
        engine.occlusion_hint = weighted && occlusion_hint;
        engine.light_tree = light_tree;
        engine.benchmark_panels = Some(panels);
        Ok(engine)
    }
    pub(super) fn uses_finite_tree(&self) -> bool {
        self.light_tree && !self.importance_lights
    }
    pub(super) fn pack_studio(&self, studio: &Studio, emissions: &[super::surface_emission::Packed]) -> Result<Vec<u8>> {
        let mut bytes = pack_studio(Some(studio), emissions)?;
        if self.uses_finite_tree() {
            super::light_tree::write(&studio.lights, &mut bytes);
            if bytes.len() as u64 > self.device.limits().max_uniform_buffer_binding_size {
                return Err("finite light tree exceeds the uniform binding envelope".into());
            }
        }
        Ok(bytes)
    }
    pub(super) fn recovers_scene(&self) -> bool {
        self.scene_recovery
    }
    pub(super) fn with_scene_recovery(mut self) -> Self {
        self.scene_recovery = true;
        self
    }
    pub(super) fn with_light_tree(mut self) -> Self {
        self.light_tree = true;
        self
    }
    pub(super) fn open_optical_fixture() -> Result<Self> {
        Self::open_with_storage_buffers(7)
    }
    fn open_with_storage_buffers(storage_buffers: u32) -> Result<Self> {
        Self::open_device(storage_buffers, storage_buffers, false)
    }
    fn open_device(preferred: u32, minimum: u32, tiled_final: bool) -> Result<Self> {
        let policy = crate::env::policy()?;
        let (adapter, _) =
            solidcraft_viewport_gpu::select::pick_path(policy, |_| true).ok_or("no Vulkan or Metal device satisfies SOLIDCRAFT_GPU policy")?;
        Self::open_adapter(&adapter, preferred, minimum, tiled_final)
    }
    pub(super) fn open_adapter(adapter: &wgpu::Adapter, preferred: u32, minimum: u32, tiled_final: bool) -> Result<Self> {
        let mut limits = wgpu::Limits::downlevel_defaults();
        limits.max_storage_buffers_per_shader_stage = preferred.min(adapter.limits().max_storage_buffers_per_shader_stage).max(minimum);
        if tiled_final {
            // Negotiate the binding envelope only on the experimental Final
            // device; this request does not allocate or relax job admission.
            let supported = adapter.limits();
            let (buffer, storage) = super::geometry_admission::final_device_limits(
                limits.max_buffer_size,
                supported.max_buffer_size,
                supported.max_storage_buffer_binding_size,
            );
            limits.max_buffer_size = buffer;
            limits.max_storage_buffer_binding_size = storage;
        }
        let sparse_tail = tiled_final
            && std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_SPARSE_TAIL").as_deref() == Some(std::ffi::OsStr::new("1"))
            && adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION);
        let requested_timestamps =
            tiled_final && std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_GPU_TIMESTAMPS").as_deref() == Some(std::ffi::OsStr::new("1"));
        let timestamp_feature = wgpu::Features::TIMESTAMP_QUERY;
        let required_features = if requested_timestamps && adapter.features().contains(timestamp_feature) {
            timestamp_feature
        } else {
            if requested_timestamps {
                log::warn!("Penumbra GPU timestamp profiling unavailable on this adapter");
            }
            wgpu::Features::empty()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("SolidCraft experimental wavefront"),
            required_limits: limits,
            required_features,
            ..Default::default()
        }))?;
        let healthy = Arc::new(AtomicBool::new(true));
        let uncaptured = healthy.clone();
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            uncaptured.store(false, Ordering::Release);
            log::error!("experimental Render v2 device retired after uncaptured error: {error}");
        }));
        let lost = healthy.clone();
        device.set_device_lost_callback(move |reason, message| {
            lost.store(false, Ordering::Release);
            log::warn!("experimental Render v2 device lost ({reason:?}): {message}");
        });
        Ok(Self {
            info: adapter.get_info(),
            device,
            queue,
            healthy,
            pipelines: PipelineCache::default(),
            scanline_atlas: None,
            scanline_geometry: None,
            threaded_conversions: AtomicU64::new(0),
            sparse_tail,
            tiled_final,
            threaded_bvh: std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH").is_some_and(|v| v == "1"),
            importance_lights: false,
            occlusion_hint: false,
            light_tree: false,
            scene_recovery: false,
            benchmark_panels: None,
        })
    }
    // Only the sequential scanline session calls this before sharing the device.
    pub(super) fn enable_scanline_atlas(&mut self) {
        self.scanline_atlas = Some(ScanlineAtlas::default());
    }
    pub(super) fn enable_scanline_geometry(&mut self) {
        self.scanline_geometry = Some(ScanlineGeometry::default());
    }
    pub(super) fn geometry_stats(&self) -> Option<ScanlineGeometryStats> {
        self.scanline_geometry.as_ref().map(ScanlineGeometry::stats)
    }
    pub(super) fn threaded_conversions(&self) -> u64 {
        self.threaded_conversions.load(Ordering::Relaxed)
    }
    pub(super) fn atlas_stats(&self) -> Option<ScanlineAtlasStats> {
        self.scanline_atlas.as_ref().map(ScanlineAtlas::stats)
    }
    pub(super) fn sparse_tail_reserve_bytes(&self) -> u64 {
        if self.sparse_tail { sparse_tail::RESERVE_BYTES } else { 0 }
    }
    pub(super) fn timestamp_reserve_bytes(&self) -> u64 {
        if self.device.features().contains(wgpu::Features::TIMESTAMP_QUERY) { gpu_timestamps::RESERVE_BYTES } else { 0 }
    }
    pub(super) fn threaded_reserve_bytes(&self, triangles: u64) -> u64 {
        if self.threaded_bvh { threaded_bvh::reserve_bytes(triangles) } else { 0 }
    }
    pub(super) fn scanline_reserve_bytes(&self) -> u64 {
        let atlas = if self.scanline_atlas.is_some() { scanline_atlas::RESERVE_BYTES } else { 0 };
        let geometry = if self.scanline_geometry.is_some() { scanline_atlas::GEOMETRY_RESERVE_BYTES } else { 0 };
        atlas + geometry
    }
    pub(super) fn supports_hdr_storage(&self, textures: bool) -> bool {
        self.device.limits().max_storage_buffers_per_shader_stage >= 7 + u32::from(textures)
    }
    pub(super) fn supports_texture_storage(&self) -> bool {
        self.device.limits().max_storage_buffers_per_shader_stage >= 7
    }
    pub(super) fn geometry_binding_limit(&self) -> u64 {
        let limits = self.device.limits();
        limits.max_buffer_size.min(limits.max_storage_buffer_binding_size)
    }
    // Diagnostic-only dispatch through the same packed geometry, BVH and trace
    // function as the image executor. Does not dispatch shade or make a film.
    pub(super) fn capture_bond_diagnostic(
        &self,
        camera: &[u8],
        geometry: Vec<Triangle>,
        rays: &[(V3, V3)],
        support: [f32; 12],
    ) -> Result<Vec<BondDiagnosticHit>> {
        self.ensure_available()?;
        use wgpu::BufferUsages as B;
        if rays.is_empty() || rays.len() > 8192 {
            return Err("invalid bonded diagnostic ray count".into());
        }
        let (geometry, nodes) = pack(geometry)?;
        let mut input = Vec::new();
        input.try_reserve_exact(rays.len() * 32)?;
        for &(o, d) in rays {
            vec4(&mut input, o, 0.);
            vec4(&mut input, d, 0.);
        }
        let bytes = rays.len() as u64 * 32;
        let device = &self.device;
        let guard = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Penumbra native bonded hit receipt"),
            source: wgpu::ShaderSource::Wgsl(
                [SHADER, "\n", aging_program()?, include_str!("aging_wavefront.wgsl"), "\n", include_str!("bond_probe.wgsl")].concat().into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Penumbra native bonded hit receipt"),
            layout: None,
            module: &shader,
            entry_point: Some("bond_probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let init = |label, contents, usage| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage });
        let empty =
            |label, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: bytes, usage, mapped_at_creation: false });
        let c = init("camera", camera, B::UNIFORM);
        let g = init("geometry", &geometry, B::STORAGE);
        let n = init("nodes", &nodes, B::STORAGE);
        let query = init("rays", &input, B::STORAGE);
        let mut support_bytes = Vec::with_capacity(48);
        words(&mut support_bytes, support);
        let witness = init("bond footprint", &support_bytes, B::UNIFORM);
        let out = empty("receipt", B::STORAGE | B::COPY_SRC);
        let read = empty("readback", B::MAP_READ | B::COPY_DST);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[(0, &c), (1, &g), (2, &n), (8, &query), (9, &out), (10, &witness)]
                .map(|(binding, b)| wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() }),
        });
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut compute = enc.begin_compute_pass(&Default::default());
            compute.set_pipeline(&pipeline);
            compute.set_bind_group(0, &bind, &[]);
            compute.dispatch_workgroups((rays.len() as u32).div_ceil(64), 1, 1);
        }
        enc.copy_buffer_to_buffer(&out, 0, &read, 0, bytes);
        if let Some(e) = pollster::block_on(guard.pop()) {
            return Err(e.into());
        }
        let index = self.queue.submit([enc.finish()]);
        let slice = read.slice(..);
        let (send, recv) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = send.send(r);
        });
        device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: Some(Duration::from_secs(30)) })?;
        recv.recv_timeout(Duration::from_secs(5))??;
        let mapped = slice.get_mapped_range()?;
        let mut result = Vec::new();
        result.try_reserve_exact(rays.len())?;
        for p in mapped.as_chunks::<32>().0 {
            let mut words = [0u32; 8];
            for (w, b) in words.iter_mut().zip(p.as_chunks::<4>().0) {
                *w = u32::from_le_bytes(*b);
            }
            let word = |i: usize| words[i];
            let point = [0, 1, 2].map(|i| f32::from_bits(word(i)));
            let ordinal = word(5);
            if word(6) != 0 || ordinal == 0 || point.into_iter().any(|v| !v.is_finite()) {
                return Err("unqualified native traversal in bonded hit receipt".into());
            }
            result.push(BondDiagnosticHit {
                occurrence: word(4),
                ordinal: (ordinal - 1) as usize,
                point,
                bond_ordinal: word(7).checked_sub(1).map(|i| i as usize),
            });
        }
        Ok(result)
    }

    /// Capture the independent, center-sampled guides. It does not allocate
    /// or use beauty, RNG, queues or film resources.
    pub(super) fn capture_guide(
        &self,
        camera: &[u8],
        geometry: Vec<Triangle>,
        pixels: u32,
    ) -> Result<Vec<solidcraft_render::denoise_guard::GuidePixel>> {
        self.capture_guide_catalog(camera, geometry, pixels, false)
    }

    pub(super) fn capture_guide_catalog(
        &self,
        camera: &[u8],
        geometry: Vec<Triangle>,
        pixels: u32,
        stable_scene_catalog: bool,
    ) -> Result<Vec<solidcraft_render::denoise_guard::GuidePixel>> {
        self.ensure_available()?;
        use solidcraft_render::denoise_guard::GuidePixel;
        use wgpu::BufferUsages as B;
        // The paired camera pilot shares one immutable capture. A fixed
        // catalogue from all lowered triangles cannot renumber on occlusion.
        let mut exact: Vec<[u32; 4]> = Vec::new();
        if stable_scene_catalog {
            exact.try_reserve_exact(geometry.len())?;
            exact.extend(geometry.iter().map(|t| [t.occurrence, t.color[0].to_bits(), t.color[1].to_bits(), t.color[2].to_bits()]));
        }
        let (geometry, nodes) = pack(geometry)?;
        let bytes = u64::from(pixels) * 32;
        let device = &self.device;
        let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Penumbra pinhole guide"),
            source: wgpu::ShaderSource::Wgsl(
                [SHADER, "\n", include_str!("guide_primary.wgsl"), "\n", aging_program()?, include_str!("aging_wavefront.wgsl")].concat().into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Penumbra pinhole guide"),
            layout: None,
            module: &shader,
            entry_point: Some("guide_primary"),
            compilation_options: Default::default(),
            cache: None,
        });
        let init = |label, contents, usage| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage });
        let empty =
            |label, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: bytes, usage, mapped_at_creation: false });
        let c = init("camera", camera, B::UNIFORM);
        let g = init("geometry", &geometry, B::STORAGE);
        let n = init("nodes", &nodes, B::STORAGE);
        let out = empty("pinhole guide", B::STORAGE | B::COPY_SRC);
        let read = empty("pinhole readback", B::MAP_READ | B::COPY_DST);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[(0, &c), (1, &g), (2, &n), (8, &out)].map(|(binding, b)| wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() }),
        });
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut compute = enc.begin_compute_pass(&Default::default());
            compute.set_pipeline(&pipeline);
            compute.set_bind_group(0, &bind, &[]);
            compute.dispatch_workgroups(pixels.div_ceil(64), 1, 1);
        }
        enc.copy_buffer_to_buffer(&out, 0, &read, 0, bytes);
        let command = enc.finish();
        finish_setup_scopes(validation, allocation)?;
        let index = self.queue.submit([command]);
        let slice = read.slice(..);
        let (send, recv) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = send.send(r);
        });
        self.device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: Some(Duration::from_secs(30)) })?;
        recv.recv_timeout(Duration::from_secs(5))??;
        let mapped = slice.get_mapped_range()?;
        let (records, remainder) = mapped.as_chunks::<32>();
        if !remainder.is_empty() || records.len() != pixels as usize {
            return Err("unexpected pinhole guide readback length".into());
        }
        let mut output = Vec::new();
        output.try_reserve_exact(pixels as usize)?;
        // Collision-free capture-local IDs: compact the exact tuple, never hash
        // truncation or names. A foreign job may not reuse this as an ID map.
        if !stable_scene_catalog {
            exact.try_reserve_exact(pixels as usize)?;
            for p in records {
                let words = p.as_chunks::<4>().0;
                let tuple = [words[4], words[5], words[6], words[7]].map(u32::from_le_bytes);
                if tuple[0] != 0 {
                    exact.push(tuple)
                }
            }
        }
        exact.sort_unstable();
        exact.dedup();
        for p in records {
            let bytes = p.as_chunks::<4>().0;
            let words: [u32; 8] = std::array::from_fn(|i| u32::from_le_bytes(bytes[i]));
            let pos = [words[4], words[5], words[6], words[7]];
            if pos[0] == 0 && words.iter().any(|w| *w != 0) {
                return Err("invalid pinhole guide miss or traversal error".into());
            }
            let depth = f32::from_bits(words[3]);
            let normal = [words[0], words[1], words[2]].map(f32::from_bits);
            if pos[0] != 0 && (!depth.is_finite() || depth <= 0. || (dot(normal, normal) - 1.).abs() > 0.015 || !normal.iter().all(|n| n.is_finite()))
            {
                return Err("invalid depth/normal pinhole guide hit".into());
            }
            let surface = if pos[0] == 0 { 0 } else { exact.binary_search(&pos).map_err(|_| "missing exact guide identity")? as u32 + 1 };
            output.push(GuidePixel { surface, depth, normal });
        }
        drop(mapped);
        read.unmap();
        Ok(output)
    }

    pub(super) fn available(&self) -> bool {
        self.healthy.load(Ordering::Acquire)
    }
    fn ensure_available(&self) -> Result<()> {
        if self.available() { Ok(()) } else { Err("experimental Render v2 device is unavailable".into()) }
    }
}
pub(super) struct TileRead {
    copy: Option<wgpu::SubmissionIndex>,
    buffer: wgpu::Buffer,
    ready: std::sync::mpsc::Receiver<std::result::Result<(), wgpu::BufferAsyncError>>,
    pixels: u32,
    sample: u32,
    region: [u32; 4],
}

pub(super) struct Run {
    primitive_buffer: wgpu::Buffer,
    bvh: wgpu::Buffer,
    gpu: Arc<Device>,
    params: wgpu::Buffer,
    ordinals: Option<wgpu::Buffer>,
    q0: wgpu::Buffer,
    q1: wgpu::Buffer,
    film: wgpu::Buffer,
    readback: wgpu::Buffer,
    alternate: Option<wgpu::Buffer>,
    film_bytes: u64,
    even: wgpu::BindGroup,
    odd: wgpu::BindGroup,
    pipelines: Arc<Pipelines>,
    atlas_lease: Option<AtlasEntry>,
    geometry_leases: (Option<AtlasEntry>, Option<AtlasEntry>),
    depth: u32,
    pixels: u32,
    adaptive: Option<Arc<[u8]>>,
    batch_limit: u32,
    timestamp_profile: Option<gpu_timestamps::Profile>,
    sparse_tail: Option<sparse_tail::SparseTail>,
    // The device flag only requests conversion. Every reader of this
    // buffer must use the node layout that was actually uploaded.
    threaded_active: bool,
    shadow_catcher: bool,
    // Same queue: retiring the newest copy or clear also covers older transfers.
    tile_transfer: Option<wgpu::SubmissionIndex>,
    opaque_trace: bool,
    analytic_trace: bool,
    pub(super) sample: u32,
}
/// A 1× tile can be decoded into its final rows. Other snapshots (including
/// the 2× reconstruction input) still need contiguous, owned samples.
enum ReadTarget<'a> {
    Image(&'a mut Vec<[f32; 4]>, Option<&'a mut [f32]>),
    Band { rows: &'a mut [[f32; 4]], stride: usize, coverage: Option<&'a mut [f32]> },
}

// Only fixed-sample opaque receiver renders reach this plane. The region
// starts on a band row, not necessarily at x=0 on the last tile.
fn decode_product(aux: &[u8], sample: u32, out: &mut [f32], stride: usize, x: usize, width: usize) -> bool {
    let (records, tail) = aux.as_chunks::<16>();
    if sample == 0
        || !tail.is_empty()
        || records.is_empty()
        || width == 0
        || x > stride
        || width > stride - x
        || !records.len().is_multiple_of(width)
        || records.len() / width > out.len() / stride
    {
        return false;
    }
    for (row, dst) in records.chunks_exact(width).zip(out.chunks_exact_mut(stride)) {
        for (record, value) in row.iter().zip(&mut dst[x..x + width]) {
            let count = f32::from_le_bytes(record.as_chunks::<4>().0[1]);
            if !(0.0..=sample as f32).contains(&count) || count.fract() != 0.0 {
                return false;
            }
            *value = count / sample as f32;
        }
    }
    true
}

fn decode_band(
    rows: &mut [[f32; 4]],
    stride: usize,
    x: usize,
    width: usize,
    pixels: &[[u8; 16]],
    decode: impl Fn((usize, &[u8; 16])) -> [f32; 4],
    invalid: impl Fn(&[f32; 4]) -> bool,
) -> Option<(usize, [f32; 4])> {
    debug_assert_eq!(pixels.len() % width, 0);
    for (j, src) in pixels.chunks_exact(width).enumerate() {
        let start = j * stride + x;
        let dst = &mut rows[start..start + width];
        for (i, (out, pixel)) in dst.iter_mut().zip(src).enumerate() {
            let index = j * width + i;
            let value = decode((index, pixel));
            if invalid(&value) {
                return Some((index, value));
            }
            *out = value;
        }
    }
    None
}

#[cfg(test)]
mod band_tests {
    use super::decode_band;

    #[test]
    fn direct_band_writes_only_the_clipped_tile_with_tile_local_indices() {
        let pixels = [[1u8; 16], [2; 16], [3; 16], [4; 16]];
        let mut band = [[-1.0; 4]; 15];
        let failure = decode_band(&mut band, 5, 3, 2, &pixels, |(i, p)| [i as f32, f32::from(p[0]), 0.0, 1.0], |_| false);
        assert_eq!(failure, None);
        let mut expected = [[-1.0; 4]; 15];
        for (i, dst) in [3, 4, 8, 9].into_iter().enumerate() {
            expected[dst] = [i as f32, (i + 1) as f32, 0.0, 1.0];
        }
        assert_eq!(band, expected);
    }

    #[test]
    fn direct_band_reports_first_invalid_sample_before_writing_it() {
        let mut band = [[0.0; 4]; 8];
        let failure = decode_band(&mut band, 4, 1, 2, &[[1; 16]; 4], |(i, _)| [i as f32; 4], |v| v[3] > 1.0);
        assert_eq!(failure, Some((2, [2.0; 4])));
        assert_eq!(band[2], [1.0; 4]);
        assert_eq!(&band[4..], &[[0.0; 4]; 4]);
    }
}

/// Maps a film-buffer index to its full-frame sample and output pixel. Jobs
/// report both because a 2× raster has four paths per output footprint.
fn tiled_failure_pixel(index: usize, region: [u32; 4]) -> String {
    let [tile_x, tile_y, sampled_width, scale] = region.map(|v| v as usize);
    let sample_x = tile_x * scale + index % sampled_width;
    let sample_y = tile_y * scale + index / sampled_width;
    format!(
        "tile pixel {index}, full-frame sample ({sample_x}, {sample_y}), output pixel ({}, {}), tile origin ({tile_x}, {tile_y}), supersampling {scale}×",
        sample_x / scale,
        sample_y / scale,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StudioStrata {
    Both,
    Panels,
    Split,
}

impl StudioStrata {
    fn requested() -> Option<Self> {
        match std::env::var("SOLIDCRAFT_EXPERIMENTAL_STUDIO_STRATA").as_deref() {
            Ok("1") => Some(Self::Both),
            Ok("panels") => Some(Self::Panels),
            Ok("split") => Some(Self::Split),
            _ => None,
        }
    }
}

// Keep the PCG draw so panel coordinates and all subsequent draws keep
// their original dimensions. A separate digital shift for each film pixel
// gives every complete power-of-two prefix one draw per light-CDF stratum.
// Do not stratify paths conditioned on earlier transport decisions.
fn stratified_studio_shader(source: &str, mode: StudioStrata) -> Option<String> {
    let old = "let draw=random(&direct_rng);";
    let family = "let sample_map=hdr_diffuse && (!analytic || random(&hdri_rng)<0.5);";
    if source.matches(old).count() != 1 || source.matches(family).count() != 1 {
        return None;
    }
    // When HDR and panels share a diffuse vertex, assign one slot per
    // family in each pair. Randomize the order independently per pair
    // so one source does not always get the same camera sample parity.
    // The existing inverse probability remains two.
    let split = source.replace(
        family,
        r#"var sample_map=hdr_diffuse && (!analytic || random(&hdri_rng)<0.5);
    if primary_hit && hdr_diffuse && count>0u && !directional {
        let split_shift=hash32(film_pixel(film_xy(i)) ^ hash32(camera.dims.z ^ 0x48445253u));
        let pair_shift=hash32(split_shift ^ hash32(camera.dims.w >> 1u));
        sample_map=((camera.dims.w ^ pair_shift)&1u)==0u;
    }"#,
    );
    if mode == StudioStrata::Split {
        return Some(split);
    }
    let source = if mode == StudioStrata::Both { &split } else { source };
    let panels = source.replace(
        old,
        r#"var draw=random(&direct_rng);
        if primary_hit && count>1u && !directional {
            let panel_pixel=film_pixel(film_xy(i));
            let panel_shift=hash32(panel_pixel ^ hash32(camera.dims.z ^ 0x50414e4cu));
            let panel_index=select(camera.dims.w,camera.dims.w>>1u,hdr_diffuse);
            draw=f32((reverseBits(panel_index)^panel_shift)>>8u)/16777216.0;
        }"#,
    );
    // Only the paired family split guarantees one panel slot per pair.
    Some(if mode == StudioStrata::Panels {
        panels.replace("select(camera.dims.w,camera.dims.w>>1u,hdr_diffuse)", "camera.dims.w")
    } else {
        panels
    })
}

impl Drop for Run {
    fn drop(&mut self) {
        // Cancellation can land after readback and before the next trace.
        // Retire this run's transfer before releasing its buffers and work lease.
        if let Some(index) = self.tile_transfer.take()
            && self.gpu.available()
            && !std::thread::panicking()
        {
            let _ = self.wait_for(index, Duration::from_secs(5));
        }
    }
}

impl Run {
    pub(super) fn diagnostic_queue_empty(&self) -> Option<bool> {
        self.gpu.ensure_available().ok()?;
        let status = self.gpu.device.poll(wgpu::PollType::Poll).ok()?;
        self.gpu.available().then(|| status.is_queue_empty())
    }

    pub(super) fn new(
        gpu: Arc<Device>,
        camera: Vec<u8>,
        light_data: Vec<u8>,
        mut caustic_data: Option<Vec<u8>>,
        geometry: Vec<Triangle>,
        pixels: u32,
        depth: u32,
        layout: Option<(&LayoutCache, bool)>,
        texture_data: Option<Vec<u8>>,
        adaptive: Option<Arc<[u8]>>,
        aging: bool,
        hdr_data: Option<Vec<u8>>,
        cancel: &super::CancelToken,
    ) -> Result<Self> {
        // Device calls are synchronous. Stop between them without publishing
        // a partial pipeline set or starting the next expensive compilation.
        let check = |stage: &'static str| -> Result<()> {
            if let Err(error) = cancel.check() {
                if std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some() {
                    eprintln!("PERF_ROUTE,setup_cancelled,before={stage}");
                }
                return Err(error.into());
            }
            Ok(())
        };
        check("setup")?;
        gpu.ensure_available()?;
        let device = &gpu.device;
        // Report host work on the fresh-buffer path only. Scanline sessions
        // can update a subrange and already count their own logical writes.
        let timed = gpu.scanline_geometry.is_none() && std::env::var_os("SOLIDCRAFT_PENUMBRA_SETUP_TIMING").is_some_and(|v| v == "1");
        let clock = || timed.then(std::time::Instant::now);
        let micros = |start: Option<std::time::Instant>| start.map_or(0, |t| t.elapsed().as_micros());
        let setup_start = clock();
        let triangle_count = geometry.len();
        let recovery_sheets = gpu.recovers_scene() && geometry.iter().any(|t| t.optics_or_coat[3] < 0.0);
        let analytic_requested = std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_ANALYTIC_TRACE").as_deref() == Some(std::ffi::OsStr::new("1"))
            && caustic_data.is_none()
            && !gpu.recovers_scene()
            && traversal_specialization::analytic_camera(&camera)
            && geometry.iter().all(|t| t.optics_or_coat[3] <= 0.0 || t.brush[0] <= 0.0);
        let opaque_requested = std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_OPAQUE_TRACE").is_some_and(|v| v == "1")
            && caustic_data.is_none()
            && !gpu.recovers_scene()
            && traversal_specialization::opaque_camera(&camera)
            && geometry.iter().all(|t| t.optics_or_coat[3] == 0.0);
        let pack_start = clock();
        let (geo, mut node) = match layout {
            Some((cache, eligible)) => cache.pack(geometry, eligible)?,
            None => pack(geometry)?,
        };
        let pack_us = micros(pack_start);
        let binding_limit = gpu.geometry_binding_limit();
        if geo.len() as u64 > binding_limit || node.len() as u64 > binding_limit {
            return Err("Penumbra geometry buffers exceed the device binding envelope".into());
        }
        if texture_data.is_some() && (caustic_data.is_some() || !gpu.supports_texture_storage()) {
            return Err("unsupported Penumbra texture storage combination".into());
        }
        if let Some(budgets) = adaptive.as_ref() {
            let irradiance = caustic_data.as_mut().ok_or("adaptive qualification needs the caustic fixture")?;
            if budgets.len() != pixels as usize || irradiance.len() != 16 + 128 * 128 * 4 {
                return Err("unmatched adaptive fixture buffer".into());
            }
            irradiance.extend(budgets.iter().flat_map(|&b| f32::from(b).to_le_bytes()));
        }
        let source = if caustic_data.is_some() {
            std::borrow::Cow::Owned(
                SHADER
                    .replace("// PENUMBRA_FIXTURE_BINDING", include_str!("caustic_receiver_binding.wgsl"))
                    .replace("    // PENUMBRA_FIXTURE_SHADE", include_str!("caustic_receiver_shade.wgsl")),
            )
        } else if texture_data.is_some() {
            std::borrow::Cow::Owned(super::textured::shader(SHADER)?)
        } else {
            std::borrow::Cow::Borrowed(SHADER)
        };
        let source = if let Some(mode) = StudioStrata::requested()
            .filter(|_| adaptive.is_none() && caustic_data.is_none() && !gpu.uses_finite_tree())
        {
            let variant = stratified_studio_shader(&source, mode).ok_or("missing studio panel draw")?;
            if std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some() {
                eprintln!("{}", match mode {
                    StudioStrata::Both => "PERF_ROUTE,studio_strata",
                    StudioStrata::Panels => "PERF_ROUTE,studio_panels",
                    StudioStrata::Split => "PERF_ROUTE,studio_split",
                });
            }
            std::borrow::Cow::Owned(variant)
        } else {
            source
        };
        let source = if gpu.importance_lights {
            let from = "const IMPORTANCE_LIGHTS: bool = false;";
            if !source.contains(from) {
                return Err("missing light selection probe switch".into());
            }
            let mut selected = source.replace(from, "const IMPORTANCE_LIGHTS: bool = true;");
            if gpu.occlusion_hint {
                let from = "const OCCLUSION_LIGHTS: bool = false;";
                if !selected.contains(from) {
                    return Err("missing occlusion proposal switch".into());
                }
                selected = selected.replace(from, "const OCCLUSION_LIGHTS: bool = true;");
            }
            std::borrow::Cow::Owned(selected)
        } else {
            source
        };
        let source = if gpu.uses_finite_tree() {
            std::borrow::Cow::Owned(super::light_tree::compose(source.as_ref()).ok_or("missing finite light tree shader anchors")?)
        } else {
            source
        };
        let source = if adaptive.is_some() {
            let src = source.into_owned();
            let limit = "    let i=id.x;if i>=camera.dims.x*camera.dims.y{return;}";
            let filtered = format!("{limit}\n    if camera.dims.w>=u32(optical_receiver.irradiance[16384u+i]) {{return;}}");
            let mut s = src;
            for entry in ["primary", "accumulate"] {
                let key = format!("fn {entry}(@builtin(global_invocation_id) id: vec3<u32>) {{\n{limit}");
                if !s.contains(&key) {
                    return Err("adaptive shader remap cannot find stage".into());
                }
                let value = format!("fn {entry}(@builtin(global_invocation_id) id: vec3<u32>) {{\n{filtered}");
                s = s.replace(&key, &value);
            }
            let old = "    incoming.ids[i]=i;\n    if i==0u {atomicStore(&incoming.size,camera.dims.x*camera.dims.y);}";
            if !s.contains(old) {
                return Err("adaptive shader remap cannot find queue".into());
            }
            let new = "    if camera.dims.w<24u {\n        incoming.ids[i]=i;\n        if i==0u {atomicStore(&incoming.size,camera.dims.x*camera.dims.y);}\n    } else {\n        let offset=atomicAdd(&incoming.size,1u);\n        incoming.ids[offset]=i;\n    }";
            std::borrow::Cow::Owned(s.replace(old, new))
        } else {
            source
        };
        let source = if hdr_data.is_some() {
            if caustic_data.is_some() || !gpu.supports_hdr_storage(texture_data.is_some()) {
                return Err("unsupported Penumbra HDRI binding combination".into());
            }
            let stub = include_str!("hdr_stub.wgsl");
            let switch = "const HDR_ENABLED: bool = false;";
            if !source.contains(stub) || !source.contains(switch) {
                return Err("missing HDRI shader markers".into());
            }
            let binding = 8 + u32::from(texture_data.is_some());
            let hdr = include_str!("hdr_environment.wgsl").replace("HDR_BINDING", &binding.to_string());
            std::borrow::Cow::Owned(source.replace(stub, &hdr).replace(switch, "const HDR_ENABLED: bool = true;"))
        } else {
            source
        };
        let source: std::borrow::Cow<'_, str> = if aging {
            let switch = "const AGING_ENABLED: bool = false;";
            if !source.contains(switch) {
                return Err("missing aging support switch".into());
            }
            let mut active = source.replace(switch, "const AGING_ENABLED: bool = true;");
            active.push_str(aging_program()?);
            active.push_str(include_str!("aging_wavefront.wgsl"));
            std::borrow::Cow::Owned(active)
        } else {
            // Inactive shader never calls these definitions (constant branch).
            // WGSL still resolves their names, so keep the original mask program.
            let mut inactive = source.into_owned();
            inactive.push_str(aging_program()?);
            inactive.push_str(include_str!("aging_wavefront.wgsl"));
            std::borrow::Cow::Owned(inactive)
        };
        let source = if gpu.recovers_scene() {
            let from = "const RECOVER_OPTICAL_PATHS: bool = false;";
            if !source.contains(from) {
                return Err("missing optical path recovery switch".into());
            }
            std::borrow::Cow::Owned(source.replace(from, "const RECOVER_OPTICAL_PATHS: bool = true;"))
        } else {
            source
        };
        let source = if recovery_sheets {
            let switch = "const RECOVERY_SHEETS: bool = false;";
            if !source.contains(switch) {
                return Err("missing recovery sheets switch".into());
            }
            std::borrow::Cow::Owned(source.replace(switch, "const RECOVERY_SHEETS: bool = true;"))
        } else {
            source
        };
        let mut threaded_active = false;
        let source = if gpu.threaded_bvh
            && let Some(rewritten) = threaded_bvh::shader(&source)
            && let Some(converted) = threaded_bvh::convert(&node, triangle_count)
        {
            node = converted;
            threaded_active = true;
            gpu.threaded_conversions.fetch_add(1, Ordering::Relaxed);
            log::debug!("Penumbra canonical threaded BVH active");
            std::borrow::Cow::Owned(rewritten)
        } else {
            source
        };
        let mut analytic_trace = false;
        let source = if threaded_active
            && analytic_requested
            && let Some(s) = traversal_specialization::analytic_shader(&source)
        {
            analytic_trace = true;
            if std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some() {
                eprintln!("PERF_ROUTE,analytic_trace");
            }
            std::borrow::Cow::Owned(s)
        } else {
            source
        };
        let mut opaque_trace = false;
        let source = if threaded_active
            && opaque_requested
            && let Some(specialized) = traversal_specialization::opaque_shader(&source)
        {
            opaque_trace = true;
            if std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some() {
                eprintln!("PERF_ROUTE,opaque_trace");
            }
            std::borrow::Cow::Owned(specialized)
        } else {
            source
        };
        let source = if std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_UNROLLED_SLABS").is_some_and(|v| v == "1")
            && let Some(specialized) = traversal_specialization::unrolled_slabs(&source)
        {
            if std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some() {
                eprintln!("PERF_ROUTE,unrolled_slabs");
            }
            std::borrow::Cow::Owned(specialized)
        } else {
            source
        };
        let shadow_catcher = super::shadow_catcher::active(&camera);
        let source = if shadow_catcher {
            std::borrow::Cow::Owned(super::shadow_catcher::shader(&source).ok_or("missing Penumbra shadow catcher shader anchors")?)
        } else {
            source
        };
        check("resources")?;
        let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        // Compare final, post-specialization uploads across independent hosts
        // without exposing scene data or adding any GPU readbacks.
        if std::env::var_os("SOLIDCRAFT_PENUMBRA_INPUT_DIGESTS").is_some_and(|v| v == "1") {
            use sha2::{Digest, Sha256};
            let digest = |bytes: &[u8]| Sha256::digest(bytes);
            eprintln!(
                "penumbra.inputs pixels={pixels} shader={:x} camera={:x} geometry={:x} bvh={:x} lights={:x} caustics={:x} textures={:x} hdr={:x}",
                digest(source.as_bytes()),
                digest(&camera),
                digest(&geo),
                digest(&node),
                digest(&light_data),
                digest(caustic_data.as_deref().unwrap_or_default()),
                digest(texture_data.as_deref().unwrap_or_default()),
                digest(hdr_data.as_deref().unwrap_or_default()),
            );
        }
        let binding_count = 8 + u32::from(caustic_data.is_some() || texture_data.is_some()) + u32::from(hdr_data.is_some());
        // Retention is diagnostic-only; a cache hit requires exact generated
        // shader source and layout, on this same healthy Device.
        let retain = std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_PIPELINE_RESIDENCY").as_deref() == Some(std::ffi::OsStr::new("1"));
        let pipeline_start = clock();
        let cached = if retain { gpu.pipelines.lookup(&source, binding_count) } else { None };
        let miss = cached.is_none();
        if retain && std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some() {
            eprintln!("PERF_ROUTE,pipeline_cache,{}", if miss { "miss" } else { "hit" });
        }
        let pipelines = match cached {
            Some(pipelines) => pipelines,
            None => match Pipelines::new(device, &source, binding_count, check) {
                Ok(pipelines) => Arc::new(pipelines),
                Err(cancelled) => {
                    // Drain both scopes even on early return. A real device
                    // error must still be accounted for before reuse.
                    finish_setup_scopes(validation, allocation)?;
                    return Err(cancelled);
                }
            },
        };
        let pipeline_us = micros(pipeline_start);
        use wgpu::BufferUsages as B;
        let init = |label: &str, contents: &[u8], usage: B| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage })
        };
        let empty = |label, size, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false });
        let params = init("camera", &camera, B::UNIFORM | B::COPY_DST);
        // A queue write may allocate a fresh staging buffer per sample.
        // Keep a small immutable COPY_SRC for common ordinals, with the
        // original write path for arbitrarily long jobs.
        let ordinals = (std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_ORDINAL_TABLE").as_deref() == Some(std::ffi::OsStr::new("1"))).then(|| {
            let bytes: Vec<u8> = (0..512u32).flat_map(u32::to_le_bytes).collect();
            if std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some() {
                eprintln!("PERF_ROUTE,ordinal_table,{}", bytes.len());
            }
            init("sample ordinals", &bytes, B::COPY_SRC)
        });
        let (triangle_bytes, bvh_bytes) = (geo.len(), node.len());
        let init_start = clock();
        let ((triangles, triangle_lease), (bvh, bvh_lease)) = if let Some(cache) = &gpu.scanline_geometry {
            (cache.triangles.prepare(device, &gpu.queue, geo), cache.bvh.prepare(device, &gpu.queue, node))
        } else {
            ((init("triangles", &geo, B::STORAGE), None), (init("nodes", &node, B::STORAGE), None))
        };
        let init_us = micros(init_start);
        let paths = empty("path states", u64::from(pixels) * 144, B::STORAGE);
        // The opt-in occupancy probe copies the existing queue header.
        let occupancy = gpu.timestamp_reserve_bytes() != 0
            && std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_GPU_OCCUPANCY").as_deref() == Some(std::ffi::OsStr::new("1"));
        let queue_usage = B::STORAGE | B::COPY_DST | if occupancy { B::COPY_SRC } else { B::empty() };
        let q0 = empty("even queue", 4 + u64::from(pixels) * 4, queue_usage);
        let q1 = empty("odd queue", 4 + u64::from(pixels) * 4, queue_usage);
        let film_bytes = u64::from(pixels) * super::shadow_catcher::film_stride(gpu.recovers_scene(), shadow_catcher);
        let film = empty("linear film", film_bytes, B::STORAGE | B::COPY_SRC | B::COPY_DST);
        let readback = empty("readback", film_bytes, B::COPY_DST | B::MAP_READ);
        let lights = init("studio lights", &light_data, B::UNIFORM);
        let (auxiliary, atlas_lease) = if let Some(data) = caustic_data.as_ref() {
            (Some(init("fixture caustic irradiance", data, B::STORAGE)), None)
        } else if let Some(data) = texture_data {
            match &gpu.scanline_atlas {
                Some(cache) => {
                    let (buffer, lease) = cache.prepare(device, &gpu.queue, data);
                    (Some(buffer), lease)
                }
                None => (Some(init("immutable planar textures", &data, B::STORAGE)), None),
            }
        } else {
            if let Some(cache) = &gpu.scanline_atlas {
                cache.discard();
            }
            (None, None)
        };
        let hdr = hdr_data.as_ref().map(|data| init("immutable HDRI table", data, B::STORAGE));
        let group = |a: &wgpu::Buffer, b: &wgpu::Buffer| {
            let mut all = vec![&params, &triangles, &bvh, &paths, a, b, &film, &lights];
            all.extend(auxiliary.iter());
            all.extend(hdr.iter());
            let entries: Vec<_> =
                all.iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipelines.layout, entries: &entries })
        };
        let even = group(&q0, &q1);
        let odd = group(&q1, &q0);
        // The queue probe reports dense launch denominators; do not combine
        // it with this selective scheduler. Adaptive routes also stay dense.
        let sparse_tail = (gpu.sparse_tail && depth > 3 && !occupancy && adaptive.is_none()).then(|| sparse_tail::SparseTail::new(device, &q0, &q1));
        let timestamp_profile =
            if gpu.timestamp_reserve_bytes() != 0 { gpu_timestamps::Profile::new(device, &gpu.queue, depth, occupancy) } else { None };
        if gpu.timestamp_reserve_bytes() != 0 && timestamp_profile.is_none() {
            log::warn!("Penumbra GPU timestamps unavailable for this run");
        }
        finish_setup_scopes(validation, allocation)?;
        gpu.ensure_available()?;
        check("publish")?;
        if retain && miss {
            gpu.pipelines.publish(&source, binding_count, &pipelines);
        }
        if timed {
            eprintln!(
                "penumbra.setup triangles={triangle_count} triangle_bytes={triangle_bytes} bvh_bytes={bvh_bytes} pack_us={pack_us} pipeline_us={pipeline_us} pipeline_hit={} init_us={init_us} setup_us={}",
                u8::from(!miss),
                micros(setup_start),
            );
        }
        // Long paths remain cancellable at each complete sample, including
        // when an experimental multi-sample submission was requested.
        let batch_limit = if adaptive.is_some() || depth > 16 { 1 } else { super::sample_batch::configured_limit() };
        Ok(Self {
            gpu,
            params,
            ordinals,
            primitive_buffer: triangles,
            bvh,
            q0,
            q1,
            film,
            readback,
            alternate: None,
            film_bytes,
            even,
            odd,
            pipelines,
            atlas_lease,
            geometry_leases: (triangle_lease, bvh_lease),
            pixels,
            depth,
            adaptive,
            batch_limit,
            timestamp_profile,
            sparse_tail,
            threaded_active,
            shadow_catcher,
            tile_transfer: None,
            opaque_trace,
            analytic_trace,
            sample: 0,
        })
    }
    /// Only after the last snapshot has completed and the sink accepted
    /// every row. Do not return an atlas on cancellation or setup failure.
    pub(super) fn finish_scanlines(mut self) {
        let lease = self.atlas_lease.take();
        let (triangle_lease, bvh_lease) = (self.geometry_leases.0.take(), self.geometry_leases.1.take());
        let gpu = self.gpu.clone();
        drop(self);
        if gpu.available()
            && let Some(cache) = &gpu.scanline_atlas
            && let Some(entry) = lease
        {
            cache.publish(entry);
        }
        if gpu.available()
            && let Some(cache) = &gpu.scanline_geometry
        {
            if let Some(entry) = triangle_lease {
                cache.triangles.publish(entry);
            }
            if let Some(entry) = bvh_lease {
                cache.bvh.publish(entry);
            }
        }
    }
    // Keep shader pipelines, scene buffers and flight scratch across all tiles.
    pub(super) fn reset_tile(&mut self, camera: &[u8], pixels: u32) -> Result<()> {
        self.reset_for_read(camera, pixels, false)
    }
    pub(super) fn reset_for_read(&mut self, camera: &[u8], pixels: u32, queued: bool) -> Result<()> {
        self.gpu.ensure_available()?;
        if self.adaptive.is_some()
            || pixels == 0
            || u64::from(pixels) * self.film_stride() > self.film_bytes
            || camera.len() as u64 != self.params.size()
            || self.shadow_catcher != super::shadow_catcher::active(camera)
        {
            return Err("invalid wavefront tile reset".into());
        }
        if self.analytic_trace && !traversal_specialization::analytic_camera(camera) {
            return Err("incompatible camera for analytic traversal".into());
        }
        if self.opaque_trace && !traversal_specialization::opaque_camera(camera) {
            return Err("optical camera cannot reuse an opaque-specialized pipeline".into());
        }
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        encoder.clear_buffer(&self.film, 0, None);
        if std::env::var_os("SOLIDCRAFT_PENUMBRA_INPUT_DIGESTS").is_some_and(|v| v == "1") {
            use sha2::{Digest, Sha256};
            eprintln!("penumbra.tile pixels={pixels} camera={:x}", Sha256::digest(camera));
        }
        self.gpu.queue.write_buffer(&self.params, 0, camera);
        let clear = self.gpu.queue.submit([encoder.finish()]);
        if queued {
            self.tile_transfer = Some(clear);
        } else {
            self.wait(clear)?;
            self.tile_transfer = None;
        }
        self.pixels = pixels;
        self.sample = 0;
        Ok(())
    }
    fn wait(&self, index: wgpu::SubmissionIndex) -> Result<()> {
        self.wait_for(index, Duration::from_secs(30))
    }
    fn wait_for(&self, index: wgpu::SubmissionIndex, timeout: Duration) -> Result<()> {
        if let Err(error) = self.gpu.device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: Some(timeout) }) {
            self.gpu.healthy.store(false, Ordering::Release);
            return Err(error.into());
        }
        self.gpu.ensure_available()
    }
    pub(super) fn pass(&mut self) -> Result<()> {
        self.pass_batch(1)
    }
    pub(super) fn pass_until(&mut self, total: u32, preview_checkpoints: bool) -> Result<()> {
        let count = super::sample_batch::next_count(self.sample, total, self.batch_limit, preview_checkpoints);
        self.pass_batch(count)
    }
    fn pass_batch(&mut self, count: u32) -> Result<()> {
        self.pass_during(count, None, |_, _| Ok(()))
    }
    pub(super) fn pass_tile(
        &mut self,
        total: u32,
        read: Option<TileRead>,
        timing: Option<&mut super::batch_timing::Batch>,
        band: &mut [[f32; 4]],
        stride: usize,
    ) -> Result<()> {
        let count = super::sample_batch::next_count(self.sample, total, self.batch_limit, false);
        self.pass_during(count, timing, |run, mut timing| {
            let Some(read) = read else { return Ok(()) };
            if let Some(copy) = read.copy {
                run.wait(copy)?;
            }
            read.ready.recv_timeout(Duration::from_secs(5))??;
            if let Some(t) = timing.as_deref_mut() {
                t.previous_ready(std::time::Instant::now());
            }
            run.decode_read(
                &read.buffer,
                read.pixels,
                read.sample,
                Some(read.region),
                ReadTarget::Band { rows: band, stride, coverage: None },
                timing,
            )?;
            Ok(())
        })
    }
    fn pass_during(
        &mut self,
        count: u32,
        mut timing: Option<&mut super::batch_timing::Batch>,
        during: impl FnOnce(&Self, Option<&mut super::batch_timing::Batch>) -> Result<()>,
    ) -> Result<()> {
        self.gpu.ensure_available()?;
        if !(1..=super::sample_batch::MAX_BATCH).contains(&count) {
            return Err("invalid wavefront sample batch".into());
        }
        let end = self.sample.checked_add(count).ok_or("wavefront sample ordinal overflow")?;
        // Each ordinal gets its own write + submit. A single shared uniform
        // write before a combined submission would change the RNG sequence.
        // Wait for the last submission, which also completes earlier ones.
        let start = self.timestamp_profile.as_ref().map(|_| std::time::Instant::now());
        let mut last = self.submit_sample(self.sample, 0);
        for ordinal in self.sample + 1..end {
            last = self.submit_sample(ordinal, ordinal - self.sample);
        }
        let mapped = self.timestamp_profile.as_ref().map(|p| p.map(count));
        // Include mapping registration in the host submission interval.
        let submit = start.map(|t| t.elapsed());
        let wait_start = self.timestamp_profile.as_ref().map(|_| std::time::Instant::now());
        if let Some(t) = timing.as_deref_mut() {
            t.submitted(std::time::Instant::now());
        }
        let previous = during(self, timing.as_deref_mut());
        self.wait(last)?;
        self.tile_transfer = None;
        if let Some(t) = timing.as_deref_mut() {
            t.completed(std::time::Instant::now());
        }
        previous?;
        if let (Some(profile), Some(mapped), Some(submit), Some(wait_start)) = (&mut self.timestamp_profile, mapped, submit, wait_start) {
            let span = profile.collect(count, self.pixels, mapped, submit, wait_start.elapsed())?;
            if let Some(t) = timing {
                t.gpu_ns = Some(span);
            }
        }
        if let Some(sparse) = &mut self.sparse_tail {
            sparse.completed(count, self.depth);
        }
        self.sample = end;
        Ok(())
    }
    fn submit_sample(&self, ordinal: u32, slot: u32) -> wgpu::SubmissionIndex {
        let block_count = self.pixels.div_ceil(64);
        let mut pass_index = 0;
        let mut dispatch =
            |encoder: &mut wgpu::CommandEncoder, group: &wgpu::BindGroup, pipeline: &wgpu::ComputePipeline, indirect: Option<&wgpu::Buffer>| {
                let timestamp_writes = self.timestamp_profile.as_ref().map(|p| p.writes(slot, pass_index));
                pass_index += 1;
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, group, &[]);
                if let Some(args) = indirect {
                    pass.dispatch_workgroups_indirect(args, 0);
                } else {
                    pass.dispatch_workgroups(block_count, 1, 1);
                }
            };
        let queue = &self.gpu.queue;
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let offset = u64::from(ordinal) * 4;
        if let Some(table) = self.ordinals.as_ref().filter(|table| offset + 4 <= table.size()) {
            encoder.copy_buffer_to_buffer(table, offset, &self.params, 124, 4);
        } else {
            queue.write_buffer(&self.params, 124, &ordinal.to_le_bytes());
        }
        if self.adaptive.is_some() && ordinal >= 24 {
            encoder.clear_buffer(&self.q0, 0, Some(4));
        }
        dispatch(&mut encoder, &self.even, &self.pipelines.primary, None);
        if let Some(profile) = &self.timestamp_profile {
            profile.record_queue(&mut encoder, slot, 0, &self.q0);
        }
        for b in 0..self.depth {
            let (bind, next) = if b % 2 == 0 { (&self.even, &self.q1) } else { (&self.odd, &self.q0) };
            encoder.clear_buffer(next, 0, Some(4));
            let indirect = self.sparse_tail.as_ref().and_then(|s| s.prepare(&mut encoder, b));
            dispatch(&mut encoder, bind, &self.pipelines.intersect, indirect);
            // Shade reads this incoming queue and only appends to outgoing.
            // Reuse the same arguments for shadow without another producer.
            dispatch(&mut encoder, bind, &self.pipelines.shade, None);
            dispatch(&mut encoder, bind, &self.pipelines.shadow, indirect);
            if let Some(profile) = &self.timestamp_profile {
                profile.record_queue(&mut encoder, slot, b + 1, next);
            }
        }
        dispatch(&mut encoder, &self.even, &self.pipelines.sum, None);
        if let Some(profile) = &self.timestamp_profile {
            profile.resolve(&mut encoder, slot);
        }
        queue.submit([encoder.finish()])
    }
    pub(super) fn emit_gpu_profile(&self) {
        if let Some(sparse) = &self.sparse_tail {
            sparse.emit();
        }
        if let Some(profile) = &self.timestamp_profile {
            profile.emit();
        }
    }
    fn film_stride(&self) -> u64 {
        super::shadow_catcher::film_stride(self.gpu.recovers_scene(), self.shadow_catcher)
    }
    pub(super) fn snapshot(&self, coverage: Option<&mut [f32]>) -> Result<Vec<[f32; 4]>> {
        let mut image = Vec::new();
        self.snapshot_into(None, ReadTarget::Image(&mut image, coverage))?;
        Ok(image)
    }
    pub(super) fn snapshot_in_tile(&self, x: u32, y: u32, width: u32, scale: u32) -> Result<Vec<[f32; 4]>> {
        let mut image = Vec::new();
        self.snapshot_into(Some([x, y, width * scale, scale]), ReadTarget::Image(&mut image, None))?;
        Ok(image)
    }
    pub(super) fn snapshot_to_band(
        &self,
        x: u32,
        y: u32,
        width: u32,
        rows: &mut [[f32; 4]],
        stride: usize,
        coverage: Option<&mut [f32]>,
    ) -> Result<()> {
        self.snapshot_into(Some([x, y, width, 1]), ReadTarget::Band { rows, stride, coverage })
    }
    fn snapshot_into(&self, region: Option<[u32; 4]>, target: ReadTarget<'_>) -> Result<()> {
        if self.sample == 0 {
            return Err("wavefront film contains no completed pass".into());
        }
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let read_bytes = u64::from(self.pixels) * self.film_stride();
        encoder.copy_buffer_to_buffer(&self.film, 0, &self.readback, 0, read_bytes);
        let index = self.gpu.queue.submit([encoder.finish()]);
        let slice = self.readback.slice(..read_bytes);
        let (send, recv) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = send.send(r);
        });
        self.wait(index)?;
        recv.recv_timeout(Duration::from_secs(5))??;
        self.decode_read(&self.readback, self.pixels, self.sample, region, target, None)
    }
    pub(super) fn begin_read(&mut self, region: [u32; 4], mode: u8) -> Result<TileRead> {
        if self.sample == 0 || self.adaptive.is_some() || self.gpu.recovers_scene() || self.shadow_catcher {
            return Err("invalid deferred tile".into());
        }
        if mode == 2 {
            let other = self.alternate.get_or_insert_with(|| {
                self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("alternate tile readback"),
                    size: self.film_bytes,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                })
            });
            std::mem::swap(&mut self.readback, other);
        }
        let bytes = u64::from(self.pixels) * 16;
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.film, 0, &self.readback, 0, bytes);
        let copy = self.gpu.queue.submit([encoder.finish()]);
        self.tile_transfer = Some(copy.clone());
        let (send, ready) = std::sync::mpsc::channel();
        self.readback.slice(..bytes).map_async(wgpu::MapMode::Read, move |r| {
            let _ = send.send(r);
        });
        // Queued mode relies on copy -> clear -> trace queue order. Poll the copy
        // after submitting the next trace. Other modes wait at reset.
        Ok(TileRead { copy: (mode == 3).then_some(copy), buffer: self.readback.clone(), ready, pixels: self.pixels, sample: self.sample, region })
    }
    fn decode_read(
        &self,
        buffer: &wgpu::Buffer,
        pixel_count: u32,
        sample: u32,
        region: Option<[u32; 4]>,
        target: ReadTarget<'_>,
        mut timing: Option<&mut super::batch_timing::Batch>,
    ) -> Result<()> {
        let image_bytes = pixel_count as usize * 16;
        let read_bytes = u64::from(pixel_count) * self.film_stride();
        let slice = buffer.slice(..read_bytes);
        let mapped = slice.get_mapped_range()?;
        let mut scratch = Vec::new();
        let (image, mut band, coverage) = match target {
            ReadTarget::Image(v, coverage) => (v, None, coverage),
            ReadTarget::Band { rows, stride, coverage } => {
                let Some([x, _, width, 1]) = region else {
                    drop(mapped);
                    buffer.unmap();
                    return Err("direct film output requires a 1x tile".into());
                };
                let (x, width) = (x as usize, width as usize);
                if width == 0
                    || x > stride
                    || width > stride - x
                    || !(pixel_count as usize).is_multiple_of(width)
                    || pixel_count as usize / width > rows.len() / stride
                {
                    drop(mapped);
                    buffer.unmap();
                    return Err("tile exceeds its output band".into());
                }
                (&mut scratch, Some((rows, stride, x, width)), coverage)
            }
        };
        let pixels = mapped[..image_bytes].as_chunks::<16>().0;

        let adaptive = self.adaptive.as_deref();
        let decode = |(i, pixel): (usize, &[u8; 16])| {
            let mut v = [0.0; 4];
            let denom = adaptive.map_or(sample, |a| sample.min(u32::from(a[i]))) as f32;
            for (value, bytes) in v.iter_mut().zip(pixel.as_chunks::<4>().0) {
                *value = f32::from_le_bytes(*bytes) / denom;
            }
            v
        };
        let invalid = |v: &[f32; 4]| !v.iter().all(|x| x.is_finite() && *x >= 0.0) || v[3] > 1.0;
        let failure = if self.gpu.tiled_final
            && region.is_some()
            && pixels.len() >= 65536
            && std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_PARALLEL_DECODE").is_some_and(|v| v == "1")
            && let Some(pool) = super::film::display_pool()
        {
            use rayon::prelude::*;
            image.try_reserve_exact(pixel_count as usize)?;
            pool.install(|| {
                pixels.par_iter().enumerate().with_min_len(4096).map(decode).collect_into_vec(image);
                image.par_iter().with_min_len(4096).position_first(invalid).map(|i| (i, image[i]))
            })
        } else if let Some((rows, stride, x, width)) = &mut band {
            decode_band(rows, *stride, *x, *width, pixels, decode, invalid)
        } else {
            image.try_reserve_exact(pixel_count as usize)?;
            let mut bad = None;
            for (i, pixel) in pixels.iter().enumerate() {
                let v = decode((i, pixel));
                if invalid(&v) {
                    bad = Some((i, v));
                    break;
                }
                image.push(v);
            }
            bad
        };
        if let Some((i, v)) = failure {
            let pixel = region.map_or_else(|| format!("pixel {i}"), |r| tiled_failure_pixel(i, r));
            let error =
                format!("wavefront invalid linear film or diagnostics at {pixel} after {} passes: {:?}", sample, v.map(|x| x * sample as f32));
            drop(mapped);
            buffer.unmap();
            return Err(error.into());
        }
        if let Some(out) = coverage {
            let (stride, x, width) = band.as_ref().map_or((pixels.len(), 0, pixels.len()), |(_, stride, x, width)| (*stride, *x, *width));
            if !self.shadow_catcher || !decode_product(&mapped[image_bytes..], sample, out, stride, x, width) {
                drop(mapped);
                buffer.unmap();
                return Err("invalid product coverage plane".into());
            }
        }
        if self.gpu.recovers_scene() {
            // Only inspect the existing diagnostic plane. No extra GPU
            // readback or per-pixel allocation on a clean film.
            let mut first = None;
            let mut affected = 0usize;
            let mut recovered = 0.0f64;
            for (i, record) in mapped[image_bytes..].as_chunks::<16>().0.iter().enumerate() {
                let [a, b, c, d, ..] = *record;
                let count = f32::from_le_bytes([a, b, c, d]);
                if count > 0.0 {
                    first.get_or_insert(i);
                    affected += 1;
                    recovered += f64::from(count);
                }
            }
            if let Some(i) = first {
                let location = region.map_or_else(|| format!("pixel {i}"), |r| tiled_failure_pixel(i, r));
                log::warn!(
                    "Penumbra retained finite contributions from {recovered:.0} ambiguous optical paths across {affected} pixels after {} passes, first at {location}",
                    self.sample
                );
            }
        }
        drop(mapped);
        buffer.unmap();
        if let Some(t) = timing.as_deref_mut() {
            t.decoded(std::time::Instant::now());
        }
        // Only the opt-in parallel decoder materializes a separate 1× tile.
        if let Some((rows, stride, x, width)) = band
            && !image.is_empty()
        {
            for (j, row) in image.chunks_exact(width).enumerate() {
                let start = j * stride + x;
                rows[start..start + row.len()].copy_from_slice(row);
            }
        }
        if let Some(t) = timing {
            t.merged(std::time::Instant::now());
        }
        Ok(())
    }
}

#[path = "parallel_layout.rs"]
mod parallel_layout;

#[cfg(test)]
#[path = "scanline_layout_tests.rs"]
mod scanline_layout_tests;

#[cfg(test)]
mod layout_tests {
    use super::*;
    fn tri(i: u32) -> Triangle {
        let x = (i / 3) as f32;
        Triangle {
            capture_index: 0,
            occurrence: i + 1,
            ggx_alpha: 0.0,
            dielectric_f0: 0.0,
            passive_stage: false,
            multiple_scattering: false,
            caustic_receiver_front: false,
            brush: [0.0; 4],
            vertices: [[x, 0.0, 0.0], [x, 1.0, 0.0], [x, 0.0, 1.0]],
            color: [0.2, 0.3, 0.4, 0.0],
            normals: [[0.0; 3]; 3],
            optics_or_coat: [0.0; 4],
        }
    }
    #[test]
    fn certified_caustic_front_tag_survives_bvh_reorder_and_rounded_plane_mismatch() {
        use cad_geom::mesh_qualification::{Axis3, certify_box_front};
        let lo = [-6.0, -18.0, 40.0];
        let hi = [122.0, -17.8, 168.0];
        let corners: [[f64; 3]; 8] = std::array::from_fn(|m| {
            std::array::from_fn(|axis| if m & (1 << axis) == 0 { lo[axis] + if axis == 1 { 1e-6 } else { 0.0 } } else { hi[axis] })
        });
        let mut faces =
            [[0, 4, 6], [0, 6, 2], [1, 3, 7], [1, 7, 5], [0, 1, 5], [0, 5, 4], [2, 6, 7], [2, 7, 3], [0, 2, 3], [0, 3, 1], [4, 5, 7], [4, 7, 6]];
        let origin_y = -1042.0 - 2_f64.powi(-14);
        let packed_centre_y = (lo[1] - origin_y) as f32;
        let packed_front_y = (corners[0][1] - origin_y) as f32;
        assert_eq!(packed_front_y - packed_centre_y, f32::EPSILON * 1024.0);
        let cache = LayoutCache::default();
        for order in [false, true] {
            if order {
                faces.reverse();
            }
            let front = certify_box_front(corners, &faces, lo, hi, 2e-6, Axis3::Y).unwrap();
            let records: Vec<_> = faces
                .iter()
                .enumerate()
                .map(|(i, face)| {
                    let mut t = tri(0);
                    t.vertices = face.map(|idx| {
                        let p = corners[idx as usize];
                        [p[0] as f32, (p[1] - origin_y) as f32, p[2] as f32]
                    });
                    t.caustic_receiver_front = front.contains(&i);
                    t
                })
                .collect();
            let packed = pack(records.clone()).unwrap();
            assert_eq!(cache.pack(records.clone(), true).unwrap(), packed);
            assert_eq!(cache.pack(records.clone(), true).unwrap(), packed);
            let mut no_receiver = records.clone();
            for record in &mut no_receiver {
                record.caustic_receiver_front = false;
            }
            let untagged = cache.pack(no_receiver.clone(), true).unwrap();
            assert_eq!(untagged, pack(no_receiver).unwrap());
            assert_eq!(untagged.1, packed.1);
            assert!(untagged.0.as_chunks::<{ TRIANGLE_BYTES as usize }>().0.iter().all(|record| record[124..128] == [0; 4]));
            assert_eq!(cache.pack(records, true).unwrap(), packed);
            let mut tags = 0;
            for record in packed.0.as_chunks::<{ TRIANGLE_BYTES as usize }>().0 {
                let float = |at| f32::from_le_bytes(record[at..at + 4].try_into().unwrap());
                let front_vertices = [4, 20, 36].into_iter().all(|at| float(at) == packed_front_y);
                let tag = float(124); // Triangle.nc.w; 7 vec4s, then .w
                assert_eq!(tag, f32::from(u8::from(front_vertices)));
                tags += usize::from(tag == 1.0);
            }
            assert_eq!(tags, 2);
        }
    }

    #[test]
    fn exact_reuse_reapplies_the_permutation_to_fresh_appearance() {
        let cache = LayoutCache::default();
        let a: Vec<_> = (0..51).map(tri).collect(); // repeated centroids stress tie order
        let mut b = a.clone();
        let data = cache.pack(a, true).unwrap();
        b[13].color = [0.6, 0.2, 0.1, 0.0];
        b[13].ggx_alpha = 0.25;
        b[13].dielectric_f0 = 0.04;
        b[13].optics_or_coat = [0.70, 0.12_f32.powi(2), 0.04, 0.0];
        b[13].normals = [[1.0, 0.0, 0.0]; 3];
        let hit = cache.pack(b.clone(), true).unwrap();
        assert_ne!(data.0, hit.0);
        assert_eq!(data.1, hit.1);
        assert_eq!(pack(b).unwrap(), hit);
        let s = cache.snapshot().unwrap();
        assert_eq!(s.bvh_builds, 1);
        assert_eq!(s.layout_hits, 1);
        assert_eq!(s.triangle_records_packed, 102);
    }
    #[test]
    fn key_keeps_bitwise_geometry_occurrence_and_capture_order() {
        let cache = LayoutCache::default();
        let mut a: Vec<_> = (0..30).map(tri).collect();
        cache.pack(a.clone(), true).unwrap();
        a[0].vertices[0][0] = f32::from_bits(1);
        cache.pack(a.clone(), true).unwrap();
        a[4].occurrence += 7;
        cache.pack(a.clone(), true).unwrap();
        a.swap(5, 6);
        cache.pack(a, true).unwrap();
        let s = cache.snapshot().unwrap();
        assert_eq!(s.bvh_builds, 4);
        assert_eq!(s.layout_hits, 0);
    }
    #[test]
    fn rigid_subassembly_motion_refits_byte_for_byte_across_frames() {
        let cache = LayoutCache::default();
        let base: Vec<_> = (0..60).map(tri).collect();
        cache.pack(base.clone(), true).unwrap();
        for frame in 1..=16 {
            let mut moved = base.clone();
            for t in &mut moved[30..] {
                for v in &mut t.vertices {
                    v[0] += frame as f32 * 0.125;
                }
            }
            moved[31].color = [0.7, 0.6, 0.5, 0.0];
            assert_eq!(cache.pack(moved.clone(), true).unwrap(), pack(moved).unwrap());
        }
        let stats = cache.snapshot().unwrap();
        assert_eq!((stats.bvh_builds, stats.refits), (1, 16));
    }

    #[test]
    fn refit_declines_a_changed_split_axis_or_tie_relation() {
        let cache = LayoutCache::default();
        let base: Vec<_> = (0..60).map(tri).collect();
        cache.pack(base.clone(), true).unwrap();
        let mut moved = base.clone();
        for t in &mut moved {
            for v in &mut t.vertices {
                v[1] *= 32.0;
            }
        }
        assert_eq!(cache.pack(moved.clone(), true).unwrap(), pack(moved).unwrap());
        let mut tied = base;
        tied[1].vertices[0][0] += 0.5;
        assert_eq!(cache.pack(tied.clone(), true).unwrap(), pack(tied).unwrap());
        let stats = cache.snapshot().unwrap();
        assert_eq!((stats.bvh_builds, stats.refits), (3, 0));
    }

    #[test]
    fn bypass_does_not_evict_or_grow_the_resident_entry() {
        let cache = LayoutCache::default();
        let a: Vec<_> = (0..LAYOUT_TRIANGLES as u32).map(tri).collect();
        cache.pack(a.clone(), true).unwrap();
        let before = cache.snapshot().unwrap().retained_bytes;
        assert!(before > 0 && before <= LAYOUT_BYTES);
        let mut big = a.clone();
        big.push(tri(LAYOUT_TRIANGLES as u32));
        cache.pack(big, true).unwrap();
        cache.pack(a.clone(), false).unwrap();
        cache.pack(a, true).unwrap();
        let s = cache.snapshot().unwrap();
        assert_eq!(s.bypasses, 2);
        assert_eq!(s.bvh_builds, 3);
        assert_eq!(s.layout_hits, 1);
        assert_eq!(s.retained_bytes, before);
    }
}

#[cfg(test)]
mod tiled_diagnostic_tests {
    use super::*;
    #[test]
    fn receiver_coverage_preserves_recovery_and_fills_partial_tiles() {
        let records = |counts: &[f32]| counts.iter().flat_map(|&p| [7.0_f32, p, 0.0, 0.0]).flat_map(f32::to_le_bytes).collect::<Vec<_>>();
        let mut band = [-1.0; 6];
        assert!(decode_product(&records(&[0., 8., 4., 16.]), 16, &mut band, 3, 0, 2));
        assert!(decode_product(&records(&[1., 2.]), 16, &mut band, 3, 2, 1));
        assert_eq!(band, [0., 0.5, 0.0625, 0.25, 1., 0.125]);
        // A clipped final band reuses the allocation and the current sample count.
        assert!(decode_product(&records(&[1., 2., 3.]), 3, &mut band, 3, 0, 3));
        assert_eq!(&band[..3], &[1. / 3., 2. / 3., 1.]);
        for invalid in [f32::NAN, -1., 1.5, 17.] {
            assert!(!decode_product(&records(&[invalid]), 16, &mut band, 1, 0, 1));
        }
        assert!(!decode_product(&records(&[0.]), 0, &mut band, 1, 0, 1));
        assert!(!decode_product(&records(&[0.]), 1, &mut band, 3, 3, 1));
        assert!(!decode_product(&records(&[0.]), 1, &mut band[..2], 3, 0, 1));
        assert!(!decode_product(&records(&[0.])[..15], 1, &mut band, 1, 0, 1));
    }

    #[test]
    fn addresses_match_nonzero_tiles_and_supersampling() {
        let p = tiled_failure_pixel(2 * 64 + 13, [256, 128, 64, 2]);
        assert!(p.contains("full-frame sample (525, 258)"));
        assert!(p.contains("output pixel (262, 129)"));
        let p = tiled_failure_pixel(2 * 18 + 13, [768, 384, 18, 1]);
        assert!(p.contains("full-frame sample (781, 386)"));
        assert!(p.contains("output pixel (781, 386)"));
    }
}

#[test]
fn penumbra_final_shader_variants_validate_without_a_device() {
    let textured = super::textured::shader(SHADER).unwrap();
    assert_ne!(textured, SHADER);
    let catcher = super::shadow_catcher::shader(SHADER).unwrap();
    assert!(super::shadow_catcher::shader(&catcher).is_none());
    assert!(super::shadow_catcher::shader(&[SHADER, SHADER].concat()).is_none());
    let counter = "film[camera.dims.x*camera.dims.y+i].y+=1.0;";
    assert!(!SHADER.contains(counter));
    assert_eq!(catcher.matches(counter).count(), 1);
    assert!(catcher.contains("ray.state.z!=2u && ray.value.w>0.0"));
    let recovered = catcher.replace("const RECOVER_OPTICAL_PATHS: bool = false;", "const RECOVER_OPTICAL_PATHS: bool = true;");
    assert_ne!(catcher, recovered);
    let mut variants = vec![SHADER.to_owned(), textured.clone(), catcher, recovered];
    for mode in [StudioStrata::Both, StudioStrata::Panels, StudioStrata::Split] {
        assert!(stratified_studio_shader(&[SHADER, SHADER].concat(), mode).is_none());
        for base in [SHADER, textured.as_str()] {
            let variant = stratified_studio_shader(base, mode).unwrap();
            assert!(stratified_studio_shader(&variant, mode).is_none());
            assert_eq!(variant.contains("let panel_shift="), mode != StudioStrata::Split);
            assert_eq!(variant.contains("let split_shift="), mode != StudioStrata::Panels);
            assert_eq!(
                variant.contains("let pair_shift=hash32(split_shift ^ hash32(camera.dims.w >> 1u));"),
                mode != StudioStrata::Panels
            );
            assert_eq!(
                variant.contains("sample_map=((camera.dims.w ^ pair_shift)&1u)==0u;"),
                mode != StudioStrata::Panels
            );
            assert_eq!(variant.contains("let panel_index=camera.dims.w;"), mode == StudioStrata::Panels);
            variants.push(variant);
        }
    }
    for source in variants.iter().map(String::as_str) {
        let source = &[source, "\n", aging_program().unwrap(), include_str!("aging_wavefront.wgsl")].concat();
        let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
    }
}
mod display_filter;
pub(super) use display_filter::DisplayFilter;
