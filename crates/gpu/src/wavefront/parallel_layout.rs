//! Experimental deterministic parallel construction of Penumbra's median BVH.
//! Explicit diagnostic opt-in; the serial route remains the default.
//! The existing primitive ordering, node indices, and bitwise bounds are the contract.

use super::{NODE_BYTES, Node, Result, Triangle, build_layout, centroid, split_axis, triangle_bounds, words};

// Only one experimental preparation at a time per process. Other jobs keep
// their original serial path rather than waiting on the pool. Reuse at most
// eight workers; never initialize the global Rayon pool from this path.
const MIN_TRIANGLES: usize = 65_536;
const SPLIT_THRESHOLD: usize = 8_192;
static PREPARATION_LEASE: std::sync::Mutex<()> = std::sync::Mutex::new(());
static PREPARATION_POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
#[cfg(test)]
static RUNTIME_TEST_LEASE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn preparation_pool() -> Option<&'static rayon::ThreadPool> {
    PREPARATION_POOL
        .get_or_init(|| {
            let threads = std::thread::available_parallelism().ok()?.get().min(8);
            if threads < 2 {
                return None;
            }
            rayon::ThreadPoolBuilder::new().num_threads(threads).build().ok()
        })
        .as_ref()
}

pub(super) fn try_pack(triangles: &mut [Triangle]) -> Option<Result<(Vec<u8>, Vec<u8>)>> {
    if triangles.len() < MIN_TRIANGLES || triangles.len() > u32::MAX as usize / 2 {
        return None;
    }
    let _lease = PREPARATION_LEASE.try_lock().ok()?;
    let pool = preparation_pool()?;
    // From here the slice may be reordered. Propagate allocation or build
    // errors instead of retrying against an already partitioned capture.
    let result = pool.install(|| {
        let tree = build_parallel(triangles, SPLIT_THRESHOLD)?;
        let geom = pack_parallel(triangles)?;
        Ok((geom, tree))
    });
    if result.is_ok() && std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some() {
        eprintln!("PERF_ROUTE,parallel_build");
    }
    Some(result)
}

/// Serialize the current capture in a previously certified canonical order.
/// Share the existing bounded preparation lease; never wait for the pool.
pub(super) fn try_pack_indexed(triangles: &[Triangle], order: &[u32]) -> Option<Result<Vec<u8>>> {
    if triangles.len() < MIN_TRIANGLES || triangles.len() > u32::MAX as usize / 2 {
        return None;
    }
    let _lease = PREPARATION_LEASE.try_lock().ok()?;
    let pool = preparation_pool()?;
    let result = pool.install(|| pack_indexed(triangles, order));
    if result.is_ok() && std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some() {
        eprintln!("PERF_ROUTE,parallel_indexed");
    }
    Some(result)
}

// A median split fixes the number of nodes before any geometry is inspected.
// At the deepest complete level there are g groups of 4..8 primitives;
// every group larger than four splits once more into leaves of at most four.
fn node_count(n: usize) -> usize {
    if n <= 4 {
        return 1;
    }
    let g = 1 << (usize::BITS - 1 - (n / 4).leading_zeros());
    let extra = (n - 4 * g).min(g);
    2 * (g + extra) - 1
}

fn build_reserved(tri: &mut [Triangle], root: &mut Node, descendants: &mut [Node], first: usize, base: u32, threshold: usize) {
    let (lo, hi) = triangle_bounds(tri.iter());
    *root = Node { lo, hi, start: base, count: tri.len() as u32 };
    if tri.len() <= 4 {
        debug_assert!(descendants.is_empty());
        return;
    }
    let axis = split_axis(lo, hi);
    let m = tri.len() / 2;
    let parallel = tri.len() >= threshold;
    // Keep the identical comparator and partition implementation, including ties.
    tri.select_nth_unstable_by(m, |a, b| centroid(a, axis).total_cmp(&centroid(b, axis)));
    root.start = first as u32;
    root.count = 0;
    let (left, right) = tri.split_at_mut(m);
    // Canonical allocation order is both child roots, all left descendants,
    // then all right descendants. Disjoint slices need neither locks nor atomics.
    let (roots, rest) = descendants.split_at_mut(2);
    let (left_root, right_root) = roots.split_at_mut(1);
    let (left_desc, right_desc) = rest.split_at_mut(node_count(m) - 1);
    let left_first = first + 2;
    let right_first = left_first + left_desc.len();
    let mut left_work = move || build_reserved(left, &mut left_root[0], left_desc, left_first, base, threshold);
    let mut right_work = move || build_reserved(right, &mut right_root[0], right_desc, right_first, base + m as u32, threshold);
    if parallel {
        rayon::join(left_work, right_work);
    } else {
        left_work();
        right_work();
    }
}

