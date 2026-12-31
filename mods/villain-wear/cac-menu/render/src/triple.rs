//! Canvas publication: one writer (the UI thread), one reader (the Present thread), three buffers, no locks.
//!
//! Protocol (the classic triple buffer). The writer privately owns `back`, the reader privately owns `front`,
//! and `middle` (one atomic: slot index plus a DIRTY bit) is the hand-over point. Publishing swaps `back` with
//! `middle` and marks it dirty; acquiring swaps `front` with `middle` when it is dirty. A slot is only ever
//! written by whoever owns it exclusively, so a buffer the renderer is still reading can never be overwritten,
//! and neither side ever waits for the other. If the writer is faster, unread frames are dropped (counted) and
//! their dirty rectangles are merged into the next frame, so the GPU texture still ends up exact.

use std::cell::{Cell, UnsafeCell};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::*};
use std::sync::Arc;

use crate::dirty::{DirtySet, TileDiff};
use crate::premul::{premultiply_copy, premultiply_copy_rect};

const DIRTY: u8 = 0x80;
const IDX: u8 = 0x03;

struct Slot {
    w: u32,
    h: u32,
    px_arc: Arc<[u8]>,
    dirty: DirtySet,
    seq: u64,
}

pub struct Shared {
    slots: [UnsafeCell<Slot>; 3],
    middle: AtomicU8,
    closed: AtomicBool,
    need_full: AtomicBool,
    /// The studio is open: the renderer draws nothing at all while this is false.
    visible: AtomicBool,
    /// Backbuffer size reported by the renderer: (w << 32) | h, 0 when unknown.
    target: AtomicU64,
    published: AtomicU64,
    dropped: AtomicU64,
    delivered: AtomicU64,
}

// SAFETY: a slot is accessed only by its exclusive owner (writer: `back`, reader: `front`); `middle`'s slot is
// touched by nobody except a read-only peek of its dirty set by the writer, while the reader can only read it.
unsafe impl Sync for Shared {}
unsafe impl Send for Shared {}

pub struct Writer {
    s: Arc<Shared>,
    back: u8,
    seq: u64,
    diff: TileDiff,
    /// Per-slot accumulated dirty rectangles so `back` only premultiplies tiles changed since that slot was last written,
    /// keeping every published buffer 100% pixel-complete for both partial and full-frame readers.
    slot_dirty: [DirtySet; 3],
}

pub struct Reader {
    s: Arc<Shared>,
    front: u8,
    last_seq: u64,
    /// `request_full` was called: the next delivery (re-delivering `front` if nothing new) is a full upload.
    full_pending: Cell<bool>,
}

/// One delivered frame: premultiplied RGBA of exactly `w` x `h`, valid until the next `acquire`.
pub struct Frame<'a> {
    pub w: u32,
    pub h: u32,
    pub pixels: &'a [u8],
    /// Pre-built `Arc<[u8]>` prepared on the UI thread so the Present thread clones a pointer (zero-copy).
    pub pixels_arc: &'a Arc<[u8]>,
    pub dirty: DirtySet,
    pub seq: u64,
    /// Published frames that were never delivered between the previous delivered frame and this one.
    pub skipped: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Closed;

fn slot() -> UnsafeCell<Slot> {
    UnsafeCell::new(Slot { w: 0, h: 0, px_arc: Arc::from([] as [u8; 0]), dirty: DirtySet::empty(0, 0), seq: 0 })
}

pub fn channel() -> (Writer, Reader) {
    let s = Arc::new(Shared {
        slots: [slot(), slot(), slot()],
        middle: AtomicU8::new(2),
        closed: AtomicBool::new(false),
        need_full: AtomicBool::new(true),
        visible: AtomicBool::new(false),
        target: AtomicU64::new(0),
        published: AtomicU64::new(0),
        dropped: AtomicU64::new(0),
        delivered: AtomicU64::new(0),
    });
    (
        Writer {
            s: s.clone(),
            back: 0,
            seq: 0,
            diff: TileDiff::new(64),
            slot_dirty: [DirtySet::full(0, 0), DirtySet::full(0, 0), DirtySet::full(0, 0)],
        },
        Reader { s, front: 1, last_seq: 0, full_pending: Cell::new(false) },
    )
}

