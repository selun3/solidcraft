use super::{LAYOUT_RESERVE_BYTES, LAYOUT_TRIANGLES, LayoutCache, pack, parallel_layout::tests::fixture};

#[test]
fn dense_reuse_and_refit_match_fresh_packing() {
    let cache = LayoutCache::scanline();
    let base = fixture(66_048, 2);
    let initial = cache.pack(base.clone(), true).unwrap();
    assert_eq!(initial, pack(base.clone()).unwrap());
    let mut appearance = base.clone();
    appearance[11].color = [0.25, 0.75, 0.5, 0.0];
    let reused = cache.pack(appearance.clone(), true).unwrap();
    assert_eq!(reused, pack(appearance.clone()).unwrap());
    assert_eq!(reused.1, initial.1);
    assert_ne!(reused.0, initial.0);
    for t in &mut appearance {
        for v in &mut t.vertices {
            v[0] += 1.0;
        }
    }
    assert_eq!(cache.pack(appearance.clone(), true).unwrap(), pack(appearance).unwrap());
    let stats = cache.snapshot().unwrap();
    assert_eq!((stats.bvh_builds, stats.layout_hits, stats.refits, stats.bypasses), (1, 1, 1, 0));
    assert!(stats.retained_bytes <= 12 << 20);
    assert_eq!(cache.reserve_bytes(), 24 << 20);
}

#[test]
fn default_budget_and_optical_bypass_remain_separate() {
    let ordinary = LayoutCache::default();
    let expanded = LayoutCache::scanline();
    let base = fixture(LAYOUT_TRIANGLES + 1, 1);
    let expected = pack(base.clone()).unwrap();
    assert_eq!(ordinary.pack(base.clone(), true).unwrap(), expected);
    assert_eq!(ordinary.snapshot().unwrap().bypasses, 1);
    assert_eq!(ordinary.reserve_bytes(), LAYOUT_RESERVE_BYTES);
    assert_eq!(expanded.pack(base.clone(), true).unwrap(), expected);
    let before = expanded.snapshot().unwrap();
    assert_eq!(expanded.pack(base.clone(), false).unwrap(), expected);
    assert_eq!(expanded.pack(base, true).unwrap(), expected);
    let after = expanded.snapshot().unwrap();
    assert_eq!(after.bypasses, 1);
    assert_eq!(after.layout_hits, 1);
    assert_eq!(before.retained_bytes, after.retained_bytes);
}

#[test]
fn expanded_cap_does_not_evict_on_oversize() {
    let cache = LayoutCache::scanline();
    let small = fixture(17, 0);
    let big = fixture(131_073, 0);
    cache.pack(small.clone(), true).unwrap();
    let retained = cache.snapshot().unwrap().retained_bytes;
    assert_eq!(cache.pack(big.clone(), true).unwrap(), pack(big).unwrap());
    assert_eq!(cache.pack(small.clone(), true).unwrap(), pack(small).unwrap());
    let stats = cache.snapshot().unwrap();
    assert_eq!((stats.bypasses, stats.layout_hits), (1, 1));
    assert_eq!(stats.retained_bytes, retained);
}
