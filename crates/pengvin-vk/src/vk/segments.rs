//! Logical title offsets run back-to-back. The corresponding sparse Vulkan
//! buffers can have arbitrary gaps in the device address space.
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Segments {
    handles: Arc<[u64]>,
    bases: Arc<[u64]>,
    linear: bool,
    width: u64,
}

pub const fn width(span: u64, limit: u64) -> Option<u64> {
    if limit >= span && span != 0 {
        return Some(span);
    }
    // Keep a bounded number of equally sized, 64 KiB aligned segments.
    let mut shift = 1;
    while shift <= 8 {
        let n = span >> shift;
        if n >= 65536 && n <= limit && n % 65536 == 0 && span % n == 0 {
            return Some(n);
        }
        shift += 1;
    }
    None
}

/// Keep early, isolated allocations alive while looking for a full run. Freeing
/// them up front can make the driver's allocator hand back the same holes.
/// Only virtual space is reserved. No physical pages are bound here.
pub(super) fn reserve(
    width: u64,
    needed: usize,
    sparse_space: u64,
    allow_table: bool,
    mut create: impl FnMut() -> Result<(u64, u64), super::host::ArenaMissing>,
    destroy: impl Fn(u64),
) -> Result<(u64, Segments), super::host::ArenaMissing> {
    use super::host::ArenaMissing;
    use super::ffi::VK_ERROR_INITIALIZATION_FAILED;

    let invalid = ArenaMissing::Made {
        call: "invalid sparse buffer device address",
        result: VK_ERROR_INITIALIZATION_FAILED,
    };
    if width == 0 || needed == 0 {
        return Err(invalid);
    }
    let budget = (sparse_space / width).min(2 * needed as u64) as usize;
    if budget < needed {
        return Err(ArenaMissing::AddressSpace { has: sparse_space, needs: width.saturating_mul(needed as u64) });
    }
    let mut parts = Vec::with_capacity(needed);
    let result = (|| {
        loop {
            let (address, handle) = match create() {
                Ok(p) => p,
                // Extra buffers are only an optimization. Keep the checked
                // range if the driver refuses a speculative allocation.
                Err(_) if allow_table && parts.len() >= needed => break,
                Err(e) => return Err(e),
            };
            parts.push((address, handle));
            if address == 0 || address % 16 != 0 || address.checked_add(width).is_none() || handle == 0 {
                return Err(invalid);
            }
            if parts.len() < needed {
                continue;
            }
            parts.sort_unstable_by_key(|p| p.0);
            let mut start = 0;
            let mut best = 0..1;
            let mut gap = None;
            for (i, pair) in parts.windows(2).enumerate() {
                let spacing = pair[1].0 - pair[0].0;
                if spacing < width {
                    return Err(invalid);
                }
                if spacing > width {
                    gap.get_or_insert(spacing);
                    start = i + 1;
                } else if i + 2 - start > best.len() {
                    best = start..i + 2;
                }
            }
            if best.len() >= needed {
                let keep = best.start..best.start + needed;
                let layout = Segments::linear(width, &mut parts[keep.clone()]).ok_or(invalid)?;
                let base = parts[keep.start].0;
                if parts.len() > needed {
                    tracing::info!(extra = parts.len() - needed, needed, "recovered a linear sparse address range");
                }
                // Transfer ownership of only the selected handles to the arena.
                drop(parts.drain(keep));
                return Ok((base, layout));
            }
            // Uniform padding between every pair is not a stray allocation.
            // Stop if even a perfect continuation could not fill the run.
            if best.len() == 1 || budget.saturating_sub(parts.len()) < needed - best.len() {
                if allow_table {
                    break;
                }
                return Err(ArenaMissing::Fragmented {
                    width, needed, allocated: parts.len(), longest: best.len(), spacing: gap.unwrap_or(0),
                });
            }
        }
        let layout = Segments::from_buffers(width, &mut parts[..needed]).ok_or(invalid)?;
        drop(parts.drain(..needed));
        Ok((layout.bases[0], layout))
    })();
    for (_, handle) in parts {
        destroy(handle);
    }
    result
}

