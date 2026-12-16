//! Exact, four-byte-aligned atlas update planning.
use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Delta {
    Full,
    Unchanged,
    Span(Range<usize>),
}

pub(super) fn changed_span(old: &[u8], new: &[u8]) -> Delta {
    if old.len() != new.len() || !new.len().is_multiple_of(4) {
        return Delta::Full;
    }
    let mut changes = old.chunks_exact(4).zip(new.chunks_exact(4)).enumerate().filter_map(|(i, (a, b))| (a != b).then_some(i));
    let Some(first) = changes.next() else { return Delta::Unchanged };
    let last = changes.next_back().unwrap_or(first);
    Delta::Span(first * 4..(last + 1) * 4)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_span_reconstructs_all_bytes() {
        for words in 0..=32 {
            let old: Vec<_> = (0..words * 4).map(|i| (i * 13) as u8).collect();
            for first in 0..=old.len() {
                for last in first..=old.len() {
                    let mut new = old.clone();
                    for byte in &mut new[first..last] {
                        *byte ^= 0x7f;
                    }
                    match changed_span(&old, &new) {
                        Delta::Unchanged => assert_eq!(old, new),
                        Delta::Span(span) => {
                            assert_eq!(span.start % 4, 0);
                            assert_eq!(span.end % 4, 0);
                            let mut restored = old.clone();
                            restored[span.clone()].copy_from_slice(&new[span]);
                            assert_eq!(restored, new);
                        }
                        Delta::Full => panic!("equal aligned atlas sizes"),
                    }
                }
            }
        }
        assert_eq!(changed_span(&[0; 4], &[0; 8]), Delta::Full);
        assert_eq!(changed_span(&[0; 3], &[0; 3]), Delta::Full);
        assert_eq!(changed_span(&[0; 12], &[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]), Delta::Span(4..8));
    }
}
