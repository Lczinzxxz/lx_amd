//! Walking style on the played character (Body tab, "Walking style"). Config `walk_style = on|off` (default on) in
//! villain-wear-render.txt. Pure part and tests: `cac_body_pure::walk`.
//!
//! Ported from Modmee 0.41.1 walkstyle.inc (KLVS, Z-ROX), GPL-3.0-or-later; reimplemented from its documented game
//! facts. The style is one of the game's speed sets (CPedSpeedData), listed by name hash in the game's own table
//! (Modmee `RVA_TABLE` 0x07612C88, count u16 at 0x07612C90, 0x2B8 bytes an entry, the hash first). It is put on with
//! `_SET_PED_WALK_STYLE` 0x8FF7D24E3A0C8899 (Ped, u32) and taken off with `_CLEAR_PED_WALK_STYLE` 0xBA5FD42BD0178906
//! (Ped), both through VISE. Like Modmee, nothing is written to the title's memory: the table is only read, behind the
//! byte check of Modmee's `S_TABLE_READER`.
//!
//! The pick is saved per character model (`villain-wear-walk-<model>.txt`) by Wear and read again when the menu opens.
//! The played character takes it only while the character in the menu is the played one.

use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::Mutex;

use cac_body_pure::walk as wk;

pub static ENABLED: AtomicBool = AtomicBool::new(true);
static RELOAD: AtomicBool = AtomicBool::new(false);

const SET_PED_WALK_STYLE: u64 = 0x8FF7_D24E_3A0C_8899;
const CLEAR_PED_WALK_STYLE: u64 = 0xBA5F_D42B_D017_8906;
/// `SET_PED_DESIRED_MOVE_BLEND_RATIO` (Ped, float) and `_CLEAR_PED_DESIRED_MOVE_BLEND_RATIO` (Ped): VISE natives docs
/// (TASK, rva 0x044C3900 / 0x044BD390) and Modmee 0.41.1 animation_preview.inc:4. On the preview copy only.
const SET_MOVE_BLEND: u64 = 0x8E96_ED3A_E167_D537;
const CLEAR_MOVE_BLEND: u64 = 0xE0B3_2438_927A_18FF;
const RVA_TABLE: usize = 0x0761_2C88;
const RVA_TABLE_N: usize = 0x0761_2C90;
const TABLE_ENTRY: usize = 0x2B8;
const RVA_TABLE_READER: usize = 0x0540_7060;
const TABLE_READER_BYTES: [u8; 32] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xce, 0x48, 0x8d, 0x7c, 0x24, 0x24, 0x48, 0x89, 0xf9, 0x48, 0x89, 0xf2, 0xe8, 0x27, 0xa7, 0x49,
    0xfb, 0x8b, 0x07, 0x85, 0xc0, 0x74, 0x23, 0x0f,
];
/// The scripted style field, read straight from the ped as Modmee `field_of` does: component 0x2E of the ped, looked up
/// by the game's own routine (Modmee `S_STYLE_COMP`, rva 0x04DD79F0, (u32 [ped+0x9C]) -> component), +0x1610 holds what
/// `_SET_PED_WALK_STYLE` wrote (0 none). Modmee proved both from the bytes; the 32 bytes are checked before the first call.
const RVA_STYLE_COMP: usize = 0x04DD_79F0;
const STYLE_COMP_BYTES: [u8; 32] = [
    0x89, 0xc8, 0x25, 0x00, 0x00, 0x3e, 0x00, 0x3d, 0x00, 0x00, 0x06, 0x00, 0x75, 0x3a, 0x81, 0xe1, 0xff, 0xff, 0x01, 0x00, 0x0f, 0xaf, 0x0d, 0xc1,
    0x74, 0xde, 0x05, 0x48, 0x8b, 0x05, 0xc6, 0x74,
];
const PED_COMP_ID: usize = 0x9C;
const OFF_STYLE: usize = 0x1610;
const GET_ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C;
const IS_ENTITY_DEAD: u64 = 0x18AF_B445_82A4_E077;
/// A fight (Modmee 0.41.1 walkstyle.inc `fighting`, walk_style_fight=1, its default; GUESS T-WS6 there): while the
/// played character aims, shoots, melees or goes into cover the borrowed walk comes off, so the game's own combat
/// movement runs, and goes back on once none of these has been seen for `FIGHT_QUIET_MS` (Modmee: 0.85 s).
const FIGHT_STATES: [u64; 4] = [
    0x4A30_2195_3243_129D, // PED::_IS_PED_AIMING (Ped) -> bool, rva 0x04BCFC60
    0x32F8_0E5E_CB9E_97D7, // PED::IS_PED_SHOOTING, rva 0x04BD1930
    0xE152_AEA6_B1DF_64D3, // PED::IS_PED_IN_MELEE_COMBAT, rva 0x04BD0AF0
    0xC81A_652A_609A_243A, // PED::IS_PED_GOING_INTO_COVER, rva 0x04BD06E0
];
const FIGHT_QUIET_MS: u64 = 850;
const TABLE_EVERY_MS: u64 = 10_000;

