//! Experimental small sizes (`cac_body_pure::EXP_MIN_SIZE` up to `CC_MIN_SIZE`) only on a lead's copy in the menu,
//! and only while it is dressed.
//!
//! Where: a size below `CC_MIN_SIZE` shows only on the standing copy of a lead (`preview_copy::is_lead_copy`), a ped our
//! script created and dresses, deleted or parked hidden on close. The played character and people of the world stay
//! at the floor: their outfits also change through routines that never pass the title's dress routine (the removal
//! `RemoveMetaPedItem` 0x19E50C0, which jumps to 0x39989B0; the outfit collection apply 0x2772770; two more producers of
//! the dress queue, at 0xCFBD53 and 0x2798779), which any script may call on them, so no guard could run first there.
//!
//! The rule: the copy's live worn list, read back from the game, dresses it (`undress_logic::dressed`), and nothing
//! else can change what shows over that list (the NSFW add-on in play, add-on material overrides, Stay Undressed). The
//! setting alone never decides it.
//!
//! Event-driven, no timer:
//! - every dress of the watched copy calls `before_dress` before it changes anything: ours (`coll_dress`'s whole look,
//!   `live::LiveGame`'s pieces) and the title's own, through the dress hook (`pswap::wears`, at the entry of the dress
//!   routine every single-piece native and the game's own dressing go through). The generation moves, so
//!   `bp::SmallGate` waits for the worn list to settle dressed again, and a small size goes back to `CC_MIN_SIZE`, read
//!   back. A copy that cannot be put back is not dressed: ours return an error, the title's routine returns 0, its own
//!   refusal;
//! - the generation also moves whenever the watch moves to another ped (a new target, a parked copy opened again), so
//!   no gate decision outlives the watch it was made under; the watch ends only once the copy reads back at the floor
//!   (`unwatch_when_floored`), or when the copy is deleted (`forget`);
//! - `body_shape` writes a small size only through `write_small`, under the same lock as those dresses, and only when no
//!   dress came after its gate decided, so a dress can never fall between the decision and the write.
//!
//! Without the dress hook (Protagonist Swap's hooks not placed) the title's own dresses would not be seen first, so no
//! small size shows at all.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, MutexGuard};

use crate::probe_logic as pl;

/// The copy a size below the floor is wanted on (0: none), set by `body_shape` before its gate decides.
static WATCHED: AtomicUsize = AtomicUsize::new(0);
/// Bumped by every dress of the watched copy (`bp::SmallGate`'s `floor_gen`).
static FLOOR_GEN: AtomicU64 = AtomicU64::new(0);
/// Held by a dress's floor and by `body_shape`'s small write, so that neither lands inside the other.
static TURN: Mutex<()> = Mutex::new(());
/// The last worn lists judged: ((ped, signature, add-on present), dressed), at most two.
type Judged = ((usize, u64, bool), bool);
static LAST: Mutex<Vec<Judged>> = Mutex::new(Vec::new());
/// The last refusal said (one log line per reason change).
static SAID: AtomicU64 = AtomicU64::new(0);

const NOT_A_LEAD_COPY: &str = "only a lead's copy in the menu shows small sizes";

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// body_shape: the copy a size below the floor is wanted on, each tick before its gate decides. Watching another ped
/// moves the generation: a gate's decision about the ped watched before never carries over.
pub(crate) fn watch(ped: usize) {
    if WATCHED.swap(ped, AcqRel) != ped {
        FLOOR_GEN.fetch_add(1, AcqRel);
    }
}

/// body_shape, while no size below the floor is wanted (or no copy is shown): the watch ends once the watched copy
/// reads back at or above the floor. One that cannot be read stays watched: its dresses are refused.
pub(crate) fn unwatch_when_floored() {
    let ped = WATCHED.load(Acquire);
    if ped != 0 && crate::body_shape::below_floor(ped) == Some(false) && WATCHED.compare_exchange(ped, 0, AcqRel, Acquire).is_ok() {
        FLOOR_GEN.fetch_add(1, AcqRel);
    }
}

/// preview_copy: `ped` was deleted, the watch on it ends.
pub(crate) fn forget(ped: usize) {
    if ped != 0 && WATCHED.compare_exchange(ped, 0, AcqRel, Acquire).is_ok() {
        FLOOR_GEN.fetch_add(1, AcqRel);
    }
}

pub(crate) fn watched(ped: usize) -> bool {
    ped != 0 && WATCHED.load(Acquire) == ped
}

pub(crate) fn floor_gen() -> u64 {
    FLOOR_GEN.load(Acquire)
}

