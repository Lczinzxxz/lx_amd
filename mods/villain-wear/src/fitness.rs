//! The fitness shape piece (`0x1e047664`, Modmee 0.31.20 `story_body.inc`): the body the character trained, a worn piece
//! that every look keeps.

use cac_body_pure as fit;

/// Preserves the live fitness-slot item (`0x1e047664`, Modmee 0.31.20 `story_body.inc`) in `look` whenever
/// `live_slots` has a single valid fitness-slot piece that `look` would otherwise drop.
pub fn preserve_fitness_slot(live_slots: &[(u32, u32)], look: &mut Vec<u32>) -> Option<u32> {
    let mut found = None;
    for &(item, cat) in live_slots {
        if cat == fit::FITNESS_SLOT && item != 0 {
            if found.is_some() && found != Some(item) {
                return None; // ambiguous
            }
            found = Some(item);
        }
    }
    let shape = found?;
    if !look.contains(&shape) {
        // Strip any stale fitness-slot item already in `look` before pushing the live shape.
        look.retain(|it| !live_slots.iter().any(|&(li, cat)| li == *it && cat == fit::FITNESS_SLOT));
        look.push(shape);
        Some(shape)
    } else {
        None
    }
}

/// Headless / bodiless failsafe (Kerosene 0.12.0 `failsafe.cpp:72-99`): returns true when `slots` includes a head
/// slot (`heads`) and at least 4 worn pieces, preventing a broken headless/bodiless state from being saved as a valid
/// outfit or restore baseline.
pub fn has_valid_anatomy(slots: &[(u32, u32)]) -> bool {
    const HEAD_SLOTS: [u32; 3] = [0x378A_D10C, 0xC43C_D230, 0x6132_6BC9];
    slots.len() >= 4 && slots.iter().any(|&(item, cat)| item != 0 && HEAD_SLOTS.contains(&cat))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserve_fitness_slot_adds_missing_live_shape() {
        let live = [(0x1111_1111, 0xAAAA), (0x2222_2222, fit::FITNESS_SLOT)];
        let mut look = vec![0x1111_1111];
        assert_eq!(preserve_fitness_slot(&live, &mut look), Some(0x2222_2222));
        assert!(look.contains(&0x2222_2222));
        // Already present: no duplicate
        assert_eq!(preserve_fitness_slot(&live, &mut look), None);
        assert_eq!(look.len(), 2);
    }

    #[test]
    fn valid_anatomy_requires_head_and_four_pieces() {
        assert!(!has_valid_anatomy(&[(1, 0x378A_D10C), (2, 1), (3, 2)]));
        assert!(!has_valid_anatomy(&[(1, 1), (2, 2), (3, 3), (4, 4)]));
        assert!(has_valid_anatomy(&[(1, 0x378A_D10C), (2, 1), (3, 2), (4, 3)]));
    }
}
