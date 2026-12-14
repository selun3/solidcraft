//! One idle atlas entry, only on an explicit sequential scanline device.
//! The caller reserves memory and publishes only after all GPU work and
//! the row consumer finish successfully.
use super::atlas_delta::{Delta, changed_span};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};
use wgpu::{Buffer, BufferUsages as B, Device, Queue, util::DeviceExt};

const CAP_BYTES: usize = 8 << 20;
// Previous CPU mirror + GPU allocation + worst-case staging write.
// New job capture and output remain in the ordinary admission estimate.
pub(super) const RESERVE_BYTES: u64 = 3 * CAP_BYTES as u64;

pub(super) struct AtlasEntry {
    bytes: Vec<u8>,
    buffer: Buffer,
}
/// Logical upload bytes, not driver transfers or timings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanlineAtlasStats {
    pub full_uploads: u64,
    pub reused_buffers: u64,
    pub uploaded_bytes: u64,
}
#[derive(Default)]
pub(super) struct ScanlineAtlas {
    idle: Mutex<Option<AtlasEntry>>,
    full_uploads: AtomicU64,
    reused_buffers: AtomicU64,
    uploaded_bytes: AtomicU64,
}
impl ScanlineAtlas {
    pub(super) fn stats(&self) -> ScanlineAtlasStats {
        ScanlineAtlasStats {
            full_uploads: self.full_uploads.load(Ordering::Relaxed),
            reused_buffers: self.reused_buffers.load(Ordering::Relaxed),
            uploaded_bytes: self.uploaded_bytes.load(Ordering::Relaxed),
        }
    }

    fn full(&self, len: usize) {
        self.full_uploads.fetch_add(1, Ordering::Relaxed);
        self.uploaded_bytes.fetch_add(len as u64, Ordering::Relaxed);
    }

    pub(super) fn discard(&self) {
        if let Ok(mut idle) = self.idle.lock() {
            idle.take();
        }
    }

    pub(super) fn prepare(&self, device: &Device, queue: &Queue, bytes: Vec<u8>) -> (Buffer, Option<AtlasEntry>) {
        let old = self.idle.lock().ok().and_then(|mut slot| slot.take());
        let eligible = !bytes.is_empty() && bytes.capacity() <= CAP_BYTES && bytes.len().is_multiple_of(4);
        let create = || {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("scanline planar atlas"),
                contents: &bytes,
                usage: if eligible { B::STORAGE | B::COPY_DST } else { B::STORAGE },
            })
        };
        if !eligible {
            drop(old);
            self.full(bytes.len());
            return (create(), None);
        }
        let buffer = match old {
            Some(entry) if entry.bytes.len() == bytes.len() => {
                match changed_span(&entry.bytes, &bytes) {
                    Delta::Unchanged => (),
                    Delta::Span(span) => {
                        self.uploaded_bytes.fetch_add(span.len() as u64, Ordering::Relaxed);
                        queue.write_buffer(&entry.buffer, span.start as u64, &bytes[span]);
                    }
                    Delta::Full => {
                        self.full(bytes.len());
                        return (create(), None);
                    }
                }
                self.reused_buffers.fetch_add(1, Ordering::Relaxed);
                entry.buffer
            }
            _ => {
                self.full(bytes.len());
                create()
            }
        };
        (buffer.clone(), Some(AtlasEntry { bytes, buffer }))
    }

    pub(super) fn publish(&self, entry: AtlasEntry) {
        if let Ok(mut idle) = self.idle.lock() {
            *idle = Some(entry);
        }
    }
}