impl Shared {
    pub fn stats(&self) -> (u64, u64, u64) {
        (self.published.load(Relaxed), self.dropped.load(Relaxed), self.delivered.load(Relaxed))
    }
}

impl Writer {
    /// The backbuffer size the renderer last reported (the UI should draw at exactly this size).
    pub fn target_size(&self) -> Option<(u32, u32)> {
        let t = self.s.target.load(Acquire);
        (t != 0).then_some(((t >> 32) as u32, t as u32))
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.s
    }

    pub fn close(&self) {
        self.s.closed.store(true, Release);
    }

    pub fn is_closed(&self) -> bool {
        self.s.closed.load(Acquire)
    }

    /// Show or hide the overlay. Showing asks for a full upload (the texture may be stale).
    pub fn set_visible(&self, v: bool) {
        if v {
            self.s.need_full.store(true, Release);
        }
        self.s.visible.store(v, Release);
    }

    /// Converts a straight-alpha canvas to premultiplied, finds what changed since the last submitted canvas,
    /// and publishes. Never blocks. `Ok(true)` when a frame was published, `Ok(false)` when nothing changed,
    /// `Err(Closed)` after shutdown.
    pub fn submit(&mut self, w: u32, h: u32, straight_rgba: &[u8]) -> Result<bool, Closed> {
        if self.is_closed() {
            return Err(Closed);
        }
        let n = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4));
        assert_eq!(Some(straight_rgba.len()), n);
        let force = self.s.need_full.swap(false, AcqRel);
        let dirty = self.diff.update(w, h, straight_rgba, force);
        if dirty.is_empty() {
            return Ok(false); // nothing changed since the last frame: nothing to publish
        }
        let back_idx = self.back as usize;
        // SAFETY: `back` is exclusively ours. Reuse `px_arc` in place via `Arc::get_mut` when the
        // Present thread has dropped its clone, avoiding a full-canvas alloc + memcpy each frame.
        let slot = unsafe { &mut *self.s.slots[back_idx].get() };
        let resized = slot.w != w || slot.h != h || slot.px_arc.len() != straight_rgba.len();
        let reallocated = if !resized {
            if Arc::get_mut(&mut slot.px_arc).is_none() {
                slot.px_arc = Arc::from(vec![0u8; straight_rgba.len()].into_boxed_slice());
                true
            } else {
                false
            }
        } else {
            slot.px_arc = Arc::from(vec![0u8; straight_rgba.len()].into_boxed_slice());
            true
        };
        for sd in &mut self.slot_dirty {
            if sd.size() != (w, h) {
                *sd = DirtySet::full(w, h);
            } else {
                sd.merge(&dirty);
            }
        }
        if reallocated {
            self.slot_dirty[back_idx] = DirtySet::full(w, h);
        }
        let dst = Arc::get_mut(&mut slot.px_arc).unwrap();
        let copy_set = self.slot_dirty[back_idx];
        if copy_set.is_full() {
            premultiply_copy(straight_rgba, dst);
        } else {
            for &r in copy_set.rects() {
                premultiply_copy_rect(straight_rgba, dst, w, h, r);
            }
        }
        self.slot_dirty[back_idx] = DirtySet::empty(w, h);
        slot.w = w;
        slot.h = h;
        self.publish(dirty)?;
        Ok(true)
    }

    fn publish(&mut self, mut dirty: DirtySet) -> Result<(), Closed> {
        // a frame still waiting in `middle` is about to be dropped: its rectangles must ride along
        let m = self.s.middle.load(Acquire);
        if m & DIRTY != 0 {
            // SAFETY: nobody writes `middle`'s slot; the reader may only read it after taking it.
            let mid = unsafe { &*self.s.slots[(m & IDX) as usize].get() };
            dirty.merge(&mid.dirty);
        }
        self.seq += 1;
        // SAFETY: still our exclusive `back`.
        let slot = unsafe { &mut *self.s.slots[self.back as usize].get() };
        slot.dirty = dirty;
        slot.seq = self.seq;
        let old = self.s.middle.swap(self.back | DIRTY, AcqRel);
        self.back = old & IDX;
        self.s.published.fetch_add(1, Relaxed);
        if old & DIRTY != 0 {
            // that frame was never delivered
            self.s.dropped.fetch_add(1, Relaxed);
        }
        Ok(())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.s.closed.store(true, Release);
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.s.closed.store(true, Release);
    }
}