impl Segments {
    pub fn linear(width: u64, buffers: &mut [(u64, u64)]) -> Option<Self> {
        Self::from_buffers(width, buffers).filter(Self::is_linear)
    }

    pub fn from_buffers(width: u64, buffers: &mut [(u64, u64)]) -> Option<Self> {
        if width == 0 || buffers.is_empty() {
            return None;
        }
        buffers.sort_unstable_by_key(|p| p.0);
        let mut end = 0;
        let mut linear = true;
        for &(address, handle) in buffers.iter() {
            if handle == 0 || address == 0 || address % 16 != 0 || address < end {
                return None;
            }
            linear &= end == 0 || end == address;
            end = address.checked_add(width)?;
        }
        Some(Self {
            width, linear,
            bases: buffers.iter().map(|p| p.0).collect(),
            handles: buffers.iter().map(|p| p.1).collect(),
        })
    }

    pub fn is_linear(&self) -> bool {
        self.linear
    }

    /// (Test: `PENGVIN_ARENA_PARTS=<GiB>t`.) Read through the table though the parts are in a row.
    pub(super) fn pretend_table(mut self) -> Self {
        self.linear = false;
        self
    }

    pub fn bases(&self) -> &[u64] {
        &self.bases
    }

    pub fn width(&self) -> u64 {
        self.width
    }

    pub fn gpu_address(&self, offset: u64) -> Option<u64> {
        let base = self.bases.get((offset / self.width) as usize)?;
        Some(base + offset % self.width)
    }

    /// Inverse of gpu_address. A staging allocation may live in a gap.
    pub fn offset(&self, address: u64) -> Option<u64> {
        if self.linear {
            let off = address.checked_sub(self.bases[0])?;
            return (off < self.width * self.bases.len() as u64).then_some(off);
        }
        let i = self.bases.partition_point(|&base| base <= address).checked_sub(1)?;
        let local = address - self.bases[i];
        (local < self.width).then(|| i as u64 * self.width + local)
    }

    pub fn handles(&self) -> &[u64] {
        &self.handles
    }

    /// (VkBuffer, byte offset within the buffer, contiguous bytes remaining).
    pub fn at(&self, offset: u64) -> Option<(u64, u64, u64)> {
        let handle = *self.handles.get((offset / self.width) as usize)?;
        let local = offset % self.width;
        Some((handle, local, self.width - local))
    }