pub(super) fn build_parallel(triangles: &mut [Triangle], threshold: usize) -> Result<Vec<u8>> {
    if triangles.len() < threshold {
        return build_layout(triangles);
    }
    let count = node_count(triangles.len());
    let mut nodes = Vec::new();
    nodes.try_reserve_exact(count)?;
    nodes.resize(count, Node::default());
    let (root, descendants) = nodes.split_at_mut(1);
    build_reserved(triangles, &mut root[0], descendants, 1, 0, threshold);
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

#[cfg(test)]
pub(super) mod tests {
    use super::super::pack_triangles;
    use super::*;

    // Public, deterministic synthetic input. Mode 1 deliberately repeats
    // positions; mode 2 is ordered; mode 3 is reversed with signed zeros.
    pub(crate) fn fixture(n: usize, mode: usize) -> Vec<Triangle> {
        let mut state = 0x1234_5678u32;
        let mut next = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 8) as f32 * (1.0 / 16777216.0)
        };
        (0..n)
            .map(|i| {
                let x = match mode {
                    1 => (i % 7) as f32,
                    2 => i as f32,
                    3 => (n - i) as f32,
                    _ => next() * 1000.0,
                };
                let y = if mode == 1 { 0.0 } else { next() * 100.0 };
                let z = if mode == 3 { -0.0 } else { next() * 10.0 };
                Triangle {
                    capture_index: i as u32,
                    occurrence: (i % 19) as u32,
                    ggx_alpha: next(),
                    dielectric_f0: 0.04,
                    passive_stage: i % 2 == 0,
                    multiple_scattering: i % 3 == 0,
                    caustic_receiver_front: i % 7 == 0,
                    brush: [0.0; 4],
                    vertices: [[x, y, z], [x, y + 0.25, z], [x, y, z + 0.5]],
                    color: [next(), next(), next(), 0.0],
                    normals: [[1.0, 0.0, 0.0]; 3],
                    optics_or_coat: [0.0; 4],
                }
            })
            .collect()
    }

    fn assert_same(n: usize, mode: usize, threshold: usize) {
        let mut a = fixture(n, mode);
        let mut b = a.clone();
        let tree_a = build_layout(&mut a).unwrap();
        let tree_b = build_parallel(&mut b, threshold).unwrap();
        assert_eq!(tree_a, tree_b, "BVH bytes: n={n}, mode={mode}, threshold={threshold}");
        assert!(a.iter().zip(&b).all(|(a, b)| a.capture_index == b.capture_index));
        assert_eq!(pack_triangles(n, a).unwrap(), pack_triangles(n, b).unwrap());
    }

    #[test]
    fn exact_reserved_node_counts() {
        fn recursive(n: usize) -> usize {
            if n <= 4 { 1 } else { 1 + recursive(n / 2) + recursive(n - n / 2) }
        }
        for n in 0..1024 {
            assert_eq!(node_count(n), recursive(n), "n={n}");
        }
        for n in [8191, 8192, 8193, 65535, 65536, 65537, 2_258_676] {
            assert_eq!(node_count(n), recursive(n), "n={n}");
        }
    }

    #[test]
    fn parallel_preserves_canonical_layout_and_appearance() {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
        pool.install(|| {
            for n in 0..257 {
                for mode in 0..4 {
                    assert_same(n, mode, 32);
                }
            }
            for n in [8191, 8192, 8193, 65535, 65536, 65537, 131_075] {
                for mode in 0..4 {
                    assert_same(n, mode, 8192);
                }
            }
        });
    }

    #[test]
    #[ignore = "CPU microbenchmark; run serially with --nocapture"]
    fn benchmark_parallel_layout() {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(8).build().unwrap();
        pool.install(|| {
            for n in [8192, 65536, 262144, 1_048_576, 2_258_676] {
                for mode in [0, 1] {
                    let source = fixture(n, mode);
                    let mut reference = source.clone();
                    let expected_tree = build_layout(&mut reference).unwrap();
                    let expected_order: Vec<_> = reference.iter().map(|t| t.capture_index).collect();
                    drop(reference);
                    for threshold in [8192, 32768, 131072] {
                        for (run, parallel) in [false, true, true, false].into_iter().enumerate() {
                            let mut tri = source.clone();
                            let start = std::time::Instant::now();
                            let tree = if parallel { build_parallel(&mut tri, threshold) } else { build_layout(&mut tri) }.unwrap();
                            let ms = start.elapsed().as_secs_f64() * 1000.0;
                            assert_eq!(tree, expected_tree);
                            assert!(tri.iter().zip(&expected_order).all(|(t, &i)| t.capture_index == i));
                            println!("BVH_CSV,{n},{mode},{threshold},{run},{parallel},{ms:.3}");
                            std::hint::black_box(tree);
                        }
                    }
                }
            }
        });
    }
}

