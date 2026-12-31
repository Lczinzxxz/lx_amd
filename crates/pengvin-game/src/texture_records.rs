//! More room for the records the title's streaming keeps of its textures (`1.0.2.1`).
//!
//! The pool is made once, with 40,000 records of 16 bytes. A take that finds it empty is an `int3` (`+0x3e425da`), which
//! ends the title: a long session or a change of mission can get there. The storage, the bits in use, the free list and
//! the look-up table made right after it all go by the count the maker is given, so its one call asks for more. An index
//! has 16 bits, 0xfffe marks an empty pool and the table has 0x1000 entries more: twice the title's count would not fit.
//!
//! By way of KittenSX 0.0.12, from Jaxe (4e72fe89, after larp #1396 by gamingwithhomie), GPL-3.0-or-later. `PENGVIN_TITLE_GUARDS=0` leaves it out.

use std::sync::atomic::{AtomicUsize, Ordering};

const MADE: usize = 0x5dc_1061;
const MADE_CODE: [u8; 5] = [0xe8, 0x2a, 0x4a, 0xd9, 0xff];
const MAKER: usize = 0x5b5_5a90;
const RECORDS: u32 = 60_000;
const _: () = assert!(RECORDS + 0x1000 < 0xfffe);

static AS_IT_WAS: AtomicUsize = AtomicUsize::new(0);

type Maker = extern "win64" fn(usize, u32, u32);

extern "win64" fn made(pool: usize, asked: u32, size: u32) {
    // SAFETY: the function the title's call names, stored before the call was changed.
    let maker: Maker = unsafe { std::mem::transmute(AS_IT_WAS.load(Ordering::Acquire)) };
    let count = asked.max(RECORDS);
    maker(pool, count, size);
    tracing::info!(asked, count, "the title's pool of texture records is made");
}

/// # Safety
/// The image of `size` bytes at `base` stays mapped, and none of its code runs yet.
pub unsafe fn install(base: usize, size: usize) {
    if !crate::title_guards::wanted() || MAKER.max(MADE) + 16 > size {
        return;
    }
    AS_IT_WAS.store(base + MAKER, Ordering::Release);
    // SAFETY: the call's bytes are compared first; `made` has the maker's signature; no title code runs yet.
    if let Err(error) =
        unsafe { pengvin_loader::detour::call_site(base + MADE, &MADE_CODE, made as *const () as usize) }
    {
        tracing::warn!(?error, "the title's pool of texture records keeps its size");
    }
}
