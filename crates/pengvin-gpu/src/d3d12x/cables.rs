//! Power cables. The title draws a thin cable up to half again as wide as it is, and takes pixels back out of it by
//! noise that changes every frame. An upscaler gets loose pixels for a cable and makes a frayed rope of them. Here a
//! cable keeps its own width and all of its pixels.

struct Program {
    id: u32,
    bytes: usize,
    /// Where a word is, the title's word, and ours.
    words: &'static [(usize, u32, u32)],
}

const PROGRAMS: [Program; 2] = [
    Program {
        id: 0x0940_5c08,
        bytes: 1944,
        // The pixel goes when its coverage is below the noise: compared with itself, it never is.
        words: &[(0xb8, 0x7c02_0b04, 0x7c02_0904)],
    },
    Program {
        id: 0x9992_2aa0,
        bytes: 2712,
        // The half of its width a cable gains at most, in this frame and in the last one: none.
        words: &[(0x574, 0x100e_0ef0, 0x100e_0e80), (0x6f0, 0x1c45_e480, 0x1c45_0080)],
    },
];

pub(super) fn keep_whole(id: u32, code: &[u8]) -> Option<Vec<u8>> {
    let program = PROGRAMS.iter().find(|p| p.id == id && p.bytes == code.len())?;
    let mut whole = code.to_vec();
    for &(at, title, ours) in program.words {
        let word = &mut whole[at..at + 4];
        if *word != title.to_le_bytes() {
            return None;
        }
        word.copy_from_slice(&ours.to_le_bytes());
    }
    Some(whole)
}