// Second isolated candidate: encode the exact 144-byte GPU ABI into disjoint
// records. No extra per-thread geometry buffers and no unsafe initialization.
fn pack_parallel(triangles: &[Triangle]) -> Result<Vec<u8>> {
    pack_by_index(triangles.len(), |i| &triangles[i])
}

fn pack_indexed(triangles: &[Triangle], order: &[u32]) -> Result<Vec<u8>> {
    // The permutation originates from the canonical builder, but validate
    // its length and range before workers index it. No extra copy or bitmap.
    if order.len() != triangles.len() || order.iter().any(|&i| i as usize >= triangles.len()) {
        return Err("invalid cached triangle order".into());
    }
    pack_by_index(order.len(), |i| &triangles[order[i] as usize])
}

fn pack_by_index<'a>(count: usize, triangle: impl Fn(usize) -> &'a Triangle + Sync) -> Result<Vec<u8>> {
    use rayon::prelude::*;
    let len = count.checked_mul(super::TRIANGLE_BYTES as usize).ok_or("triangle bytes overflow")?;
    let mut packed = Vec::new();
    packed.try_reserve_exact(len)?;
    packed.resize(len, 0);
    packed.par_chunks_exact_mut(super::TRIANGLE_BYTES as usize).enumerate().with_min_len(4096).for_each(|(i, record)| {
        pack_record(record, triangle(i));
    });
    Ok(packed)
}

fn pack_record(record: &mut [u8], t: &Triangle) {
    let v = t.vertices;
    let n = t.normals;
    let fields = [
        v[0][0],
        v[0][1],
        v[0][2],
        t.occurrence as f32,
        v[1][0],
        v[1][1],
        v[1][2],
        t.ggx_alpha,
        v[2][0],
        v[2][1],
        v[2][2],
        f32::from(u8::from(t.multiple_scattering)),
        t.color[0],
        t.color[1],
        t.color[2],
        t.color[3],
        t.brush[0],
        t.brush[1],
        t.brush[2],
        t.brush[3],
        n[0][0],
        n[0][1],
        n[0][2],
        t.dielectric_f0,
        n[1][0],
        n[1][1],
        n[1][2],
        f32::from(u8::from(t.passive_stage)),
        n[2][0],
        n[2][1],
        n[2][2],
        f32::from(u8::from(t.caustic_receiver_front)),
        t.optics_or_coat[0],
        t.optics_or_coat[1],
        t.optics_or_coat[2],
        t.optics_or_coat[3],
    ];
    for (out, x) in record.chunks_exact_mut(4).zip(fields) {
        out.copy_from_slice(&x.to_le_bytes());
    }
}

