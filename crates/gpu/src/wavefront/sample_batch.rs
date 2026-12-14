//! Bounded submission planning; progress is committed only after the wait.
pub(super) const MAX_BATCH: u32 = 4;

pub(super) fn configured_limit() -> u32 {
    match std::env::var("SOLIDCRAFT_EXPERIMENTAL_SAMPLE_BATCH").as_deref() {
        Ok("2") => 2,
        Ok("4") => 4,
        _ => 1,
    }
}

/// Do not cross a preview checkpoint or the final sample.
pub(super) fn next_count(completed: u32, total: u32, limit: u32, preview_checkpoints: bool) -> u32 {
    let end = if preview_checkpoints {
        [3, 12].into_iter().find(|&checkpoint| checkpoint > completed && checkpoint < total).unwrap_or(total)
    } else {
        total
    };
    end.saturating_sub(completed).min(limit.clamp(1, MAX_BATCH))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_ordinals_and_preview_boundaries() {
        for total in 0..=512 {
            for limit in [1, 2, 4] {
                for preview in [false, true] {
                    let mut done = 0;
                    let mut ordinals = Vec::new();
                    let mut boundaries = Vec::new();
                    while done < total {
                        let n = next_count(done, total, limit, preview);
                        assert!((1..=limit).contains(&n));
                        ordinals.extend(done..done + n);
                        done += n;
                        boundaries.push(done);
                    }
                    assert_eq!(ordinals, (0..total).collect::<Vec<_>>());
                    if preview {
                        for checkpoint in [3, 12] {
                            if checkpoint < total {
                                assert!(boundaries.contains(&checkpoint));
                            }
                        }
                    }
                    assert_eq!(next_count(done, total, limit, preview), 0);
                }
            }
        }
    }

    #[test]
    fn defensive_limits_and_completed_state() {
        assert_eq!(next_count(0, 100, 0, false), 1);
        assert_eq!(next_count(0, 100, u32::MAX, false), MAX_BATCH);
        assert_eq!(next_count(5, 4, 4, true), 0);
        assert_eq!(next_count(u32::MAX - 2, u32::MAX, 4, false), 2);
    }
}
