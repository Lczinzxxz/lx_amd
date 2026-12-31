//! Story-body repair, live part (rules and tables: `story_body_logic.rs`). When the title equips a hollow story body on
//! the played lead or on the partner, or either is left with a torso and no legs (or the other way round), the absent
//! anatomy is put back on that exact actor through the whole-outfit request the look machines use, once its files are
//! in; the worn pieces keep their variants and order, and no stored wardrobe, selection or visibility flag is read or
//! written. Once per episode per actor. Render config `story_body_repair` (on).
//!
//! Port of Modmee 0.41.1 `bed_body.inc` / `story_body.inc` (GPL-3.0-or-later). Script thread, both platforms (the
//! natives are VISE's, as appearance.rs / coll_dress.rs).

use crate::appearance::CollStart;
use crate::preview_copy::{now_ms, partner_handle, player, H};
use crate::probe_logic as pl;
use crate::story_body_logic as sl;
use crate::vise_link::invoke;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::Mutex;

const REQUEST_OUTFIT_COLLECTION: u64 = 0xF3C8_7E2F_9F2F_F6B1;
const RELEASE_OUTFIT_COLLECTION: u64 = 0x8D7F_C247_5110_7432;
const COPY_PED_OUTFIT_TO_COLLECTION: u64 = 0xB50C_7619_AE6B_8700;
/// A look at each actor this often.
const EVERY_MS: u64 = 1_500;

static ON: AtomicBool = AtomicBool::new(true);
/// True while a hollow-body repair collection is being applied on the player so dress_gate leaves it untouched.
static APPLYING: AtomicBool = AtomicBool::new(false);

pub(crate) fn busy() -> bool {
    APPLYING.load(Acquire)
}
struct St {
    next: u64,
    episode: [sl::Episode; 2],
    /// A repair went on: the next look at that actor is its read-back.
    settling: [bool; 2],
    /// The last whole body seen on that actor, for a half that goes missing later.
    whole: [Vec<u32>; 2],
    /// The broken body of the last look at that actor (`sl::row_hash` of what is on), 0 when it was whole.
    seen: [u64; 2],
    loading: Option<Loading>,
}

/// A repair whose files are asked for: a piece put on without them is left off by the title, and it does not say so.
struct Loading {
    h: H,
    slot: usize,
    coll: u32,
    key: (u64, u64),
    since: u64,
    /// The pieces worn when it was asked for (`sl::row_hash`): anything else worn by then, and it is dropped.
    worn: u64,
}
static ST: Mutex<Option<St>> = Mutex::new(None);

/// Start-up, with the render config's text.
pub fn configure(cfg: &str) {
    let on = sl::repair_enabled(cfg);
    ON.store(on, Release);
    crate::log(if on { "story body: repair on (story_body_repair = off to disable)" } else { "story body: repair off (story_body_repair = off)" });
}

/// Save-load teardown: resets per-episode state and poll timer.
pub fn on_save_load() {
    if let Ok(mut g) = ST.lock() {
        if let Some(st) = g.as_mut() {
            st.next = 0;
            st.episode = Default::default();
            st.settling = [false; 2];
            st.whole = Default::default();
            st.seen = [0; 2];
            st.loading = None; // the title drops its collections with the save
        }
    }
}

fn release(c: u32) {
    if pl::coll_valid(c) {
        let _ = invoke(RELEASE_OUTFIT_COLLECTION, &[u64::from(c)]);
    }
}

/// The actor's worn (item, variant) pairs.
fn read(h: H) -> Option<Vec<(u32, u32)>> {
    let c = invoke(REQUEST_OUTFIT_COLLECTION, &[]).map(|r| r[0] as u32).filter(|c| pl::coll_valid(*c))?;
    let ok = invoke(COPY_PED_OUTFIT_TO_COLLECTION, &[h.0, h.1, u64::from(c)]).is_some_and(|r| (r[0] & 1) != 0);
    let pairs = if ok { crate::coll_dress::coll_items(c) } else { None };
    release(c);
    pairs.filter(|p| !p.is_empty())
}

/// The (item, slot) list of what the actor wears, from memory.
fn worn_slots(h: H) -> Vec<(u32, u32)> {
    let base = crate::preview_copy::base();
    let ped = crate::preview_copy::ped_ptr(base, h, 0);
    if ped == 0 {
        return Vec::new();
    }
    let m = &crate::live::ProcMem;
    pl::read_ped(m, base, ped).meta.and_then(|meta| pl::read_worn(m, meta).ok()).map(|(w, _)| w.iter().map(|w| (w.item, w.cat)).collect()).unwrap_or_default()
}

