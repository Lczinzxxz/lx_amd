//! Checks of a script handler's of the title first bytes before a hook is placed on it (`item_alias`): which instructions
//! can be moved whole, where the handler's negative-argument branch goes, and whether that block loads a native's hash.

/// Length of the whole, position-independent instructions at the start of a handler that cover at least 5 bytes (a
/// `jmp rel32`), or `None` if an instruction is not one this decoder knows. Known: `push r64` (50-57, 41 50-57),
/// `sub rsp, imm8/imm32` (48 83 EC ib, 48 81 EC id), `mov r64, r64` (48/49/4C/4D 89/8B with mod 11), `mov [rsp+d8],
/// r64` (48/4C 89 xx 24 d8 with mod 01 rm 100), `cmp dword [rcx+10h], 0` (83 79 10 00). The 1.0.2.1 handlers all
/// start with pushes and a sub (checked on disk). Anything relative (jcc, call, rip-relative lea) refuses.
pub fn prologue_len(code: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i < 5 {
        let b = code.get(i..)?;
        let n = match b {
            [0x50..=0x57, ..] => 1,
            [0x41, 0x50..=0x57, ..] => 2,
            [0x48, 0x83, 0xEC, _, ..] => 4,
            [0x48, 0x81, 0xEC, _, _, _, _, ..] => 7,
            [0x48 | 0x49 | 0x4C | 0x4D, 0x89 | 0x8B, m, ..] if m >> 6 == 3 => 3,
            [0x48 | 0x4C, 0x89, m, 0x24, _, ..] if m >> 6 == 1 && m & 7 == 4 => 5,
            [0x83, 0x79, 0x10, 0x00, ..] => 4,
            _ => return None,
        };
        i += n;
    }
    Some(i)
}

/// Address of the block a handler jumps to for `arg_count < 0` (VISE: `cmp dword [rcx+10h], 0` within the first 64
/// bytes, then `js rel8` / `js rel32` within 12 bytes). `code` = the handler's first bytes (80 are enough).
pub fn js_target(code: &[u8], entry: u64) -> Option<u64> {
    let lim = code.len().min(64);
    let cmp = (0..lim.saturating_sub(3)).find(|&i| code[i..i + 4] == [0x83, 0x79, 0x10, 0x00])? + 4;
    let jl = code.len().min(80);
    for i in cmp..(cmp + 12) {
        if i + 2 > jl {
            break;
        }
        if code[i] == 0x78 {
            return Some(entry.wrapping_add((i + 2) as u64).wrapping_add(code[i + 1] as i8 as i64 as u64));
        }
        if i + 6 <= jl && code[i] == 0x0F && code[i + 1] == 0x88 {
            let rel = i32::from_le_bytes([code[i + 2], code[i + 3], code[i + 4], code[i + 5]]);
            return Some(entry.wrapping_add((i + 6) as u64).wrapping_add(rel as i64 as u64));
        }
    }
    None
}

/// Whether the jump block (its first 24 bytes) loads `hash` with `mov r64, imm64` (48/49 B8..BF).
pub fn block_has_hash(block: &[u8], hash: u64) -> bool {
    block.windows(10).any(|w| (w[0] == 0x48 || w[0] == 0x49) && (0xB8..=0xBF).contains(&w[1]) && u64::from_le_bytes(w[2..10].try_into().unwrap()) == hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST_ANIM_DICT: [u8; 40] = [
        0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xce, 0x78, 0x27, 0x48, 0x8d, 0x3d, 0xea, 0xa6, 0x66, 0x06, 0x48, 0x89,
        0xf9, 0xe8, 0x42, 0xad, 0xb9, 0xfb, 0x48, 0x8b, 0x06, 0x8b, 0x08, 0xe8, 0x08, 0x20, 0x00, 0x00,
    ];
    const PLAY_ENTITY_SCRIPTED_ANIM: [u8; 24] = [
        0x56, 0x48, 0x83, 0xec, 0x40, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xce, 0x0f, 0x88, 0x98, 0x00, 0x00, 0x00, 0x48, 0x8d, 0x0d, 0x17, 0x2f, 0x61,
    ];
    const SET_CAM_PARAMS: [u8; 12] = [0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x78, 0x83, 0x79, 0x10, 0x00];
    const CREATE_ANIM_SCENE: [u8; 11] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40, 0x83, 0x79, 0x10, 0x00];

    #[test]
    fn prologues_of_real_handlers() {
        assert_eq!(prologue_len(&REQUEST_ANIM_DICT), Some(6));
        assert_eq!(prologue_len(&PLAY_ENTITY_SCRIPTED_ANIM), Some(5));
        assert_eq!(prologue_len(&SET_CAM_PARAMS), Some(8));
        assert_eq!(prologue_len(&CREATE_ANIM_SCENE), Some(7));
        assert_eq!(prologue_len(&[0x56, 0x57, 0x53, 0x78, 0x10]), None, "a js inside the first 5 bytes refuses");
        assert_eq!(prologue_len(&[0xE9, 0, 0, 0, 0]), None, "already a jump (another hook): refuses");
        assert_eq!(prologue_len(&[0x56, 0x57]), None, "too short");
        assert_eq!(prologue_len(&[0x48, 0x89, 0x5C, 0x24, 0x08, 0x57]), Some(5), "mov [rsp+8], rbx");
        assert_eq!(prologue_len(&[0x48, 0x8D, 0x05, 0, 0, 0, 0]), None, "rip-relative lea refuses");
    }

    #[test]
    fn stub_jump_and_hash() {
        // js rel8 0x27 at offset 13: target = entry + 15 + 0x27
        assert_eq!(js_target(&REQUEST_ANIM_DICT, 0x1000), Some(0x1000 + 15 + 0x27));
        // js rel32 0x98 at offset 12: target = entry + 18 + 0x98
        assert_eq!(js_target(&PLAY_ENTITY_SCRIPTED_ANIM, 0x1000), Some(0x1000 + 18 + 0x98));
        assert_eq!(js_target(&[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x90, 0x90], 0), None);
        let mut block = vec![0x48, 0x8b, 0x0d, 0, 0, 0, 0, 0x48, 0xb9];
        block.extend(0xCDE06B4B579D5D52u64.to_le_bytes());
        block.resize(24, 0xcc);
        assert!(block_has_hash(&block, 0xCDE06B4B579D5D52));
        assert!(!block_has_hash(&block, 0xCDE06B4B579D5D53));
    }
}