struct St {
    checked: bool,
    off: bool,
    model: u64,
    next_at: u64,
    table_at: u64,
    /// The style field can be read (its routine's bytes checked): None not checked yet.
    comp_ok: Option<bool>,
    live: Live,
}

/// What is on the played body (Modmee `g_live`). Nothing is put on again unless one of the game's events happens.
#[derive(Default)]
struct Live {
    /// The body ours is on; another handle is a new body (model change, death, a switch).
    h: Option<crate::preview_copy::H>,
    /// Its CPed*, found once per body (0: not found; the field is then unreadable).
    ped: usize,
    /// Our style on it (0: none of ours).
    style: u32,
    /// The field before ours went on: the game's own, put back by Own. None: not readable.
    base: Option<u32>,
    /// A third style found in the field (a mission's or a scene's), left alone until the next event.
    left: u32,
    /// The pick last acted on.
    put: u32,
    seen: bool,
    open: bool,
    cut: bool,
    dead: bool,
    loading: bool,
    /// The borrowed walk is off for a fight until this time (0: no fight).
    fight_until: u64,
}

static ST: Mutex<Option<St>> = Mutex::new(None);

fn note(what: &str, detail: &str) {
    crate::log(&format!("walk style: {what} {detail}"));
}

fn disable(why: &str) {
    let mut g = wk::lock();
    g.enabled = false;
    g.ready = false;
    drop(g);
    note("disabled", why);
}

/// The game's walking styles, in its order (empty when the table cannot be read).
fn read_table(base: usize) -> Vec<u32> {
    let n = crate::mem::u16(base + RVA_TABLE_N).map_or(0, usize::from);
    let t = crate::preview_copy::rd(base + RVA_TABLE).unwrap_or(0);
    if t == 0 || n == 0 || n > 4096 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let Some(h) = crate::mem::u32(t + i * TABLE_ENTRY) else { break };
        if h != 0 {
            out.push(h);
        }
    }
    out
}

fn load(model: u64, styles: &[u32]) {
    let (mut pick, bad) = crate::beside(&wk::file_name(model))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .filter(|t| t.len() < 4096)
        .map_or((0, 0), |t| wk::from_text(&t));
    if pick != 0 && !styles.contains(&pick) {
        note("style not in the game's table, own walk kept", &format!("{pick:08x}"));
        pick = 0;
    }
    let mut g = wk::lock();
    g.pick = pick;
    g.rev += 1;
    g.loaded_rev = g.rev;
    drop(g);
    note("character", &format!("model={model:#x} pick={pick:08x} refused_lines={bad}"));
}

/// Menu opened: the pick is read again from the file, so a Just exit leaves nothing behind.
pub fn reload_on_open() {
    RELOAD.store(true, Relaxed);
}

/// Wear confirmed: the pick of the character in the menu is saved.
pub fn wear_save() {
    let model = ST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |s| s.model);
    if model == 0 {
        return;
    }
    let mut g = wk::lock();
    if g.rev == g.loaded_rev {
        return;
    }
    let text = wk::to_text(g.pick);
    g.loaded_rev = g.rev;
    drop(g);
    if let Some(p) = crate::beside(&wk::file_name(model)) {
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &p).is_ok() {
            note("saved", &format!("model={model:#x}"));
        }
    }
}

/// The gait lock of the preview copy: (copy handle, gait) last written.
static GAIT: Mutex<Option<((u64, u64), u8)>> = Mutex::new(None);