    pub fn pieces(&self, offset: u64, bytes: u64, mut record: impl FnMut(u64, u64, u64, u64)) -> Option<()> {
        if offset.checked_add(bytes)? > self.width.checked_mul(self.handles.len() as u64)? {
            return None;
        }
        let mut done = 0;
        while done < bytes {
            let (buffer, local, available) = self.at(offset + done)?;
            let n = available.min(bytes - done);
            record(buffer, local, done, n);
            done += n;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GB: u64 = 1 << 30;

    #[test]
    fn radeon_limit_and_reverse_allocation() {
        let span = 128 * GB;
        let n = width(span, 2 * GB).unwrap();
        assert_eq!(n, 2 * GB);
        assert_eq!(width(span, 0), None);
        assert_eq!(width(span, span), Some(span));
        let mut entries: Vec<_> = (0..64).rev().map(|i| ((i+3)*n, i+100)).collect();
        let parts = Segments::linear(n, &mut entries).unwrap();
        assert_eq!(parts.handles().len(), 64);
        assert_eq!(parts.at(span-1), Some((163, n-1, 1)));
        assert_eq!(parts.at(span), None);
        let mut copies = vec![];
        parts.pieces(n-4, n+8, |b, off, done, len| copies.push((b,off,done,len))).unwrap();
        assert_eq!(copies, [(100,n-4,0,4), (101,0,4,n), (102,0,n+4,4)]);
        assert_eq!(parts.pieces(span-4, 8, |_,_,_,_| panic!()), None);
        assert_eq!(parts.pieces(u64::MAX, 2, |_,_,_,_| panic!()), None);
    }

    #[test]
    fn skips_isolated_buffers_in_either_allocation_order() {
        use std::cell::RefCell;
        for reverse in [false, true] {
            let step = 2 * GB;
            let mut offered = (0..64).map(|i| {
                let address = if reverse { 100 - i } else { 4 + i };
                (address * step, i + 2)
            });
            let freed = RefCell::new(Vec::new());
            let mut first = Some((step, 1));
            let (base, parts) = reserve(
                step, 64, 65 * step, false,
                || Ok(first.take().or_else(|| offered.next()).unwrap()),
                |h| freed.borrow_mut().push(h),
            ).unwrap();
            assert_eq!(base, if reverse { 37 * step } else { 4 * step });
            assert_eq!(*freed.borrow(), [1]);
            for i in 0..64 {
                assert_eq!(parts.at(i * step), Some((if reverse { 65 - i } else { 2 + i }, 0, step)));
            }
        }
    }

    #[test]
    fn stays_within_budget_and_releases_every_handle_on_failure() {
        use super::super::host::ArenaMissing;
        use std::cell::RefCell;
        for (addresses, budget, expected) in [
            (vec![1, 3, 4, 5], 4, 3),       // no spare virtual space
            (vec![1, 3, 5, 7], 8, 1),       // driver pads every buffer
            (vec![1, 3, 4, 5], 8, 0),       // extra allocation fails
            (vec![1, 2, 2, 3], 8, 0),       // overlapping addresses
        ] {
            let freed = RefCell::new(Vec::new());
            let mut source = addresses.into_iter().enumerate();
            let error = reserve(
                GB, 4, budget * GB, false,
                || source.next().map(|(i, a)| (a * GB, i as u64 + 1)).ok_or(ArenaMissing::CardMemory),
                |h| freed.borrow_mut().push(h),
            ).unwrap_err();
            if expected != 0 {
                assert!(matches!(error, ArenaMissing::Fragmented { longest, .. } if longest == expected));
            } else {
                assert!(matches!(error, ArenaMissing::CardMemory | ArenaMissing::Made { .. }));
            }
            freed.borrow_mut().sort_unstable();
            assert_eq!(*freed.borrow(), [1, 2, 3, 4]);
        }
    }

    #[test]
    fn rejects_gaps_and_overlaps() {
        for second in [GB, 2*GB - 65536, 2*GB + 65536] {
            assert!(Segments::linear(GB, &mut [(GB, 1), (second, 2)]).is_none());
        }
    }

    #[test]
    fn radeon_segment_table_skips_variable_gaps_and_frees_spares() {
        use std::cell::RefCell;
        let w = 2 * GB;
        let mut next = 0u64;
        let freed = RefCell::new(Vec::new());
        let (_, parts) = reserve(w, 64, 128 * w, true, || {
            let i = next;
            next += 1;
            // First spacing from WinCheck, one adjacent pair, other gaps vary.
            let gap = i.saturating_sub(1u64) * 65536 + if i > 0 { 262144 } else { 0 }
                - if i >= 4 { 65536 } else { 0 };
            Ok(((i + 1) * w + gap, 1 + i))
        }, |h| freed.borrow_mut().push(h)).unwrap();
        assert!(!parts.is_linear());
        assert_eq!(parts.bases()[1] - parts.bases()[0], 0x80040000);
        assert_eq!(*freed.borrow(), [65, 66, 67]);
        for i in 0..64 {
            for k in [0, 1, w - 1] {
                let off = i * w + k;
                let addr = parts.gpu_address(off).unwrap();
                assert_eq!(parts.offset(addr), Some(off));
                assert_eq!(parts.at(off), Some((i + 1, k, w - k)));
            }
        }
        assert_eq!(parts.gpu_address(64 * w), None);
        assert_eq!(parts.offset(2 * w), None);
        assert_eq!(parts.offset(u64::MAX), None);
        assert_eq!(parts.offset(0), None);
        assert_eq!(parts.at(parts.offset(2 * w - 4).unwrap() + 4), Some((2, 0, w)));
    }

    #[test]
    fn table_still_rejects_invalid_addresses() {
        for pair in [(0, 2), (GB + 16, 2), (2 * GB + 1, 2), (2 * GB, 0), (u64::MAX - 15, 2)] {
            assert!(Segments::from_buffers(GB, &mut [(GB, 1), pair]).is_none());
        }
    }
}