/// What the actor lacks of a body: all of it, by the outfit read (`sl::missing_anatomy`), or the torso or legs alone, by
/// what is on them now. The outfit read can still list a piece the title left off.
fn missing(row: &[(u32, u32)], slots: &[(u32, u32)], whole: &[u32]) -> Vec<(u32, u32)> {
    if let Some(who) = sl::who_of(row) {
        return sl::missing_anatomy(who, row);
    }
    if row.is_empty() {
        return Vec::new();
    }
    let on: Vec<u32> = slots.iter().map(|s| s.0).collect();
    let slot = |i: u32| slots.iter().find(|s| s.0 == i).map(|s| s.1).or_else(|| pl::known_slot(i));
    let asked: Vec<u32> = row.iter().map(|p| p.0).collect();
    let half = other_half(&on, &slot, &[&asked, whole]);
    half.map(|i| row.iter().copied().find(|p| p.0 == i).unwrap_or((i, sl::BASE))).into_iter().collect()
}

/// `sl::missing_half` with the looks read this session behind `looks`.
pub(crate) fn other_half(items: &[u32], slot: &dyn Fn(u32) -> Option<u32>, looks: &[&[u32]]) -> Option<u32> {
    sl::missing_half(items, slot, looks).or_else(|| {
        // whose half it is, from the outfits read before
        let have = sl::lone_half(items, slot)?;
        let known = crate::pswap::wears::looks_with(have)?;
        sl::missing_half(items, slot, &known.iter().map(Vec::as_slice).collect::<Vec<_>>())
    })
}

fn check(h: H, slot: usize, st: &mut St) {
    let slots = worn_slots(h);
    let row = read(h).unwrap_or_default();
    let add = missing(&row, &slots, &st.whole[slot]);
    let broken = (!add.is_empty()).then_some(row.as_slice());
    if broken.is_none() && sl::is_whole(&slots) {
        st.whole[slot] = slots.iter().map(|s| s.0).collect();
    }
    // seen twice: the first look can fall between two outfits
    let seen = broken.map_or(0, |_| sl::row_hash(&slots));
    if std::mem::replace(&mut st.seen[slot], seen) != seen {
        return;
    }
    if std::mem::take(&mut st.settling[slot]) {
        st.episode[slot].read_back(broken);
    }
    if !st.episode[slot].should_repair(broken, now_ms()) {
        return;
    }
    crate::log(&sl::log_line(if slot == 0 { "player" } else { "partner" }, row.len(), &add));
    let mut all = row.clone();
    all.extend(add.iter().filter(|p| !row.contains(p)));
    if slot == 0 {
        APPLYING.store(true, Release);
    }
    let res = crate::appearance::coll_begin(h, &all);
    if slot == 0 {
        APPLYING.store(false, Release);
    }
    match res {
        Ok(CollStart::Wait { coll, key }) => st.loading = Some(Loading { h, slot, coll, key, since: now_ms(), worn: sl::row_hash(&slots) }),
        Ok(CollStart::Done(ok)) => {
            crate::log(&format!("story body: put on without waiting for files, applied={ok}"));
            st.settling[slot] = true;
        }
        Err(why) => crate::log(&format!("story body: not put on: {why}")),
    }
}

/// The repair under way: put on once its files are in, dropped when the actor was dressed otherwise meanwhile.
fn load_tick(st: &mut St, now: u64, free: bool) {
    let Some(l) = st.loading.take() else { return };
    if !free || !crate::preview_copy::exists(l.h) || sl::row_hash(&worn_slots(l.h)) != l.worn {
        crate::appearance::coll_release(l.coll);
        crate::log("story body: dropped, the clothes changed while its files loaded");
        return;
    }
    if l.slot == 0 {
        APPLYING.store(true, Release);
    }
    let polled = crate::appearance::coll_poll(l.h, l.coll, l.key, l.since, now);
    if l.slot == 0 {
        APPLYING.store(false, Release);
    }
    match polled {
        None => st.loading = Some(l),
        Some(r) => {
            crate::log(&format!("story body: files in after {} ms, {}", now.saturating_sub(l.since), r.err().unwrap_or_else(|| "put on".into())));
            st.settling[l.slot] = true;
            st.next = now + EVERY_MS;
        }
    }
}

/// Script thread, every tick.
pub fn tick() {
    if !ON.load(Acquire) || !crate::vise_link::attached() {
        return;
    }
    let now = now_ms();
    let Ok(mut g) = ST.try_lock() else { return };
    let st = g.get_or_insert_with(|| St { next: 0, episode: Default::default(), settling: [false; 2], whole: Default::default(), seen: [0; 2], loading: None });
    if now < st.next && st.loading.is_none() {
        return;
    }
    let me = player();
    // not while the title or the menu owns the player (pause, cutscene, a menu wear in flight)
    let free = me.is_some_and(|me| crate::player_wear::blocked(me).is_none()) && !crate::player_wear::busy() && !crate::preview_copy::WANT.load(Relaxed);
    if st.loading.is_some() {
        return load_tick(st, now, free);
    }
    st.next = now + EVERY_MS;
    let Some(me) = me.filter(|_| free) else { return };
    check(me, 0, st);
    if st.loading.is_some() {
        return;
    }
    if let Some(p) = partner_handle().filter(|&p| crate::preview_copy::exists(p)) {
        check(p, 1, st);
    } else {
        st.episode[1].should_repair(None, now_ms());
    }
}