/// Port of Modmee 0.41.1 animation_preview.inc (locked move blend, KLVS and Z-ROX): the preview copy, never the played
/// character, is held at walk, run or sprint while the menu shows it; Own clears the lock. Script thread, every tick.
fn gait_tick() {
    let gait = wk::lock().gait;
    let copy = match crate::preview_copy::COPY_PED.load(Acquire) {
        0 => None,
        p => crate::preview_copy::active_copy(p),
    };
    let Ok(mut last) = GAIT.try_lock() else { return };
    match (copy, wk::gait_blend(gait)) {
        (Some(h), Some(v)) => {
            // written every tick: the game drops a desired blend when the ped's task changes
            if crate::vise_link::invoke(SET_MOVE_BLEND, &[h.0, h.1, u64::from(v.to_bits())]).is_some() && *last != Some((h, gait)) {
                *last = Some((h, gait));
                note("gait", &format!("{} on the preview", wk::gait_label(gait)));
            }
        }
        (c, _) => {
            if let Some((h, _)) = last.take() {
                if c == Some(h) || crate::preview_copy::exists(h) {
                    crate::vise_link::invoke(CLEAR_MOVE_BLEND, &[h.0, h.1]);
                }
            }
        }
    }
}

/// On the game's script thread, through VISE, every script tick.
#[derive(Debug, PartialEq, Eq)]
enum Fight {
    /// No fight, none before.
    None,
    /// A fight begins: the walk comes off, off until the time.
    Begins(u64),
    /// Still fighting, or quiet for less than `FIGHT_QUIET_MS`: off until the time.
    Goes(u64),
    /// Quiet long enough: the walk goes back on.
    Ended,
}

/// The fight pause, pure: `until` is the end of the current pause (0: none), `fighting` this tick's state.
fn fight_step(until: u64, fighting: bool, now: u64) -> Fight {
    match (until, fighting) {
        (0, false) => Fight::None,
        (0, true) => Fight::Begins(now + FIGHT_QUIET_MS),
        (_, true) => Fight::Goes(now + FIGHT_QUIET_MS),
        (u, false) if now < u => Fight::Goes(u),
        _ => Fight::Ended,
    }
}

/// Save-load teardown: forgets per-ped live state without calling natives on stale handles.
pub fn on_save_load() {
    if let Ok(mut guard) = ST.lock() {
        if let Some(st) = guard.as_mut() {
            st.live = Live::default();
            st.next_at = 0;
        }
    }
    if let Ok(mut g) = GAIT.lock() {
        *g = None;
    }
}

