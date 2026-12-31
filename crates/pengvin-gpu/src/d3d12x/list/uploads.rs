use std::sync::Arc;

use pengvin_probe::Mutex;

use super::CommandList;
use crate::um::CELL;
use crate::vk::ffi::VkCommandBuffer;

pengvin_core::switch!(KEEP_UPLOADS = "dev.gpu.keep_uploads", NvidiaAndWindows, Live,
    "Copies small uploads as the title hands their list over, so that a card more than a frame behind does not read the next frame's.");

const CHUNK: usize = 256 << 10;
const MOST: u64 = 128 << 10;
const CELLS: usize = 4;

/// The chunks no list reads, and how many cells they were cut from: memory of ours comes in whole cells.
static IDLE: Mutex<(Vec<usize>, usize)> = Mutex::new((Vec::new(), 0));

struct Chunk(usize);

impl Chunk {
    fn take() -> Option<Self> {
        let mut idle = IDLE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = idle.0.pop() {
            return Some(Self(at));
        }
        if idle.1 == CELLS {
            return None;
        }
        let cell = crate::um::own(CELL, false, crate::um::Origin::Ours)?;
        idle.1 += 1;
        idle.0.extend((cell + CHUNK..cell + CELL).step_by(CHUNK));
        Some(Self(cell))
    }
}

impl Drop for Chunk {
    fn drop(&mut self) {
        IDLE.lock().unwrap_or_else(|e| e.into_inner()).0.push(self.0);
    }
}

struct Kept {
    from: usize,
    to: usize,
    len: usize,
}

impl Kept {
    fn fill(&self) {
        // SAFETY: a part of a chunk that is its list's until the card is done with it.
        let to = unsafe { std::slice::from_raw_parts_mut(self.to as *mut u8, self.len) };
        if pengvin_linux::mem::read(self.from, to).is_err() {
            // What the chunk held for another list must not be read as this upload.
            to.fill(0);
            tracing::error!(from = format_args!("{:#x}", self.from), len = self.len, "the title handed over a copy from memory it no longer maps");
        }
    }
}

/// The title rewrites some upload memory in place each frame, counting on the card to have copied it by then.
#[derive(Default)]
pub(super) struct Uploads {
    kept: Vec<Kept>,
    /// All of them stay until the list is reset: the title may hand it over again.
    chunks: Vec<Arc<Chunk>>,
    used: usize,
    held_by: VkCommandBuffer,
}

impl Uploads {
    pub(super) fn clear(&mut self) {
        self.kept.clear();
        self.chunks.clear();
    }

    /// The title may write an upload until it hands its list over.
    pub(super) fn sent(&self) {
        self.kept.iter().for_each(Kept::fill);
    }
}

impl CommandList {
    /// Where the card is to read `len` bytes at `from` in an upload heap: a copy of ours, while there is room for one.
    pub(super) fn keep_upload(&mut self, from: u64, len: u64) -> u64 {
        if len > MOST || self.cmd == 0 || !KEEP_UPLOADS.on() {
            return from;
        }
        let bytes = len as usize;
        // The copy keeps the offset the title gave it within 256 bytes, which its row and texel sizes ask for.
        let lead = from as usize % 256;
        let uploads = &mut self.uploads;
        if uploads.chunks.is_empty() || uploads.used + lead + bytes > CHUNK {
            let Some(chunk) = Chunk::take() else { return from };
            uploads.chunks.push(Arc::new(chunk));
            uploads.used = 0;
            uploads.held_by = 0;
        }
        let chunk = uploads.chunks.last().unwrap();
        if uploads.held_by != self.cmd {
            uploads.held_by = self.cmd;
            crate::d3d12x::sync::hold(self.cmd, chunk.clone());
        }
        let to = chunk.0 + uploads.used + lead;
        uploads.used = (uploads.used + lead + bytes).next_multiple_of(256);
        uploads.kept.push(Kept { from: from as usize, to, len: bytes });
        to as u64
    }
}