/// body_shape's write of a size below the floor to the watched copy: `write(true)` when no dress came since the gate
/// read `dresses`, `write(false)` (the caller writes the floor instead) when one did. Under the dresses' lock.
pub(crate) fn write_small<R>(dresses: u64, write: impl FnOnce(bool) -> R) -> R {
    let _turn = turn();
    write(FLOOR_GEN.load(Acquire) == dresses)
}

/// Settings: the Experimental sliders option, copied to `cac_body_pure` (true when it changed).
pub(crate) fn sync_setting() -> bool {
    let on = cac_core::menu_settings::snapshot().0.on(cac_core::menu_settings::EXPERIMENTAL_SLIDERS);
    cac_body_pure::set_experimental(on)
}

/// Whether the worn list can tell what shows: `Err` names what else can change it.
fn worn_list_decides() -> Result<(), &'static str> {
    if !cac_body_pure::experimental() {
        return Err("experimental sliders off");
    }
    if cac_core::addon::is_loaded() {
        return Err("the NSFW add-on is in play");
    }
    if crate::mat_override::has_neutralize_targets() {
        return Err("an add-on hides materials");
    }
    if !crate::pswap::INSTALLED.load(Acquire) {
        return Err("no dress hook to see the title's own dresses first");
    }
    if crate::undress::stay_on() {
        return Err("Stay Undressed is on");
    }
    Ok(())
}

/// Whether `ped`'s worn list alone decides what shows on it: `Err` names why not.
fn decides(ped: usize) -> Result<(), &'static str> {
    worn_list_decides()?;
    if !crate::preview_copy::is_lead_copy(ped) {
        return Err(NOT_A_LEAD_COPY);
    }
    Ok(())
}

/// The size row's line while a chosen small size shows at the floor on `ped`.
pub(crate) fn held_text(ped: usize) -> &'static str {
    match decides(ped) {
        Err("the NSFW add-on is in play") => "Shows at 0.80x while NSFW content is on",
        Err("an add-on hides materials") => "Shows at 0.80x while NSFWear is installed",
        Err("no dress hook to see the title's own dresses first") => "Shows at 0.80x without the built-in Protagonist Swap",
        Err("Stay Undressed is on") => "Shows at 0.80x while Stay Undressed is on",
        Err(NOT_A_LEAD_COPY) => "Shows at 0.80x on other people",
        _ => "Shows at 0.80x until fully dressed",
    }
}

/// The size row's line while a small size shows on the copy: the played character keeps the floor.
pub(crate) const PREVIEW_ONLY_TEXT: &str = "Below 0.80x shows only in this preview";

fn say_once(why: &'static str) {
    let h = why.as_ptr() as u64;
    if SAID.swap(h, Relaxed) != h {
        crate::log(&format!("size guard: small sizes held at the floor ({why})"));
    }
}

/// The live state of `ped`: its worn list read from the game now (a signature) and whether it dresses the ped.
/// `None`: it cannot be read, `ped` is not a lead's copy, or something besides the worn list decides what shows.
pub(crate) fn state(base: usize, ped: usize) -> Option<(u64, bool)> {
    if let Err(why) = decides(ped) {
        say_once(why);
        return None;
    }
    if base == 0 || ped < 0x10000 {
        return None;
    }
    let meta = pl::read_ped(&crate::live::ProcMem, base, ped).meta?;
    let items = pl::items_of(&pl::read_worn(&crate::live::ProcMem, meta).ok()?.0);
    let mut sig = 0xcbf2_9ce4_8422_2325u64;
    for &i in &items {
        sig = (sig ^ u64::from(i)).wrapping_mul(0x0100_0000_01b3);
    }
    // the categories are looked up again only when the worn list changed
    let key = (ped, sig, cac_core::addon::is_present());
    let cached = LAST.lock().ok().and_then(|l| l.iter().find(|(k, _)| *k == key).map(|(_, d)| *d));
    let covered = cached.unwrap_or_else(|| {
        let d = items_dress(&items);
        if let Ok(mut l) = LAST.lock() {
            l.retain(|(k, _)| k.0 != ped);
            l.truncate(1);
            l.push((key, d));
        }
        d
    });
    // a Wear in progress dresses piece by piece: never dressed until it is done
    let dressed = covered && !crate::player_wear::busy();
    Some((sig, dressed))
}

/// Any dress of `ped`, before it changes anything: on the watched copy the generation moves and a size below the floor
/// goes back to `CC_MIN_SIZE` now, read back (a whole look too: one apply can pass through an undressed state).
/// `Err`: the copy could not be read or put back, the dress must not go on.
pub(crate) fn before_dress(ped: usize) -> Result<(), &'static str> {
    if !watched(ped) {
        return Ok(());
    }
    let _turn = turn();
    FLOOR_GEN.fetch_add(1, AcqRel);
    crate::body_shape::floor_now(ped).map(|_| ()).map_err(|()| {
        crate::log(&format!("size guard: ped {ped:#x} could not be put back to the floor size; the dress is refused"));
        "the body size could not be set back first"
    })
}

