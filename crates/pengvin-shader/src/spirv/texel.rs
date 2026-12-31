use super::indexed_abi::{NUM_F32, NUM_I32, NUM_U32};

pub const START: u64 = 4 << 20;
pub const END: u64 = 1 << 37;
pub const LOG_TEXELS: u32 = 27;
pub const SET: u32 = 1;

#[derive(Clone, Copy)]
pub struct Windows {
    pub vk_format: u32,
    pub class: u32,
    pub shift: u32,
}

impl Windows {
    pub fn bytes(self) -> u64 {
        1 << (LOG_TEXELS + self.shift)
    }

    pub fn count(self) -> u32 {
        (END - START).div_ceil(self.bytes()) as u32
    }
}

fn shape(format: u32) -> Option<Windows> {
    let spec = super::mem::gfx10_format_entry(format);
    let numeric = spec >> 24 & 7;
    let class = match numeric {
        0 | 1 => NUM_F32,
        4 => NUM_U32,
        5 => NUM_I32,
        _ => return None,
    };
    let (vk_format, shift) = match format {
        1..=6 => (9 + numeric, 0),
        7..=13 => (70 + numeric, 1),
        14..=19 => (16 + numeric, 1),
        20..=21 => (94 + numeric, 2),
        23..=29 => (77 + numeric, 2),
        50 | 54 => (64 + numeric, 2),
        56..=61 => (37 + numeric, 2),
        62..=63 => (97 + numeric, 3),
        65..=71 => (91 + numeric, 3),
        75..=76 => (103 + numeric, 4),
        _ => return None,
    };
    Some(Windows { vk_format, class, shift })
}

pub fn windows() -> impl Iterator<Item = Windows> {
    (1..=77).filter_map(shape)
}

pub(super) fn entry(format: u32, store: bool) -> u32 {
    let meta = super::mem::gfx10_format_entry(format);
    let numeric = meta >> 24 & 7;
    let width = meta & 63;
    let (format, conversion) = match (numeric, width) {
        (0..=3, 8 | 16) | (0, 10) if store => (format + 4 - (numeric & 2), 5 + (numeric & 1)),
        (2 | 3, 8 | 16) => (format + 2, numeric),
        (6, 16) => (format - 2, 1),
        (6, 32) => (format - 2, 4),
        _ => (format, 0),
    };
    let Some(view) = shape(format) else { return 0 };
    let first: u32 = windows().take_while(|w| w.vk_format != view.vk_format)
        .filter(|w| w.class == view.class).map(Windows::count).sum();
    assert!(first + view.count() <= 1 << 14);
    first | view.shift << 14 | view.class << 17 | 1 << 19 | conversion << 20 | (meta >> 28) << 23
        | if store { width << 26 } else { 0 }
}

/// The arena's texel views for `Target::arena_texels`: a row of windows a format, a window starting at each GiB of title
/// memory and two GiB long, so that no buffer of up to a GiB crosses the end of its own.
pub mod arena {
    pub const LOG_WINDOW: u32 = 30;
    pub const WINDOWS: u32 = 1 << (37 - LOG_WINDOW);
    pub const WINDOW_BYTES: u64 = 2 << LOG_WINDOW;
    /// Set 1's binding of the same views as storage texel buffers, for `Target::arena_stores`.
    pub const STORAGE: u32 = 1;

    /// A format's entry: its own channel selectors in bits 0-11, as a V# has them, bytes of an element less one from
    /// `MASK_AT`, their log2 from `SHIFT_AT`, its row from `ROW_AT`, and OOB_SELECT 1 at a V#'s place.
    pub(crate) const MASK_AT: u32 = 12;
    pub(crate) const SHIFT_AT: u32 = 16;
    pub(crate) const ROW_AT: u32 = 19;
    pub(crate) const OOB: u32 = 3 << 28;
    /// Selectors no V# has with this OOB_SELECT: such a format is decoded in software.
    pub(crate) const NONE: u32 = 0xfff;

    /// Words of the buffer in which programs say that the views did not serve them (`Target::arena_lean`), one a program.
    pub const TOLD_WORDS: u32 = 1 << 16;
    /// Set in every word said; a V#'s type field, 0 for a buffer.
    pub const TOLD: u32 = 1 << 31;

    /// That buffer's place in the storage array: after every window.
    pub fn told() -> u32 {
        rows().count() as u32 * WINDOWS
    }

    pub fn told_at(program: u32) -> u32 {
        program % TOLD_WORDS
    }

    /// `VkFormat` and log2 of the element's bytes; `None` for scaled, 96-bit and rarely made formats.
    fn shape(format: u32) -> Option<(u32, u32)> {
        let numeric = crate::spirv::mem::gfx10_format_entry(format) >> 24 & 7;
        if matches!(numeric, 2 | 3) {
            return None;
        }
        Some(match format {
            1..=6 => (9 + numeric, 0),
            7..=13 => (70 + numeric, 1),
            14..=19 => (16 + numeric, 1),
            20..=22 => (94 + numeric, 2),
            23..=29 => (77 + numeric, 2),
            36 => (122, 2),
            50 | 54 => (64 + numeric, 2),
            56..=61 => (37 + numeric, 2),
            62..=64 => (97 + numeric, 3),
            65..=71 => (91 + numeric, 3),
            75..=77 => (103 + numeric, 4),
            _ => return None,
        })
    }

    /// `VkFormat` and element bytes of each row, in order.
    pub fn rows() -> impl Iterator<Item = (u32, u64)> {
        (1..=77).filter_map(shape).map(|(vk, shift)| (vk, 1 << shift))
    }

    pub(crate) fn entry(format: u32) -> u32 {
        // An empty V#, all zero: any row of four channels gives its zeros, as it has no records.
        let empty = format == 0;
        let Some((vk, shift)) = shape(if empty { 56 } else { format }) else { return NONE };
        let row = rows().take_while(|row| row.0 != vk).count() as u32;
        assert!(row < 64);
        if empty {
            return row << ROW_AT;
        }
        let channels = crate::spirv::mem::gfx10_format_entry(format) >> 28;
        let selectors = (0..4).map(|c| if c < channels { (4 + c) << (3 * c) } else { u32::from(c == 3) << 9 }).sum::<u32>();
        selectors | ((1 << shift) - 1) << MASK_AT | shift << SHIFT_AT | row << ROW_AT | 1 << 28
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_row_a_format_and_natural_selectors() {
            let rows: Vec<_> = rows().collect();
            assert_eq!(rows.len(), 39);
            let mut formats: Vec<_> = rows.iter().map(|row| row.0).collect();
            formats.sort_unstable();
            formats.dedup();
            assert_eq!(formats.len(), rows.len());
            for format in 1..=77 {
                let Some((vk, shift)) = shape(format) else {
                    assert_eq!(entry(format), NONE);
                    continue;
                };
                let e = entry(format);
                assert_eq!(rows[(e >> ROW_AT & 63) as usize], (vk, 1 << shift));
                assert_eq!((e >> MASK_AT & 15, e >> SHIFT_AT & 7), ((1 << shift) - 1, shift));
            }
            assert_eq!(entry(22) & 0xfff, 4 | 1 << 9, "R32_FLOAT reads X001");
            assert_eq!(entry(64) & 0xfff, 4 | 5 << 3 | 1 << 9, "R32G32_FLOAT reads XY01");
            assert_eq!(entry(0) & (0xffff | OOB), 0);
        }
    }
}
