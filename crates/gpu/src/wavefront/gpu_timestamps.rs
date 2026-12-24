//! Opt-in GPU pass timestamps. Each batch reuses bounded, job-local queries.
//! Resolves/copies travel with the existing sample submissions; mapping is
//! registered before the existing last-submission wait.
use super::Result;

const MAX_DEPTH: u32 = solidcraft_render::job::MAX_PATH_DEPTH as u32;
const MAX_BATCH: u32 = 4;
const RESOLVE_ALIGNMENT: u64 = 256;
pub(super) const RESERVE_BYTES: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug)]
struct QueryLayout {
    words: u32,
    stride: u64,
    queue_words: u32,
}
impl QueryLayout {
    fn new(depth: u32, occupancy: bool) -> Option<Self> {
        if depth > MAX_DEPTH {
            return None;
        }
        let words = 2 * (2 + 3 * depth);
        let queue_words = if occupancy { depth } else { 0 };
        let stride = (u64::from(words) * 8 + u64::from(queue_words) * 4).div_ceil(RESOLVE_ALIGNMENT) * RESOLVE_ALIGNMENT;
        Some(Self { words, stride, queue_words })
    }
    fn queue_offset(self, slot: u32, bounce: u32) -> Option<u64> {
        (slot < MAX_BATCH && bounce < self.queue_words).then(|| u64::from(slot) * self.stride + u64::from(self.words) * 8 + u64::from(bounce) * 4)
    }
    fn decode_queues(self, bytes: &[u8], pixels: u32) -> Option<[QueueTiming; MAX_DEPTH as usize]> {
        if bytes.len() != self.queue_words as usize * 4 {
            return None;
        }
        let mut totals = [QueueTiming::default(); MAX_DEPTH as usize];
        let launched = u64::from(pixels.div_ceil(64)) * 64;
        for (total, word) in totals.iter_mut().zip(bytes.as_chunks::<4>().0) {
            let live = u32::from_le_bytes(*word);
            if live > pixels {
                return None;
            }
            *total = QueueTiming { live: u64::from(live), launched, empty: u64::from(live == 0) };
        }
        Some(totals)
    }
    fn stage(self, pass: u32) -> usize {
        if pass == 0 {
            0 // primary
        } else if pass + 1 == self.words / 2 {
            4 // sum
        } else {
            1 + ((pass - 1) % 3) as usize // intersect, shade, shadow
        }
    }
    fn decode(self, bytes: &[u8], period: f64) -> Option<SampleTiming> {
        if bytes.len() != self.words as usize * 8 || !period.is_finite() || period <= 0. {
            return None;
        }
        let words = bytes.as_chunks::<8>().0;
        let mut timing = SampleTiming::default();
        for (i, pair) in words.chunks_exact(2).enumerate() {
            let ticks = u64::from_le_bytes(pair[1]).checked_sub(u64::from_le_bytes(pair[0]))?;
            let elapsed = ticks as f64 * period;
            let stage = self.stage(i as u32);
            timing.stages[stage] += elapsed;
            if (1..=3).contains(&stage) {
                timing.bounces[(i - 1) / 3][stage - 1] += elapsed;
            }
        }
        let span = u64::from_le_bytes(*words.last()?).checked_sub(u64::from_le_bytes(*words.first()?))? as f64 * period;
        timing.span = span;
        Some(timing)
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct QueueTiming {
    live: u64,
    launched: u64,
    empty: u64,
}
impl QueueTiming {
    fn accumulate(&mut self, other: Self) {
        self.live += other.live;
        self.launched += other.launched;
        self.empty += other.empty;
    }
}

#[derive(Debug)]
struct SampleTiming {
    stages: [f64; 5],
    bounces: [[f64; 3]; MAX_DEPTH as usize],
    span: f64,
}

impl Default for SampleTiming {
    fn default() -> Self {
        Self { stages: [0.0; 5], bounces: [[0.0; 3]; MAX_DEPTH as usize], span: 0.0 }
    }
}

impl SampleTiming {
    fn accumulate(&mut self, other: Self) {
        for (total, stage) in self.stages.iter_mut().zip(other.stages) {
            *total += stage;
        }
        for (total, bounce) in self.bounces.iter_mut().zip(other.bounces) {
            for (dst, src) in total.iter_mut().zip(bounce) {
                *dst += src;
            }
        }
        self.span += other.span;
    }
}

pub(super) struct Profile {
    query: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    layout: QueryLayout,
    period: f64,
    totals: SampleTiming,
    queues: [QueueTiming; MAX_DEPTH as usize],
    samples: u64,
    batches: u64,
    submit: std::time::Duration,
    wait: std::time::Duration,
    collect: std::time::Duration,
}
impl Profile {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue, depth: u32, occupancy: bool) -> Option<Self> {
        let layout = QueryLayout::new(depth, occupancy)?;
        let period = f64::from(queue.get_timestamp_period());
        if !period.is_finite() || period <= 0. {
            return None;
        }
        let size = layout.stride * u64::from(MAX_BATCH);
        let query = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("Penumbra pass timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: layout.words * MAX_BATCH,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Penumbra timestamp resolve"),
            size,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Penumbra timestamp readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Some(Self {
            query,
            resolve,
            readback,
            layout,
            period,
            totals: SampleTiming::default(),
            queues: [QueueTiming::default(); MAX_DEPTH as usize],
            samples: 0,
            batches: 0,
            submit: Default::default(),
            wait: Default::default(),
            collect: Default::default(),
        })
    }
    pub(super) fn writes(&self, slot: u32, pass: u32) -> wgpu::ComputePassTimestampWrites<'_> {
        let index = slot * self.layout.words + 2 * pass;
        wgpu::ComputePassTimestampWrites {
            query_set: &self.query,
            beginning_of_pass_write_index: Some(index),
            end_of_pass_write_index: Some(index + 1),
        }
    }
    pub(super) fn record_queue(&self, encoder: &mut wgpu::CommandEncoder, slot: u32, bounce: u32, queue: &wgpu::Buffer) {
        if let Some(offset) = self.layout.queue_offset(slot, bounce) {
            // Queue ABI: first four bytes are the active count. The copy
            // follows the producing pass, before the next consumer.
            encoder.copy_buffer_to_buffer(queue, 0, &self.readback, offset, 4);
        }
    }
    pub(super) fn resolve(&self, encoder: &mut wgpu::CommandEncoder, slot: u32) {
        let first = slot * self.layout.words;
        let offset = u64::from(slot) * self.layout.stride;
        encoder.resolve_query_set(&self.query, first..first + self.layout.words, &self.resolve, offset);
        encoder.copy_buffer_to_buffer(&self.resolve, offset, &self.readback, offset, u64::from(self.layout.words) * 8);
    }
    pub(super) fn map(&self, count: u32) -> std::sync::mpsc::Receiver<std::result::Result<(), wgpu::BufferAsyncError>> {
        let (send, recv) = std::sync::mpsc::channel();
        self.readback.slice(..u64::from(count) * self.layout.stride).map_async(wgpu::MapMode::Read, move |r| {
            let _ = send.send(r);
        });
        recv
    }
    pub(super) fn collect(
        &mut self,
        count: u32,
        pixels: u32,
        recv: std::sync::mpsc::Receiver<std::result::Result<(), wgpu::BufferAsyncError>>,
        submit: std::time::Duration,
        wait: std::time::Duration,
    ) -> Result<f64> {
        let start = std::time::Instant::now();
        recv.recv_timeout(std::time::Duration::from_secs(5))??;
        let mapped = self.readback.slice(..u64::from(count) * self.layout.stride).get_mapped_range()?;
        let mut batch = SampleTiming::default();
        let mut queues = [QueueTiming::default(); MAX_DEPTH as usize];
        let mut valid = true;
        for slot in 0..count {
            let offset = (u64::from(slot) * self.layout.stride) as usize;
            if let Some(sample) = self.layout.decode(&mapped[offset..offset + self.layout.words as usize * 8], self.period) {
                batch.accumulate(sample);
                let queue_start = offset + self.layout.words as usize * 8;
                let queue_end = queue_start + self.layout.queue_words as usize * 4;
                let Some(decoded) = self.layout.decode_queues(&mapped[queue_start..queue_end], pixels) else {
                    valid = false;
                    break;
                };
                for (total, sample) in queues.iter_mut().zip(decoded) {
                    total.accumulate(sample);
                }
            } else {
                valid = false;
                break;
            }
        }
        drop(mapped);
        self.readback.unmap();
        if !valid {
            return Err("invalid Penumbra GPU timestamp or active queue receipt".into());
        }
        let span_ns = batch.span;
        self.totals.accumulate(batch);
        for (total, sample) in self.queues.iter_mut().zip(queues) {
            total.accumulate(sample);
        }
        self.samples += u64::from(count);
        self.batches += 1;
        self.submit += submit;
        self.wait += wait;
        self.collect += start.elapsed();
        Ok(span_ns)
    }
    pub(super) fn emit(&self) {
        // GPU intervals may overlap; the sum is not necessarily the span.
        // Span excludes command work before/after the outer compute passes.
        let [primary, intersect, shade, shadow, sum] = self.totals.stages.map(|ns| ns / 1e6);
        eprintln!(
            "PERF_GPU,{},{},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6}",
            self.samples,
            self.batches,
            primary,
            intersect,
            shade,
            shadow,
            sum,
            self.totals.span / 1e6,
            self.submit.as_secs_f64() * 1000.,
            self.wait.as_secs_f64() * 1000.,
            self.collect.as_secs_f64() * 1000.
        );
        let depth = ((self.layout.words / 2 - 2) / 3) as usize;
        for (bounce, [intersect, shade, shadow]) in self.totals.bounces[..depth].iter().enumerate() {
            eprintln!("PERF_GPU_BOUNCE,{bounce},{:.6},{:.6},{:.6}", intersect / 1e6, shade / 1e6, shadow / 1e6);
        }
        for (bounce, q) in self.queues[..self.layout.queue_words as usize].iter().enumerate() {
            eprintln!("PERF_GPU_QUEUE,{bounce},{},{},{}", q.live, q.launched, q.empty);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_query_slots_and_alignment() {
        for depth in 0..=MAX_DEPTH {
            let l = QueryLayout::new(depth, false).unwrap();
            assert_eq!(l.words, 4 + depth * 6);
            assert_eq!(l.stride % RESOLVE_ALIGNMENT, 0);
            assert!(l.stride >= u64::from(l.words) * 8);
            assert!(l.stride * u64::from(MAX_BATCH) * 2 <= RESERVE_BYTES);
            assert_eq!(l.stage(0), 0);
            assert_eq!(l.stage(l.words / 2 - 1), 4);
            for b in 0..depth {
                for s in 0..3 {
                    assert_eq!(l.stage(1 + b * 3 + s), (1 + s) as usize);
                }
            }
        }
        assert!(QueryLayout::new(MAX_DEPTH + 1, false).is_none());
    }
    #[test]
    fn exact_delta_before_float_conversion_and_stage_totals() {
        let l = QueryLayout::new(2, false).unwrap();
        let origin = 1u64 << 60;
        let values = (0..l.words).map(|i| origin + u64::from(i) * 3);
        let bytes: Vec<_> = values.flat_map(u64::to_le_bytes).collect();
        let t = l.decode(&bytes, 2.).unwrap();
        assert_eq!(t.stages, [6., 12., 12., 12., 6.]);
        assert_eq!(t.span, 90.);
        assert_eq!(t.bounces[..2], [[6., 6., 6.]; 2]);
        assert!(t.bounces[2..].iter().all(|b| *b == [0.; 3]));
        let mut total = SampleTiming::default();
        total.accumulate(t);
        total.accumulate(l.decode(&bytes, 2.).unwrap());
        assert_eq!(total.bounces[..2], [[12., 12., 12.]; 2]);
        assert_eq!(total.stages, [12., 24., 24., 24., 12.]);
        assert_eq!(total.span, 180.);
        assert!(l.decode(&bytes[..bytes.len() - 8], 2.).is_none());
        assert!(l.decode(&bytes, 0.).is_none());
        assert!(l.decode(&bytes, f64::NAN).is_none());
        let mut bad = bytes;
        bad[8..16].copy_from_slice(&(origin - 1).to_le_bytes());
        assert!(l.decode(&bad, 2.).is_none());
    }
    #[test]
    fn queue_slots_are_disjoint_and_counts_bounded() {
        for depth in 0..=MAX_DEPTH {
            let l = QueryLayout::new(depth, true).unwrap();
            assert!(l.stride * u64::from(MAX_BATCH) * 2 <= RESERVE_BYTES);
            for slot in 0..MAX_BATCH {
                for b in 0..depth {
                    let offset = l.queue_offset(slot, b).unwrap();
                    assert_eq!(offset % 4, 0);
                    assert!(offset >= u64::from(slot) * l.stride + u64::from(l.words) * 8);
                    assert!(offset + 4 <= u64::from(slot + 1) * l.stride);
                }
                assert!(l.queue_offset(slot, depth).is_none());
            }
            assert!(l.queue_offset(MAX_BATCH, 0).is_none());
        }
        let l = QueryLayout::new(3, true).unwrap();
        let data: Vec<_> = [65u32, 3, 0].into_iter().flat_map(u32::to_le_bytes).collect();
        let q = l.decode_queues(&data, 65).unwrap();
        assert_eq!(q[0], QueueTiming { live: 65, launched: 128, empty: 0 });
        assert_eq!(q[1], QueueTiming { live: 3, launched: 128, empty: 0 });
        assert_eq!(q[2], QueueTiming { live: 0, launched: 128, empty: 1 });
        let mut sum = q[2];
        sum.accumulate(q[1]);
        assert_eq!(sum, QueueTiming { live: 3, launched: 256, empty: 1 });
        assert!(l.decode_queues(&data[..8], 65).is_none());
        assert!(l.decode_queues(&data, 64).is_none());
        let off = QueryLayout::new(3, false).unwrap();
        assert!(off.queue_offset(0, 0).is_none());
        assert_eq!(off.decode_queues(&[], 65).unwrap(), [QueueTiming::default(); MAX_DEPTH as usize]);
    }
    #[test]
    fn overlapping_pass_intervals_are_not_summed_as_elapsed() {
        let l = QueryLayout::new(0, false).unwrap();
        let bytes: Vec<_> = [10u64, 30, 20, 40].into_iter().flat_map(u64::to_le_bytes).collect();
        let t = l.decode(&bytes, 1.).unwrap();
        assert_eq!(t.stages, [20., 0., 0., 0., 20.]);
        assert_eq!(t.span, 30.);
    }
}