#[test]
fn parallel_packing_preserves_every_abi_word() {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    pool.install(|| {
        for n in [0, 1, 4095, 4096, 4097, 8193, 65537] {
            for mode in 0..4 {
                let mut tri = tests::fixture(n, mode);
                for (i, t) in tri.iter_mut().enumerate() {
                    let bits = f32::from_bits((i as u32).wrapping_mul(2654435761));
                    t.brush = [bits, -0.0, f32::INFINITY, f32::from_bits(0x7fc0_1234)];
                    t.optics_or_coat = [bits, -bits, t.ggx_alpha, f32::from_bits(1)];
                }
                assert_eq!(super::pack_triangles(n, tri.iter().copied()).unwrap(), pack_parallel(&tri).unwrap());
            }
        }
    });
}

#[test]
#[ignore = "CPU microbenchmark; run serially with --nocapture"]
fn benchmark_parallel_packing() {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(8).build().unwrap();
    pool.install(|| {
        for n in [65536, 262144, 1_048_576, 2_258_676] {
            let tri = tests::fixture(n, 0);
            let expected = super::pack_triangles(n, tri.iter().copied()).unwrap();
            for run in 0..8 {
                let parallel = [false, true, true, false][run % 4];
                let start = std::time::Instant::now();
                let packed = if parallel { pack_parallel(&tri) } else { super::pack_triangles(n, tri.iter().copied()) }.unwrap();
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                assert_eq!(packed, expected);
                println!("PACK_CSV,{n},{run},{parallel},{ms:.3}");
                std::hint::black_box(packed);
            }
        }
    });
}

#[test]
fn runtime_route_exact_and_busy_fallback() {
    let _test_lease = RUNTIME_TEST_LEASE.lock().unwrap();
    use super::pack_with_parallel_preparation;
    let small = tests::fixture(MIN_TRIANGLES - 1, 0);
    let mut small_probe = small.clone();
    assert!(try_pack(&mut small_probe).is_none());
    assert!(small_probe.iter().zip(&small).all(|(a, b)| a.capture_index == b.capture_index));
    assert_eq!(pack_with_parallel_preparation(small.clone(), true).unwrap(), pack_with_parallel_preparation(small, false).unwrap());
    for mode in 0..4 {
        let source = tests::fixture(MIN_TRIANGLES + 1, mode);
        let reference = pack_with_parallel_preparation(source.clone(), false).unwrap();
        let mut probe = source.clone();
        let result = try_pack(&mut probe);
        if std::thread::available_parallelism().is_ok_and(|n| n.get() >= 2) {
            assert!(result.is_some(), "dedicated pool unavailable during qualification");
        }
        if let Some(result) = result {
            assert_eq!(result.unwrap(), reference);
        }
        assert_eq!(pack_with_parallel_preparation(source.clone(), true).unwrap(), reference);
        let lease = PREPARATION_LEASE.lock().unwrap();
        let mut busy = source.clone();
        assert!(try_pack(&mut busy).is_none());
        assert!(busy.iter().zip(&source).all(|(a, b)| a.capture_index == b.capture_index));
        assert_eq!(pack_with_parallel_preparation(source, true).unwrap(), reference);
        drop(lease);
    }
}

#[test]
#[ignore = "CPU microbenchmark; run serially with --nocapture"]
fn benchmark_runtime_preparation() {
    use super::pack_with_parallel_preparation;
    for n in [65_536, 262_144, 1_048_576, 2_258_676] {
        for mode in [0, 1] {
            let source = tests::fixture(n, mode);
            let expected = pack_with_parallel_preparation(source.clone(), false).unwrap();
            let mut probe = source.clone();
            assert_eq!(try_pack(&mut probe).unwrap().unwrap(), expected);
            drop(probe);
            for (run, enabled) in [false, true, true, false].into_iter().enumerate() {
                let input = source.clone();
                let start = std::time::Instant::now();
                let packed = pack_with_parallel_preparation(input, enabled).unwrap();
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                assert_eq!(packed, expected);
                println!("ROUTE_CSV,{n},{mode},{run},{enabled},{ms:.3}");
                std::hint::black_box(packed);
            }
        }
    }
}