pub fn tick() {
    if !ENABLED.load(Relaxed) {
        return;
    }
    gait_tick();
    let base = crate::preview_copy::base();
    if base == 0 {
        return;
    }
    let Ok(mut guard) = ST.try_lock() else { return };
    let st = guard.get_or_insert(St { checked: false, off: false, model: 0, next_at: 0, table_at: 0, comp_ok: None, live: Live::default() });
    if st.off {
        return;
    }
    if !st.checked {
        st.checked = true;
        let mut b = [0u8; 32];
        if !(crate::mem::bytes(base + RVA_TABLE_READER, &mut b) && b == TABLE_READER_BYTES) {
            st.off = true;
            disable("the speed-data table is not what this build expects (byte check failed; Modmee loaded too?)");
            return;
        }
        wk::lock().enabled = true;
    }
    let now = crate::preview_copy::now_ms();
    if now < st.next_at {
        return;
    }
    st.next_at = now + 250;
    let mut model = crate::coll_dress::PLAYER_MODEL.load(Relaxed);
    if model == 0 {
        if let Some(h) = crate::preview_copy::player() {
            if let Some(r) = crate::vise_link::invoke(GET_ENTITY_MODEL, &[h.0, h.1]) {
                model = r[0];
            }
        }
    }
    if now >= st.table_at {
        let t = read_table(base);
        // a table not readable yet is asked again soon
        st.table_at = now + if t.is_empty() { 1000 } else { TABLE_EVERY_MS };
        let mut g = wk::lock();
        if g.styles != t {
            note("table", &format!("{} walking styles", t.len()));
            g.styles = t;
        }
    }
    let styles = wk::lock().styles.clone();
    if model == 0 || styles.is_empty() {
        wk::lock().ready = false;
        return;
    }
    if model != st.model || RELOAD.swap(false, Relaxed) {
        st.model = model;
        load(model, &styles);
    }
    let pick = {
        let mut g = wk::lock();
        g.ready = true;
        g.pick
    };
    if crate::preview_copy::COPY_PED.load(Acquire) != 0
        && crate::preview_copy::BASE_SRC.load(Acquire) != crate::preview_copy::BASE_PLAYER
    {
        return;
    }
    let open = crate::preview_copy::WANT.load(Relaxed);
    let cut = crate::script_host::cutscene_playing();
    let lv = &mut st.live;
    // own walk and nothing of ours on: no native at all (Modmee tick)
    if lv.style == 0 && pick == 0 && lv.fight_until == 0 {
        (lv.put, lv.open, lv.cut) = (pick, open, cut);
        return;
    }
    // a load, a loading screen or a black screen (Modmee `in_load`, the same three checks): nothing is touched, and
    // its end is an event
    if crate::body_shape::blocked(base) {
        lv.loading = true;
        return;
    }
    let Some(h) = crate::preview_copy::player() else { return };
    let mut why = None;
    if lv.h != Some(h) {
        why = Some(if lv.seen { "a new body: model change, death or a switch" } else { "the game started" });
        *lv = Live { put: lv.put, seen: true, h: Some(h), ..Live::default() };
    } else if lv.loading {
        why = Some("a load or black screen ended");
    } else if pick != lv.put {
        why = Some(if pick != 0 { "picked" } else { "own walk picked" });
    }
    if why.is_none() && lv.open && !open {
        why = Some("the menu closed");
    }
    if why.is_none() && lv.cut && !cut {
        why = Some("a cutscene ended");
    }
    let yes = |n: u64| crate::vise_link::invoke(n, &[h.0, h.1]).is_some_and(|r| (r[0] & 1) != 0);
    let dead = yes(IS_ENTITY_DEAD);
    if why.is_none() && lv.dead && !dead {
        why = Some("alive again");
    }
    (lv.open, lv.cut, lv.dead, lv.loading) = (open, cut, dead, false);
    // a fight: the game's own walk while it lasts (only with a pick, the menu closed)
    let fighting = pick != 0 && !open && !cut && !dead && FIGHT_STATES.iter().any(|&n| yes(n));
    match fight_step(lv.fight_until, fighting, now) {
        Fight::Begins(until) => {
            lv.fight_until = until;
            lv.put = pick;
            style_off(st, base, h, model, "a fight began");
            return;
        }
        Fight::Goes(until) => {
            lv.fight_until = until;
            lv.put = pick;
            return;
        }
        Fight::Ended => {
            lv.fight_until = 0;
            why = why.or(Some("the fight ended"));
        }
        Fight::None => {}
    }
    let Some(why) = why else { return };
    let changed = pick != st.live.put;
    st.live.put = pick;
    if pick == 0 {
        style_off(st, base, h, model, why);
    } else {
        put_on(st, base, h, model, pick, why, changed);
    }
}

/// The scripted style on the played body now (Modmee `field_of`), None when it cannot be read.
fn field_of(st: &mut St, base: usize, h: crate::preview_copy::H, model: u64) -> Option<u32> {
    let ok = *st.comp_ok.get_or_insert_with(|| {
        let mut b = [0u8; 32];
        let ok = crate::mem::bytes(base + RVA_STYLE_COMP, &mut b) && b == STYLE_COMP_BYTES;
        if !ok {
            note("field", "the style routine is not what this build expects: the walk goes on without reading it back");
        }
        ok
    });
    if !ok {
        return None;
    }
    if st.live.ped == 0 {
        st.live.ped = crate::preview_copy::ped_ptr(base, h, model);
    }
    let id = crate::mem::u32(st.live.ped.checked_add(PED_COMP_ID)?)?;
    // SAFETY: the game's component look-up (32 bytes checked above), a pure read of its tables; guarded.
    let comp: extern "win64" fn(u32) -> usize = unsafe { std::mem::transmute(base + RVA_STYLE_COMP) };
    let c = crate::guard::guarded(|| comp(id)).ok().filter(|c| *c >= 0x1_0000)?;
    crate::mem::u32(c + OFF_STYLE)
}

/// What taking ours off does (Modmee `style_off`): the field still ours (or unreadable) gets the game's own back, or is
/// cleared when it had none; a field something else wrote since is left as it is.
#[derive(Debug, PartialEq, Eq)]
enum Off {
    Restore(u32),
    Clear,
    Gone,
}

fn off_plan(field: Option<u32>, ours: u32, base: Option<u32>) -> Off {
    match field {
        Some(f) if f != ours => Off::Gone,
        _ => match base {
            Some(b) if b != 0 => Off::Restore(b),
            _ => Off::Clear,
        },
    }
}

