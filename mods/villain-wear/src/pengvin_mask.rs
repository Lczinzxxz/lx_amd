//! What PengVIn is handed for one mask's colours. Uses nothing but `pengvin_mod`, so a PengVIn host test can run this
//! exact code against the table that host hands out.

/// Main, Accent and Trim through `tex_set_mask_colours_styled` (mod interface 1.1), the only mask call a shipped
/// PengVIn has. `zones` are Main, Accent, Trim, Nose Tip and Inner Ears; a call that sets Nose Tip or Inner Ears is
/// refused, never half applied.
pub(crate) fn set_mask(h: pengvin_mod::Host, name_hash: u64, zones: &[Option<[u8; 3]>], eye: Option<[u8; 3]>, style: u8) -> bool {
    if zones.iter().skip(3).any(Option::is_some) {
        return false;
    }
    let zone = |i: usize| zones.get(i).copied().flatten();
    h.gpu_ext().tex_set_mask_colours_styled(name_hash, [zone(0), zone(1), zone(2)], eye, style)
}

/// The mod-side binding of a mod interface 1.5 table, as PengVIn 0.3.0 hands out, and of tables claiming to be a little
/// larger: nothing past the 1.5 table is read or called, and the detour chain (1.6) refuses.
#[cfg(test)]
mod tests {
    use super::set_mask;
    use pengvin_mod::{gpu::GpuExtApi, Host, HostApi, ABI_VERSION};
    use std::mem::offset_of;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    type ThreeFn = unsafe extern "C" fn(usize, u64, u8, *const [[u8; 3]; 3], bool, *const [u8; 3], u8) -> bool;
    static SEEN: Mutex<Vec<[Option<[u8; 3]>; 3]>> = Mutex::new(Vec::new());
    static PAST_THE_TABLE: AtomicBool = AtomicBool::new(false);
    const PAGE: usize = 4096;
    /// The size of a mod interface 1.5 table.
    const TABLE: usize = offset_of!(HostApi, title_dir);

    unsafe extern "C" {
        fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
        fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
        fn munmap(addr: *mut u8, len: usize) -> i32;
    }

    unsafe extern "C" fn any() {}
    unsafe extern "C" fn past_the_table() -> bool {
        PAST_THE_TABLE.store(true, Ordering::SeqCst);
        true
    }
    unsafe extern "C" fn three(_: usize, _: u64, present: u8, rgb: *const [[u8; 3]; 3], _: bool, _: *const [u8; 3], _: u8) -> bool {
        let rgb = unsafe { rgb.read() };
        SEEN.lock().unwrap().push([0, 1, 2].map(|i| (present & 1 << i != 0).then_some(rgb[i])));
        true
    }

    /// A host table that says it is `size` bytes long, laid out in `words` (every function slot harmless, the mask call
    /// recording) and followed by `after` in the slot past mod interface 1.5.
    fn fill(words: &mut [u64], size: usize, after: Option<u64>) {
        let n = TABLE / 8;
        words[..n].fill(any as unsafe extern "C" fn() as usize as u64);
        words[0] = u64::from(ABI_VERSION) | (size as u64) << 32;
        let gpu = offset_of!(HostApi, gpu_ext);
        words[(gpu + offset_of!(GpuExtApi, tex_set_mask_colours_styled)) / 8] = three as ThreeFn as usize as u64;
        if let Some(after) = after {
            words[n] = after;
        }
    }

    fn masks_take_three_zones(h: Host) {
        let (main, accent, trim, nose, ears) = (Some([1, 1, 1]), Some([2, 2, 2]), Some([3, 3, 3]), Some([4, 4, 4]), Some([5, 5, 5]));
        SEEN.lock().unwrap().clear();
        assert!(set_mask(h, 7, &[main, accent, trim, None, None], None, 0));
        assert!(set_mask(h, 7, &[main, None, trim, None, None], None, 0));
        assert!(!set_mask(h, 7, &[main, accent, trim, nose, None], None, 0), "Nose Tip refused, not dropped");
        assert!(!set_mask(h, 7, &[main, None, None, None, ears], None, 0), "Inner Ears refused, not dropped");
        assert_eq!(*SEEN.lock().unwrap(), vec![[main, accent, trim], [main, None, trim]]);
    }

    #[test]
    fn masks_take_main_accent_and_trim_and_nothing_past_the_interface_1_5_table_is_read_or_called() {
        assert_eq!(TABLE, 1224, "the mod interface 1.5 table");
        let n = TABLE / 8;

        // a function in the slot past the table, whether the table says it is 1.5 or larger
        for size in [TABLE, TABLE + 8] {
            let mut words = vec![0u64; n + 1];
            fill(&mut words, size, Some(past_the_table as unsafe extern "C" fn() -> bool as usize as u64));
            let host = unsafe { Host::from_raw(words.as_ptr().cast()) }.expect("binds");
            masks_take_three_zones(host);
            let chain = &host.raw().detours;
            assert_ne!(unsafe { (chain.install)(chain.ctx, std::ptr::null(), &mut 0) }, pengvin_mod::detours::HOOK_OK);
        }
        assert!(!PAST_THE_TABLE.load(Ordering::SeqCst), "the slot past mod interface 1.5 was called");

        // a table that ends where a page nobody may read begins, while it says it is larger: reading past it faults
        let base = unsafe { mmap(std::ptr::null_mut(), 2 * PAGE, 3, 0x22, -1, 0) };
        assert!(!base.is_null() && base as isize != -1);
        assert_eq!(unsafe { mprotect(base.add(PAGE), PAGE, 0) }, 0);
        let table = unsafe { base.add(PAGE - TABLE) };
        let words = unsafe { std::slice::from_raw_parts_mut(table.cast::<u64>(), n) };
        fill(words, TABLE + 8, None);
        masks_take_three_zones(unsafe { Host::from_raw(table.cast()) }.expect("binds"));
        assert_eq!(unsafe { munmap(base, 2 * PAGE) }, 0);
    }
}
