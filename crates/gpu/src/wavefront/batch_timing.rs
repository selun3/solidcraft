//! Optional host intervals for tiled Final. One stack record
//! per in-flight batch. No sample history or additional GPU synchronization.
use std::{
    io::Write,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

pub(super) struct Frame {
    id: u64,
    origin: Instant,
}

impl Frame {
    pub(super) fn configured(progressive: bool) -> Option<Self> {
        Self::from_flag(progressive, std::env::var_os("PENUMBRA_BATCH_TIMING").as_deref())
    }

    fn from_flag(progressive: bool, value: Option<&std::ffi::OsStr>) -> Option<Self> {
        // Keep existing captures restricted to non-progressive exports.
        // Tiled stills use a progressive host even for a saved Final shot.
        let flag = if progressive { "progressive" } else { "1" };
        if value != Some(std::ffi::OsStr::new(flag)) {
            return None;
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Some(Self { id: NEXT.fetch_add(1, Ordering::Relaxed), origin: Instant::now() })
    }

    pub(super) fn start(&self, tile: u32, first: u32, read_mode: u8, deferred: bool) -> Batch {
        let start = Instant::now();
        Batch {
            frame: self.id,
            tile,
            first,
            read_mode,
            deferred,
            origin: self.origin,
            start,
            previous: start,
            stages: Stages::default(),
            gpu_ns: None,
        }
    }
}

#[derive(Default)]
struct Stages {
    submit: Duration,
    previous_wait: Duration,
    decode: Duration,
    merge: Duration,
    residual: Duration,
}

pub(super) struct Batch {
    frame: u64,
    tile: u32,
    first: u32,
    read_mode: u8,
    deferred: bool,
    origin: Instant,
    start: Instant,
    previous: Instant,
    stages: Stages,
    pub(super) gpu_ns: Option<f64>,
}

impl Batch {
    pub(super) fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
    fn interval(&mut self, now: Instant) -> Duration {
        now.saturating_duration_since(std::mem::replace(&mut self.previous, now))
    }

    pub(super) fn submitted(&mut self, now: Instant) {
        self.stages.submit = self.interval(now);
    }
    pub(super) fn previous_ready(&mut self, now: Instant) {
        self.stages.previous_wait = self.interval(now);
    }
    pub(super) fn decoded(&mut self, now: Instant) {
        self.stages.decode = self.interval(now);
    }
    pub(super) fn merged(&mut self, now: Instant) {
        self.stages.merge = self.interval(now);
    }
    pub(super) fn completed(&mut self, now: Instant) {
        self.stages.residual = self.interval(now);
    }

    pub(super) fn emit(self, end: u32, wall: Duration) {
        // Logging is outside both the measurement and the cancellation probe.
        // A closed diagnostics pipe must not fail the render.
        // Format into bounded stack space before acquiring stderr so the
        // individual CSV fields do not each trigger a write to the log.
        let mut line = std::io::Cursor::new([0u8; 512]);
        if self.write(&mut line, end, wall).is_ok() {
            let _ = std::io::stderr().lock().write_all(&line.get_ref()[..line.position() as usize]);
        }
    }

    fn write(&self, mut out: impl Write, end: u32, wall: Duration) -> std::io::Result<()> {
        let s = &self.stages;
        write!(
            out,
            "PERF_BATCH,{},{},{},{},{},{},{},{},{},{},{},{},{},",
            self.frame,
            self.tile,
            self.first,
            end - self.first,
            self.read_mode,
            u8::from(self.deferred),
            self.start.duration_since(self.origin).as_nanos(),
            s.submit.as_nanos(),
            s.previous_wait.as_nanos(),
            s.decode.as_nanos(),
            s.merge.as_nanos(),
            s.residual.as_nanos(),
            wall.as_nanos(),
        )?;
        match self.gpu_ns {
            Some(ns) => writeln!(out, "{ns:.0}"),
            None => writeln!(out, "NA"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_flag_selects_only_non_progressive_jobs() {
        use std::ffi::OsStr;
        assert!(Frame::from_flag(false, None).is_none());
        for v in ["", "0", "true", "01", " 1"] {
            assert!(Frame::from_flag(false, Some(OsStr::new(v))).is_none());
        }
        let enabled = Some(OsStr::new("1"));
        assert!(Frame::from_flag(true, enabled).is_none());
        let a = Frame::from_flag(false, enabled).unwrap();
        let b = Frame::from_flag(false, enabled).unwrap();
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn progressive_clock_requires_its_own_exact_flag() {
        use std::ffi::OsStr;
        assert!(Frame::from_flag(true, None).is_none());
        for v in ["", "0", "1", "true", "Progressive", " progressive", "progressive "] {
            assert!(Frame::from_flag(true, Some(OsStr::new(v))).is_none());
        }
        let enabled = Some(OsStr::new("progressive"));
        assert!(Frame::from_flag(false, enabled).is_none());
        assert!(Frame::from_flag(true, enabled).is_some());
    }

    #[test]
    fn separate_host_and_device_intervals() {
        let frame = Frame { id: 21, origin: Instant::now() };
        let mut batch = frame.start(2, 0, 3, true);
        batch.start = frame.origin + Duration::from_nanos(90);
        batch.previous = batch.start;
        batch.submitted(batch.start + Duration::from_nanos(10));
        batch.previous_ready(batch.start + Duration::from_nanos(30));
        batch.decoded(batch.start + Duration::from_nanos(60));
        batch.merged(batch.start + Duration::from_nanos(100));
        batch.completed(batch.start + Duration::from_nanos(150));
        batch.gpu_ns = Some(143.8);
        let mut line = Vec::new();
        batch.write(&mut line, 4, Duration::from_nanos(155)).unwrap();
        assert_eq!(line, b"PERF_BATCH,21,2,0,4,3,1,90,10,20,30,40,50,155,144\n");
    }

    #[test]
    fn no_previous_tile_and_no_timestamp_queries_are_distinguishable() {
        let frame = Frame { id: 2, origin: Instant::now() };
        let mut batch = frame.start(5, 6, 1, false);
        batch.start = frame.origin;
        batch.previous = batch.start;
        batch.submitted(batch.start + Duration::from_nanos(12));
        batch.completed(batch.start + Duration::from_nanos(32));
        let mut line = Vec::new();
        batch.write(&mut line, 7, Duration::from_nanos(32)).unwrap();
        assert_eq!(line, b"PERF_BATCH,2,5,6,1,1,0,0,12,0,0,0,20,32,NA\n");
        assert!(Frame::configured(true).is_none());
    }
}
