#[path = "../src/wavefront/adaptive_policy.rs"]
mod adaptive_policy;

use adaptive_policy::{Pilot, Policy, PolicyError, Region, Risk};

fn policy() -> Policy {
    Policy::new(4, 8, 1024, 0.1, 0.01, 0.05, 0.01, 0.01).unwrap()
}

fn stable(risk: Risk) -> Pilot {
    let mut p = Pilot::new(risk);
    for _ in 0..4 {
        p.add([0.1, 0.2, 0.3, 1.0]).unwrap();
    }
    p
}

fn region(x: u32, y: u32, width: u32, height: u32) -> Region {
    Region {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn rare_floor_and_unknown_do_not_need_a_pilot_hit() {
    let p = policy();
    let mut summaries = [stable(Risk::Ordinary); 15];
    summaries[6] = stable(Risk::Optical);
    summaries[9] = stable(Risk::Unknown);
    let b = p.freeze([5, 3], region(0, 0, 5, 3), &summaries).unwrap();
    let counts = b.counts();
    assert_eq!(
        counts,
        &[
            459, 459, 459, 1020, 1020, 459, 459, 459, 1020, 1020, 459, 459, 459, 1020, 1020
        ]
    );
    assert!(0.99_f64.powi(459) <= 0.01);
    assert!(0.99_f64.powi(458) > 0.01);
    assert!(Policy::new(4, 8, 462, 0.1, 0.01, 0.05, 0.01, 0.01).is_err());
}

#[test]
fn seam_requires_global_neighbors_and_matches_monolithic_planning() {
    let p = policy();
    let mut summaries = [stable(Risk::Ordinary); 8];
    summaries[2] = stable(Risk::Optical);
    let whole = p.freeze([4, 2], region(0, 0, 4, 2), &summaries).unwrap();
    let left = [
        summaries[0],
        summaries[1],
        summaries[2],
        summaries[4],
        summaries[5],
        summaries[6],
    ];
    let right = [
        summaries[1],
        summaries[2],
        summaries[3],
        summaries[5],
        summaries[6],
        summaries[7],
    ];
    let l = p.freeze([4, 2], region(0, 0, 2, 2), &left).unwrap();
    let r = p.freeze([4, 2], region(2, 0, 2, 2), &right).unwrap();
    for row in 0..2 {
        assert_eq!(
            &whole.counts()[row * 4..row * 4 + 2],
            &l.counts()[row * 2..row * 2 + 2]
        );
        assert_eq!(
            &whole.counts()[row * 4 + 2..row * 4 + 4],
            &r.counts()[row * 2..row * 2 + 2]
        );
    }
    assert_eq!(
        p.freeze([4, 2], region(0, 0, 2, 2), &left[..4])
            .unwrap_err(),
        PolicyError::InputLength
    );
}

#[test]
fn chromatic_and_coverage_variance_each_drive_counts() {
    let p = policy();
    let planned = |pilot| {
        p.freeze([1, 1], region(0, 0, 1, 1), &[pilot])
            .unwrap()
            .counts()[0]
    };
    assert_eq!(planned(stable(Risk::Ordinary)), 8);
    let mut chromatic = Pilot::new(Risk::Ordinary);
    let mut coverage = Pilot::new(Risk::Ordinary);
    for i in [0.0, 1.0, 0.0, 1.0] {
        chromatic.add([i, 1.0 - i, 0.0, 1.0]).unwrap();
        coverage.add([0.0, 0.0, 0.0, i]).unwrap();
    }
    assert_eq!(planned(chromatic), 34);
    assert_eq!(planned(coverage), 134);
}

#[test]
fn final_denominator_uses_only_completed_independent_final_paths() {
    let p = policy();
    let b = p
        .freeze([1, 1], region(0, 0, 1, 1), &[stable(Risk::Ordinary)])
        .unwrap();
    assert_eq!(
        b.finish(0, [4.0, 2.0, 1.0, 8.0], 8),
        Ok([0.5, 0.25, 0.125, 1.0])
    );
    assert_eq!(b.finish(0, [0.0; 4], 7), Err(PolicyError::FinalCount));
    assert_eq!(b.finish(1, [0.0; 4], 8), Err(PolicyError::FinalCount));
    assert_eq!(
        b.finish(0, [f64::NAN; 4], 8),
        Err(PolicyError::InvalidSample)
    );
    assert_eq!(
        b.finish(0, [0.0, 0.0, 0.0, 9.0], 8),
        Err(PolicyError::InvalidSample)
    );
}

#[test]
fn sample_counts_above_u8_and_u16_do_not_truncate() {
    let p = Policy::new(4, 8, 100_000, 1e-8, 0.0, 0.01, 0.01, 0.01).unwrap();
    let mut noisy = Pilot::new(Risk::Ordinary);
    for i in [0.0, 1.0, 0.0, 1.0] {
        noisy.add([i, 0.0, 0.0, 1.0]).unwrap();
    }
    let b = p.freeze([1, 1], region(0, 0, 1, 1), &[noisy]).unwrap();
    assert_eq!(b.counts(), &[99_996]);
    assert_eq!(
        b.finish(0, [49_998.0, 0.0, 0.0, 99_996.0], 99_996).unwrap()[0],
        0.5
    );
}

#[test]
fn hostile_and_partial_inputs_fail_closed() {
    let p = policy();
    let mut sample = Pilot::new(Risk::Ordinary);
    assert_eq!(
        sample.add([f32::INFINITY, 0.0, 0.0, 1.0]),
        Err(PolicyError::InvalidSample)
    );
    assert_eq!(
        sample.add([0.0, 0.0, 0.0, -0.5]),
        Err(PolicyError::InvalidSample)
    );
    assert_eq!(
        p.freeze([1, 1], region(0, 0, 1, 1), &[sample]).unwrap_err(),
        PolicyError::PilotCount
    );
    assert_eq!(
        p.freeze([u32::MAX, 1], region(u32::MAX, 0, 2, 1), &[])
            .unwrap_err(),
        PolicyError::FilmRegion
    );
    assert_eq!(
        p.freeze([1, 1], region(0, 0, 0, 1), &[]).unwrap_err(),
        PolicyError::FilmRegion
    );
    assert!(Policy::new(4, 8, 1024, f64::NAN, 1.0, 0.05, 0.01, 0.01).is_err());
}