impl Reader {
    pub fn close(&self) {
        self.s.closed.store(true, Release);
    }

    pub fn is_closed(&self) -> bool {
        self.s.closed.load(Acquire)
    }

    /// Whether the studio is open. While false the renderer must not draw or upload anything.
    pub fn visible(&self) -> bool {
        self.s.visible.load(Acquire)
    }

    /// The newest frame not yet delivered, or `None` (nothing new, or shut down). Never blocks, never allocates.
    pub fn acquire(&mut self) -> Option<Frame<'_>> {
        if self.is_closed() {
            return None;
        }
        let want_full = self.full_pending.get();
        if self.s.middle.load(Acquire) & DIRTY == 0 {
            // nothing new; a renderer that lost its texture gets the last delivered frame again, in full
            if !want_full || self.last_seq == 0 {
                return None;
            }
        } else {
            let old = self.s.middle.swap(self.front, AcqRel);
            debug_assert!(old & DIRTY != 0);
            self.front = old & IDX;
            self.s.delivered.fetch_add(1, Relaxed);
        }
        self.full_pending.set(false);
        // SAFETY: `front` is exclusively the reader's now; the writer only touches its own `back`.
        let slot = unsafe { &*self.s.slots[self.front as usize].get() };
        let skipped = slot.seq.saturating_sub(self.last_seq).saturating_sub(1);
        self.last_seq = slot.seq;
        let mut dirty = slot.dirty;
        if want_full {
            dirty.make_full();
        }
        Some(Frame { w: slot.w, h: slot.h, pixels: &slot.px_arc, pixels_arc: &slot.px_arc, dirty, seq: slot.seq, skipped })
    }

    /// The renderer's backbuffer size (call on Present and ResizeBuffers).
    pub fn report_target(&self, w: u32, h: u32) {
        self.s.target.store(((w as u64) << 32) | h as u64, Release);
    }

    /// The renderer lost its texture (resize, device reset): the next frame must be a full upload.
    pub fn request_full(&self) {
        self.full_pending.set(true);
        self.s.need_full.store(true, Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dirty::Rect;

    fn canvas(w: u32, h: u32, v: u8) -> Vec<u8> {
        vec![v; (w * h * 4) as usize]
    }

    #[test]
    fn publish_then_acquire_delivers_premultiplied_pixels_of_the_exact_size() {
        let (mut w, mut r) = channel();
        assert!(r.acquire().is_none());
        let mut c = vec![0u8; 8 * 4 * 4];
        for p in c.chunks_exact_mut(4) {
            p.copy_from_slice(&[200, 100, 50, 128]);
        }
        w.submit(8, 4, &c).unwrap();
        let f = r.acquire().expect("a frame");
        assert_eq!((f.w, f.h), (8, 4));
        assert_eq!(&f.pixels[0..4], &[100, 50, 25, 128]);
        assert!(f.dirty.is_full(), "the first frame is a full upload");
        drop(f);
        assert!(r.acquire().is_none(), "nothing new");
    }

    #[test]
    fn an_unchanged_canvas_publishes_nothing() {
        let (mut w, mut r) = channel();
        let c = canvas(64, 64, 9);
        w.submit(64, 64, &c).unwrap();
        r.acquire().unwrap();
        w.submit(64, 64, &c).unwrap();
        assert!(r.acquire().is_none());
    }

    #[test]
    fn exhaustion_drops_old_frames_but_keeps_every_changed_rectangle() {
        let (mut w, mut r) = channel();
        let (cw, ch) = (256u32, 256u32);
        let mut c = canvas(cw, ch, 0);
        w.submit(cw, ch, &c).unwrap();
        r.acquire().unwrap();
        let mut touched = vec![];
        for i in 0..50u32 {
            let (x, y) = ((i * 37) % 250, (i * 53) % 250);
            c[((y * cw + x) * 4) as usize] = (i + 1) as u8;
            touched.push(Rect::new(x, y, 1, 1));
            w.submit(cw, ch, &c).unwrap();
        }
        let f = r.acquire().unwrap();
        assert_eq!(f.skipped, 49, "the reader fell 49 frames behind");
        for t in &touched {
            assert!(f.dirty.covers(t), "{t:?} was dropped with a skipped frame");
        }
        let (published, dropped, delivered) = w.shared().stats();
        assert_eq!((published, dropped, delivered), (51, 49, 2));
    }

    #[test]
    fn a_frame_being_read_is_never_overwritten() {
        let (mut w, mut r) = channel();
        w.submit(16, 16, &canvas(16, 16, 11)).unwrap();
        let held = r.acquire().unwrap();
        let before: Vec<u8> = held.pixels.to_vec();
        for v in 12..60u8 {
            w.submit(16, 16, &canvas(16, 16, v)).unwrap();
        }
        assert_eq!(held.pixels, &before[..], "published frames never touch the reader's buffer");
    }

    #[test]
    fn resizing_gives_a_full_frame_of_the_new_exact_size() {
        let (mut w, mut r) = channel();
        w.submit(32, 32, &canvas(32, 32, 1)).unwrap();
        r.acquire().unwrap();
        w.submit(48, 20, &canvas(48, 20, 2)).unwrap();
        let f = r.acquire().unwrap();
        assert_eq!((f.w, f.h, f.pixels.len()), (48, 20, 48 * 20 * 4));
        assert!(f.dirty.is_full());
        r.request_full();
        w.submit(48, 20, &canvas(48, 20, 2)).unwrap();
        assert!(r.acquire().unwrap().dirty.is_full(), "a renderer that lost its texture gets everything again");
    }

    #[test]
    fn visibility_is_a_flag_the_renderer_reads_and_showing_forces_a_full_frame() {
        let (mut w, mut r) = channel();
        assert!(!r.visible());
        w.submit(8, 8, &canvas(8, 8, 1)).unwrap();
        r.acquire().unwrap();
        w.set_visible(true);
        assert!(r.visible());
        w.submit(8, 8, &canvas(8, 8, 1)).unwrap();
        assert!(r.acquire().unwrap().dirty.is_full());
        w.set_visible(false);
        assert!(!r.visible());
    }

    #[test]
    fn the_renderers_target_size_reaches_the_writer() {
        let (w, r) = channel();
        assert_eq!(w.target_size(), None);
        r.report_target(2560, 1440);
        assert_eq!(w.target_size(), Some((2560, 1440)));
    }

    #[test]
    fn shutdown_stops_both_sides_without_blocking() {
        let (mut w, mut r) = channel();
        w.submit(8, 8, &canvas(8, 8, 3)).unwrap();
        r.close();
        assert!(r.acquire().is_none());
        assert_eq!(w.submit(8, 8, &canvas(8, 8, 4)), Err(Closed));
        let (w2, mut r2) = channel();
        w2.close();
        assert!(r2.acquire().is_none());
    }

    #[test]
    fn concurrent_writer_and_reader_never_see_a_torn_frame() {
        let (mut w, mut r) = channel();
        let writer = std::thread::spawn(move || {
            for i in 0..20_000u32 {
                // every pixel carries the same value: a torn frame would show two values
                let v = (i % 251) as u8 + 1;
                let size = if i % 997 == 0 { (40, 30) } else { (64, 48) };
                let c = canvas(size.0, size.1, v);
                if w.submit(size.0, size.1, &c).is_err() {
                    break;
                }
            }
            w.close();
        });
        let mut seen = 0u64;
        let mut last_seq = 0;
        while !r.is_closed() || seen == 0 {
            if let Some(f) = r.acquire() {
                let first = f.pixels[0];
                assert!(f.pixels.chunks_exact(4).all(|p| p == [first, first, first, 255].map(|x| x) || p[0] == first), "torn frame");
                assert_eq!(f.pixels.len(), (f.w * f.h * 4) as usize);
                assert!(f.seq > last_seq, "frames only move forward");
                last_seq = f.seq;
                seen += 1;
            } else if r.is_closed() {
                break;
            } else {
                std::thread::yield_now();
            }
        }
        writer.join().unwrap();
        assert!(seen > 0);
    }
}