/// Whether ours goes on (Modmee `put_on`): a third style in the field (a mission's or a scene's) is left alone, except
/// for the owner's own pick (`force`).
fn put_plan(field: Option<u32>, ours: u32, base: Option<u32>, want: u32, force: bool) -> bool {
    match field {
        Some(f) if !force && f != 0 && f != ours && f != want && Some(f) != base => false,
        _ => true,
    }
}

fn style_off(st: &mut St, base: usize, h: crate::preview_copy::H, model: u64, why: &str) {
    if st.live.style == 0 {
        return;
    }
    let f = field_of(st, base, h, model);
    match off_plan(f, st.live.style, st.live.base) {
        Off::Restore(b) => {
            crate::vise_link::invoke(SET_PED_WALK_STYLE, &[h.0, h.1, u64::from(b)]);
            note("off", &format!("{why}: the game's own {b:08x} back"));
        }
        Off::Clear => {
            crate::vise_link::invoke(CLEAR_PED_WALK_STYLE, &[h.0, h.1]);
            note("off", &format!("{why}: own walk"));
        }
        Off::Gone => note("off", &format!("{why}: ours is not on any more (field {:08x}), nothing taken off", f.unwrap_or(0))),
    }
    st.live.style = 0;
}

fn put_on(st: &mut St, base: usize, h: crate::preview_copy::H, model: u64, want: u32, why: &str, force: bool) {
    let f = field_of(st, base, h, model);
    if st.live.style == 0 {
        st.live.base = f;
    }
    if !put_plan(f, st.live.style, st.live.base, want, force) {
        let f = f.unwrap_or(0);
        if st.live.left != f {
            note("left alone", &format!("another walking style is on ({f:08x}, a mission's or a scene's); {want:08x} goes back on at the next change ({why})"));
        }
        st.live.left = f;
        return;
    }
    if crate::vise_link::invoke(SET_PED_WALK_STYLE, &[h.0, h.1, u64::from(want)]).is_some() {
        st.live.style = want;
        st.live.left = 0;
        let back = field_of(st, base, h, model);
        note("on", &format!("{want:08x} ({why}; field reads {})", back.map_or("not readable".into(), |v| format!("{v:08x}"))));
    } else {
        note("on", &format!("{want:08x} ({why}; invoke failed)"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_walk_comes_off_for_a_fight_and_back_after_a_quiet_spell() {
        assert_eq!(fight_step(0, false, 1000), Fight::None);
        assert_eq!(fight_step(0, true, 1000), Fight::Begins(1000 + FIGHT_QUIET_MS));
        assert_eq!(fight_step(1850, true, 1250), Fight::Goes(1250 + FIGHT_QUIET_MS), "each fighting tick pushes the end");
        assert_eq!(fight_step(2100, false, 1500), Fight::Goes(2100), "a quiet tick inside the spell keeps it off");
        assert_eq!(fight_step(2100, false, 2100), Fight::Ended);
        assert_eq!(fight_step(2100, false, 9000), Fight::Ended);
    }

    #[test]
    fn ours_goes_on_unless_a_third_style_is_there_and_the_owner_did_not_pick() {
        let (ours, base, want) = (0x1111, Some(0x2222), 0x3333);
        assert!(put_plan(None, ours, base, want, false), "unreadable: on");
        assert!(put_plan(Some(0), 0, Some(0), want, false), "empty field: on");
        assert!(put_plan(Some(ours), ours, base, want, false) && put_plan(Some(0x2222), ours, base, want, false) && put_plan(Some(want), ours, base, want, false));
        assert!(!put_plan(Some(0x9999), ours, base, want, false), "a mission's style is left alone at an event");
        assert!(put_plan(Some(0x9999), ours, base, want, true), "the owner's pick goes on over it");
    }

    #[test]
    fn taking_ours_off_puts_the_games_own_back_and_never_touches_anothers() {
        assert_eq!(off_plan(Some(0x1111), 0x1111, Some(0x2222)), Off::Restore(0x2222));
        assert_eq!(off_plan(Some(0x1111), 0x1111, Some(0)), Off::Clear);
        assert_eq!(off_plan(None, 0x1111, None), Off::Clear, "unreadable: cleared, as Modmee");
        assert_eq!(off_plan(Some(0x9999), 0x1111, Some(0x2222)), Off::Gone, "a mission's style stays");
    }
}