/// The dress hook, at the entry of the title's own dress routine (any thread): true when the dress must be refused
/// (the watched copy could not be put back first).
pub(crate) fn before_title_dress(ped: usize) -> bool {
    watched(ped) && before_dress(ped).is_err()
}

/// The dress hook's whole decision (`pswap::wears::outfit_entered`, both backends; the refusing thunk of
/// `hook::hook_entry_chainable_refusing`): `regs.rax` 0 lets the routine, and any detour chained behind the hook, run;
/// 1 refuses the dress, the routine returns 0 without running. True when refused.
pub(crate) fn refuse_title_dress(regs: &mut crate::hook::Regs) -> bool {
    let refused = before_title_dress(regs.rcx as usize);
    regs.rax = u64::from(refused);
    refused
}

/// The pieces dress the body (`undress_logic::dressed`, by their catalog categories).
fn items_dress(items: &[u32]) -> bool {
    let cat = crate::catalog();
    let cats: Vec<Option<&str>> = items.iter().map(|&i| cat.and_then(|c| c.get(i)).map(|it| it.category.as_str())).collect();
    crate::undress_logic::dressed(&cats, &|c| cac_core::addon::is_addon_category(c))
}

/// Tests that watch a ped run one at a time: the watch and the generation are process-wide.
#[cfg(test)]
pub(crate) fn test_turn() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body_shape::FakePed;

    #[test]
    fn every_dress_of_the_copy_puts_the_floor_back_first_or_is_refused() {
        let _one = test_turn();
        let floor = cac_body_pure::CC_MIN_SIZE;
        let all = |p: &FakePed, v: f32| p.sizes().iter().all(|s| (s - v).abs() < 1e-5);
        // nothing watched: every dress goes ahead untouched, the gate sees no dress
        let other = FakePed::new(0.6);
        let before = floor_gen();
        assert_eq!(before_dress(other.ptr()), Ok(()));
        assert!(!before_title_dress(other.ptr()));
        assert!(all(&other, 0.6) && floor_gen() == before, "a ped we do not watch is not ours to touch");
        // the copy's whole look and single pieces (coll_dress, live::LiveGame): back at the floor before the dress
        let copy = FakePed::new(0.5);
        watch(copy.ptr());
        assert_eq!(before_dress(copy.ptr()), Ok(()));
        assert!(all(&copy, floor), "{:?}", copy.sizes());
        assert!(floor_gen() > before, "the gate waits for the worn list to settle again");
        // the title's own dress through the dress hook, a character swap included: same, and the dress goes on
        copy.write(0.55);
        assert!(!before_title_dress(copy.ptr()));
        assert!(all(&copy, floor));
        // at the floor already: nothing written, but the gate still sees the dress
        let at = floor_gen();
        assert!(!before_title_dress(copy.ptr()));
        assert!(floor_gen() > at && all(&copy, floor));
        // a copy that cannot be read or put back: ours return an error, the title's routine is refused (returns 0)
        watch(0x2_0000);
        assert!(before_dress(0x2_0000).is_err());
        assert!(before_title_dress(0x2_0000));
        // the tick's small write: only when no dress came after its gate decided, else the floor
        let copy = FakePed::new(1.0);
        watch(copy.ptr());
        let dresses = floor_gen();
        write_small(dresses, |ok| copy.write(if ok { 0.5 } else { floor }));
        assert!(all(&copy, 0.5));
        assert!(!before_title_dress(copy.ptr()));
        write_small(dresses, |ok| copy.write(if ok { 0.5 } else { floor }));
        assert!(all(&copy, floor), "a dress after the decision: the floor is written");
        // a dress on another thread waits for a small write in progress, then puts the floor back: never in between
        copy.write(1.0);
        let dresses = floor_gen();
        let (go, went) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                write_small(dresses, |ok| {
                    go.send(()).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    copy.write(if ok { 0.5 } else { floor });
                    ok
                })
            });
            went.recv().unwrap();
            assert!(!before_title_dress(copy.ptr()), "waits for the write in progress, then puts the floor back");
            assert!(writer.join().unwrap(), "the write began before the dress");
        });
        assert!(all(&copy, floor), "{:?}", copy.sizes());
        watch(0);
        // the setting alone never lets a small size show: with it off, nothing reads as decided by the worn list
        assert!(!cac_body_pure::experimental());
        assert_eq!(state(0x1_0000_0000, copy.ptr()), None);
        assert_eq!(held_text(copy.ptr()), "Shows at 0.80x until fully dressed");
    }
}