#[test]
fn indexed_packing_matches_canonical_permutation_and_current_appearance() {
    let _test_lease = RUNTIME_TEST_LEASE.lock().unwrap();
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
    pool.install(|| {
        for n in [0, 1, 4095, 4096, 4097, 65_535, 65_536, 66_048] {
            for mode in 0..4 {
                let mut source = tests::fixture(n, mode);
                let mut sorted = source.clone();
                build_layout(&mut sorted).unwrap();
                let order: Vec<_> = sorted.iter().map(|t| t.capture_index).collect();
                for (i, t) in source.iter_mut().enumerate() {
                    let bits = f32::from_bits((i as u32).wrapping_mul(2654435761));
                    t.brush = [bits, -0.0, f32::INFINITY, f32::from_bits(0x7fc0_1234)];
                    t.color[0] = bits;
                }
                let reference = super::pack_triangles(n, order.iter().map(|&i| source[i as usize])).unwrap();
                assert_eq!(pack_indexed(&source, &order).unwrap(), reference);
                if n >= MIN_TRIANGLES {
                    let attempt = try_pack_indexed(&source, &order);
                    if let Some(result) = attempt {
                        assert_eq!(result.unwrap(), reference);
                    }
                }
            }
        }
        let source = tests::fixture(3, 0);
        assert!(pack_indexed(&source, &[0, 1]).is_err());
        assert!(pack_indexed(&source, &[0, 1, 3]).is_err());
    });
}

#[test]
fn indexed_busy_and_small_fallback() {
    let _test_lease = RUNTIME_TEST_LEASE.lock().unwrap();
    let small = tests::fixture(MIN_TRIANGLES - 1, 0);
    let order: Vec<_> = (0..small.len() as u32).rev().collect();
    assert!(try_pack_indexed(&small, &order).is_none());
    let source = tests::fixture(MIN_TRIANGLES, 1);
    let order: Vec<_> = (0..source.len() as u32).rev().collect();
    let lease = PREPARATION_LEASE.lock().unwrap();
    assert!(try_pack_indexed(&source, &order).is_none());
    assert_eq!(
        super::pack_cached_order(&source, &order).unwrap(),
        super::pack_triangles(source.len(), order.iter().map(|&i| source[i as usize])).unwrap()
    );
    drop(lease);
}

#[test]
#[ignore = "CPU microbenchmark; run serially with --nocapture"]
fn benchmark_cached_order_packing() {
    let _test_lease = RUNTIME_TEST_LEASE.lock().unwrap();
    let pool = rayon::ThreadPoolBuilder::new().num_threads(8).build().unwrap();
    pool.install(|| {
        for n in [65_536, 66_048, 131_072] {
            for mode in [0, 1, 2, 3] {
                let source = tests::fixture(n, mode);
                let mut ordered = source.clone();
                build_layout(&mut ordered).unwrap();
                let order: Vec<_> = ordered.iter().map(|t| t.capture_index).collect();
                drop(ordered);
                let reference = super::pack_triangles(n, order.iter().map(|&i| source[i as usize])).unwrap();
                assert_eq!(pack_indexed(&source, &order).unwrap(), reference);
                for (run, parallel) in [false, true, true, false, false, true, true, false].into_iter().enumerate() {
                    let start = std::time::Instant::now();
                    let packed =
                        if parallel { pack_indexed(&source, &order) } else { super::pack_triangles(n, order.iter().map(|&i| source[i as usize])) }
                            .unwrap();
                    let ms = start.elapsed().as_secs_f64() * 1000.0;
                    assert_eq!(packed, reference);
                    println!("INDEXED_CSV,{n},{mode},{run},{parallel},{ms:.3}");
                    std::hint::black_box(packed);
                }
            }
        }
    });
}
