use larp_pe::SectionInfo;

const EXECUTE: u32 = 0x2000_0000;
const WRITE: u32 = 0x8000_0000;

// Player vehicle setter identified by ProjectLeonida/mandy (GPL-3.0-or-later).
// Its RIP-relative LEA references the player's current vehicle.
const PREFIX: &[u8] = &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x38, 0x48, 0x89, 0xCE, 0x48, 0x8D, 0x0D];
const TRAILING: &[(usize, &[u8])] = &[
    (16, &[0x48, 0x89, 0xF2, 0xE8]),
    (24, &[0x48, 0x85, 0xF6, 0x0F, 0x84]),
    (33, &[0x48, 0x89, 0xF1, 0xE8]),
    (41, &[0x84, 0xC0, 0x0F, 0x85]),
];

fn vehicle_reference_rva(file: &[u8], sections: &[SectionInfo]) -> Option<usize> {
    let mut unique = None;
    for section in sections.iter().filter(|s| s.characteristics & EXECUTE != 0) {
        let start = section.file_offset as usize;
        let end = start.checked_add(section.file_size as usize)?;
        let code = file.get(start..end)?;
        for offset in memchr::memmem::find_iter(code, PREFIX) {
            let Some(instructions) = code.get(offset..offset + 45) else { continue };
            if !TRAILING.iter().all(|(at, bytes)| instructions[*at..*at + bytes.len()] == **bytes) {
                continue;
            }
            let displacement = i32::from_le_bytes(instructions[12..16].try_into().ok()?);
            let instruction_end = (section.rva as usize).checked_add(offset)?.checked_add(16)?;
            let Some(target) = instruction_end.checked_add_signed(displacement as isize) else { continue };
            let writable = sections.iter().any(|s| {
                let start = s.rva as usize;
                let end = start.saturating_add(s.virtual_size.max(s.file_size) as usize);
                s.characteristics & (EXECUTE | WRITE) == WRITE
                    && start <= target
                    && target.checked_add(8).is_some_and(|target_end| target_end <= end)
            });
            if target % 8 == 0 && writable && unique.replace(target).is_some() {
                return None;
            }
        }
    }
    unique
}

#[cfg(windows)]
pub(super) fn configure(image_base: usize, file: &[u8], sections: &[SectionInfo]) {
    use larp_hle::modules::gameinput;
    if !gameinput::keyboard_mouse_enabled() {
        return;
    }
    if let Some(address) = vehicle_reference_rva(file, sections).and_then(|rva| image_base.checked_add(rva)) {
        gameinput::use_title_vehicle_reference(address);
        tracing::info!("keyboard vehicle reference found");
    } else {
        tracing::info!("keyboard vehicle reference unavailable; F selects the fallback map");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_match(file: &mut [u8], offset: usize, target: i32) {
        let site = &mut file[offset..offset + 45];
        site[..PREFIX.len()].copy_from_slice(PREFIX);
        for &(at, bytes) in TRAILING {
            site[at..at + bytes.len()].copy_from_slice(bytes);
        }
        site[12..16].copy_from_slice(&(target - 0x1000 - offset as i32 - 16).to_le_bytes());
    }

    #[test]
    fn locates_only_a_unique_aligned_reference_in_game_data() {
        let mut sections = [
            SectionInfo { name: ".text".into(), rva: 0x1000, virtual_size: 128, file_offset: 0, file_size: 128, characteristics: EXECUTE },
            SectionInfo { name: ".data".into(), rva: 0x2000, virtual_size: 64, file_offset: 128, file_size: 0, characteristics: WRITE },
        ];
        let mut file = [0; 128];
        put_match(&mut file, 0, 0x2008);
        assert_eq!(vehicle_reference_rva(&file, &sections), Some(0x2008));
        sections[1].characteristics = 0;
        assert_eq!(vehicle_reference_rva(&file, &sections), None);
        sections[1].characteristics = WRITE;
        put_match(&mut file, 64, 0x2010);
        assert_eq!(vehicle_reference_rva(&file, &sections), None);
    }
}
