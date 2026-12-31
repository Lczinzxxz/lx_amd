//! Two props of the title's that are see-through from afar wherever their paint is chipped: a
//! fridge and a cooker.
//!
//! The fourth channel of a material's texture says where the paint goes, or how solid the material
//! is: a switch among the material's constants picks which. It is on for these two up close. Their
//! coarser level has the same materials, with the same textures and constants, but the switch left
//! off. The fridge's own lamp then lights the front of its door through the chips. Here the switch
//! is taken over from the level up close, as the props are read.

use super::{Request, ZLIB};

/// The size of a material's constants, and the switch in them: a float, 1 or 0.
const CONSTANTS: usize = 0x1f0;
const SWITCH: std::ops::Range<usize> = 0x100..0x104;

struct Prop {
    /// Its read of `levels.rpf`: where, and the packed size.
    offset: u64,
    packed: u32,
    /// The constants of a material up close, and of the same one from afar.
    materials: &'static [(usize, usize)],
}

const PROPS: [Prop; 2] = [
    // prop_am_cooker_01b
    Prop { offset: 0x10_0fb7_8010, packed: 0x28dc, materials: &[(0x2408, 0x2b88)] },
    // prop_am_fridge_04a
    Prop { offset: 0x10_0fdc_9010, packed: 0x4184, materials: &[(0x68c8, 0x7048), (0x6dc8, 0x72c8)] },
];

/// Corrects `out`, what `request` unpacked to, when it is one of the props. A material that differs
/// in more than the switch is not the one known here, and stays as it is.
pub(super) fn correct(request: &Request, out: &mut [u8]) {
    let of = |prop: &&Prop| prop.offset == request.offset && prop.packed == request.source_size;
    let Some(prop) = PROPS.iter().find(of).filter(|_| request.options & ZLIB != 0) else { return };
    for &(near, far) in prop.materials {
        let Some(near) = out.get(near..near + CONSTANTS).and_then(|m| <[u8; CONSTANTS]>::try_from(m).ok()) else { return };
        let Some(far) = out.get_mut(far..far + CONSTANTS) else { return };
        if near[..SWITCH.start] == far[..SWITCH.start] && near[SWITCH.end..] == far[SWITCH.end..] {
            far[SWITCH].copy_from_slice(&near[SWITCH]);
        }
    }
}
