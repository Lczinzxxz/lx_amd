use super::*;

/// What the menu asks of the takeover besides the hovered pick (`TAKEOVER_PICK`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeoverCmd {
    /// A / click / Enter: the previewed item stays; the copy's outfit with it becomes the base.
    Keep(u32),
    /// Held A / Shift+Enter: like Keep, and whatever it pushed off goes back on too.
    Combine(u32),
    /// Click / A on a worn piece: it comes off the base (undoable).
    Remove(u32),
    Undo,
    Redo,
    /// Back to the outfit the copy started with, whatever was kept since (undoable).
    Reset,
    /// The look was worn: what the copy wears now is where Reset goes back to (owner 12-17: Reset after Wear went
    /// back to the look from before the Wear).
    Worn,
    /// The card capture (findings/CI): the preview with this pick sequence comes off and nothing is shown instead (the
    /// copy goes back to its base outfit). Ignored when a newer pick was adopted. Sequence 0 (no pick yet) also ends
    /// the default cycle. Never touches the base, the undo history or a pending keep of another pick.
    ClearPick(u32),
    /// A None / Default card (Modmee ui2, cac_core::wardrobe_reset): the oldest change of `KIND_CHANGES` becomes one
    /// base change (its pieces off, its pieces on), undoable as one step like the menu's.
    KindChange,
    /// Re-dresses the current base/preview look with updated live colourways (even while inside the Zones panel).
    Refresh,
    /// A worn chip hovered (owner 12-13): the copy shows its base without this piece; None ends it. Never touches the
    /// base or the undo history; ignored while an item is previewed.
    PreviewOff(Option<u32>),
    /// The lead now plays another character (owner 12-13: Apply in the model menu showed only after leaving it): after
    /// a few ticks (Protagonist Swap dresses the player and the copy first) the stand-in is taken again from what it
    /// and the player wear, and this key's look book page (the old character's look) is dropped.
    Rebase,
    /// Saved Looks / Quick Outfit: replaces the base whole-outfit from the oldest entry of `APPLIED_LOOKS` (undoable).
    ApplyLook,
}

/// The None / Default changes waiting for the takeover: (items off, (item, variant) on), oldest first.
pub static KIND_CHANGES: std::sync::Mutex<Vec<(Vec<u32>, Vec<(u32, u32)>)>> = std::sync::Mutex::new(Vec::new());

/// A saved look waiting for the takeover: its items, their variants, and the pieces of the dressed model's own looks
/// (`outfits_logic::own_pieces`; the look's head and body go on only where they are among them).
pub type AppliedLook = (Vec<u32>, Vec<(u32, u32)>, Vec<u32>);

/// Saved looks waiting for the takeover (`TakeoverCmd::ApplyLook`), oldest first.
pub static APPLIED_LOOKS: std::sync::Mutex<Vec<AppliedLook>> = std::sync::Mutex::new(Vec::new());

/// Queues a saved look and its command (UI thread).
pub fn push_apply_look(items: Vec<u32>, vars: Vec<(u32, u32)>, own: Vec<u32>) {
    if let Ok(mut q) = APPLIED_LOOKS.lock() {
        if q.len() < 16 {
            q.push((items, vars, own));
            drop(q);
            push_takeover_cmd(TakeoverCmd::ApplyLook);
        }
    }
}

/// Queues a None / Default change and its command (UI thread).
pub fn push_kind_change(off: Vec<u32>, on: Vec<(u32, u32)>) {
    if let Ok(mut q) = KIND_CHANGES.lock() {
        if q.len() < 16 {
            q.push((off, on));
            drop(q);
            push_takeover_cmd(TakeoverCmd::KindChange);
        }
    }
}

/// The base after a None / Default change: `off` items leave, `on` items join (in their variants). Pure.
pub fn base_after_kind_change(base: &[u32], vars: &[(u32, u32)], off: &[u32], on: &[(u32, u32)]) -> (Vec<u32>, Vec<(u32, u32)>) {
    let mut b: Vec<u32> = base.iter().copied().filter(|x| !off.contains(x)).collect();
    let mut v: Vec<(u32, u32)> = vars.iter().copied().filter(|(i, _)| !off.contains(i) && !on.iter().any(|(j, _)| j == i)).collect();
    for &(i, var) in on {
        if !b.contains(&i) {
            b.push(i);
        }
        if var != 0 && var != DEFAULT_PACK {
            v.push((i, var));
        }
    }
    (b, v)
}

/// The fur list (villain-wear-furry.tsv, sorted), set once by the overlay: fur items are unisex (owner 12-11).
pub static FUR_ITEMS: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();

/// A fur pick the game's fit lookup refused on this body (owner 12-11: "Make the fur items unisex"): its twin of the
/// other rig when that one fits, else the pick itself (put on anyway; the game may still refuse it). None: not a fur
/// item (the misfit stands). Logged as `takeover_fur_crossfit`.
/// Items put on through a crossfit apply (not on the fur list, e.g. a twin): never dropped either.
pub(super) static CROSSFIT_ITEMS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// A fur item or one a crossfit apply put on: marked when not shown, never auto-dropped.
pub(super) fn is_fur_or_crossfit(item: u32) -> bool {
    FUR_ITEMS.get().is_some_and(|f| f.binary_search(&item).is_ok()) || CROSSFIT_ITEMS.lock().is_ok_and(|c| c.contains(&item))
}

pub(super) fn note_crossfit(item: u32) {
    if let Ok(mut c) = CROSSFIT_ITEMS.lock() {
        if !c.contains(&item) && c.len() < 256 {
            c.push(item);
        }
    }
}

/// The edited body as the byte the dropped / unshown lists key on: 0 unknown, 1 male, 2 female.
pub fn body_byte() -> u8 {
    match edited_body() {
        Some(cac_core::Gender::Male) => 1,
        Some(cac_core::Gender::Female) => 2,
        _ => 0,
    }
}

pub(super) static WEAR_REFUSED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// The takeover could not wear `item`: the menu reverts its WORN badge (`App::report_wear_refused`).
pub(super) fn note_wear_refused(item: u32) {
    let mut v = WEAR_REFUSED.lock().unwrap_or_else(|e| e.into_inner());
    if v.len() < 64 {
        v.push(item);
    }
}

/// A fur pick swapped for its twin made for the edited body's rig, before the fit check (owner 12-12).
pub(super) fn fur_rig(item: u32, log: &mut dyn FnMut(&str, &[(&str, String)])) -> u32 {
    let female = match edited_body() {
        Some(cac_core::Gender::Female) => true,
        Some(cac_core::Gender::Male) => false,
        _ => return item,
    };
    if !FUR_ITEMS.get().is_some_and(|f| f.binary_search(&item).is_ok()) {
        return item;
    }
    match cac_core::fur::rig_twin(item, female) {
        Some(t) => {
            log("takeover_fur_rig", &[("item", format!("{item:08x}")), ("use", format!("{t:08x}")), ("body", if female { "female" } else { "male" }.into())]);
            note_crossfit(t);
            t
        }
        None => item,
    }
}

/// A hairstyle made for the other body's head swapped for the same cut made for the edited body (Modmee 0.31.17 Mullet
/// fit, owner 12-13): only pairs checked in game (`cac_core::hairfit::CHECKED`). Logged as `takeover_hair_rig`.
pub(super) fn hair_rig(item: u32, log: &mut dyn FnMut(&str, &[(&str, String)])) -> u32 {
    let female = match edited_body() {
        Some(cac_core::Gender::Female) => true,
        Some(cac_core::Gender::Male) => false,
        _ => return item,
    };
    match cac_core::hairfit::rig_twin(item, female) {
        Some(t) => {
            log("takeover_hair_rig", &[("item", format!("{item:08x}")), ("use", format!("{t:08x}")), ("body", if female { "female" } else { "male" }.into())]);
            t
        }
        None => item,
    }
}

pub(super) fn fur_misfit(item: u32, mtype: u8, fit: &mut dyn FnMut(u8, u32) -> FitAnswer, log: &mut dyn FnMut(&str, &[(&str, String)])) -> Option<u32> {
    let is_fur = FUR_ITEMS.get().is_some_and(|f| f.binary_search(&item).is_ok());
    let twin_fits = if is_fur { cac_core::fur::twin(item).and_then(|t| fit(mtype, t).ok().flatten()) } else { None };
    match cac_core::fur::crossfit(item, is_fur, twin_fits) {
        cac_core::fur::CrossFit::Refuse => None,
        cac_core::fur::CrossFit::UseTwin(t) => {
            log("takeover_fur_crossfit", &[("item", format!("{item:08x}")), ("use", format!("{t:08x}")), ("why", "twin_fits".into())]);
            note_crossfit(t);
            Some(t)
        }
        cac_core::fur::CrossFit::Apply => {
            log("takeover_fur_crossfit", &[("item", format!("{item:08x}")), ("use", format!("{item:08x}")), ("why", "no_fitting_twin_applied_anyway".into())]);
            note_crossfit(item);
            Some(item)
        }
    }
}

/// Commands from the UI thread, drained by the game thread each scene tick (`try_lock`: never waits).
pub static TAKEOVER_CMDS: std::sync::Mutex<Vec<TakeoverCmd>> = std::sync::Mutex::new(Vec::new());

pub fn push_takeover_cmd(c: TakeoverCmd) {
    if let Ok(mut q) = TAKEOVER_CMDS.lock() {
        if q.len() < 64 {
            q.push(c);
        }
    }
}

/// The Villain Wear menu's pick for the takeover: (sequence << 32) | item id, 0 = none yet. Written by the UI thread
/// (hover or commit of a garment), read by the takeover on the game's frame thread; the latest pick wins.
pub static TAKEOVER_PICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The loaded protagonist's body for the menu's "Fits my body" filter: 0 unknown, 1 male (Jason), 2 female (Lucia).
/// Written by the scene watcher, read by the UI thread.
pub static PLAYER_BODY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The edited target's body for whole-body presets and the covering rule (owner 12-11): 0 = follow `PLAYER_BODY` (no
/// target chosen), 1 male, 2 female, 3 a person whose body is not known (no layer is added). Written by the UI thread.
pub static EDITED_BODY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The `EDITED_BODY` code for the overlay's target: a person's body (`npc_body`: `Some(None)` unknown = 3), else the
/// lead copy's own body (12-14 partner diagnostic: Jason's copy was edited as Lucia, 0 = follow the played body, so the
/// still pose, twin pieces and covering rule all took the female body), else 0 = follow `PLAYER_BODY`.
pub fn edited_body_code(npc_body: Option<Option<cac_core::Gender>>, lead_body: Option<cac_core::Gender>) -> u8 {
    use cac_core::Gender;
    match (npc_body, lead_body) {
        (Some(Some(Gender::Male)), _) => 1,
        (Some(Some(Gender::Female)), _) => 2,
        (Some(_), _) => 3,
        (None, Some(Gender::Male)) => 1,
        (None, Some(Gender::Female)) => 2,
        (None, _) => 0,
    }
}

/// The edited target's body (see `EDITED_BODY`).
pub fn edited_body() -> Option<cac_core::Gender> {
    let b = match EDITED_BODY.load(std::sync::atomic::Ordering::Relaxed) {
        0 => PLAYER_BODY.load(std::sync::atomic::Ordering::Relaxed),
        b => b,
    };
    match b {
        1 => Some(cac_core::Gender::Male),
        2 => Some(cac_core::Gender::Female),
        _ => None,
    }
}

/// The game's own fit answer for every catalog item on the loaded body: filled a slice per scene tick on the game's
/// frame thread (`step`), read by the UI thread (`refused`) so "Fits my body" hides what the game would refuse
/// (owner, 2026-12-10: makeup listed for Jason but every one refused). States: 0 not asked yet, 1 fits, 2 refused.
pub struct FitTable {
    items: Vec<u32>,
    state: Vec<std::sync::atomic::AtomicU8>,
    /// The body type the answers are for (`u16::MAX` = none yet).
    mtype: std::sync::atomic::AtomicU16,
    cursor: std::sync::atomic::AtomicUsize,
    /// Bumped whenever answers change, so the UI rebuilds its filter only then.
    version: std::sync::atomic::AtomicU32,
}

/// Lookups per scene tick (500 ms): the whole catalog (~11.7k) in about 15 s.
pub const FIT_PER_TICK: usize = 400;

pub static FIT_TABLE: std::sync::OnceLock<FitTable> = std::sync::OnceLock::new();

impl FitTable {
    pub fn new(mut items: Vec<u32>) -> FitTable {
        use std::sync::atomic::*;
        items.sort_unstable();
        items.dedup();
        let state = items.iter().map(|_| AtomicU8::new(0)).collect();
        FitTable { items, state, mtype: AtomicU16::new(u16::MAX), cursor: AtomicUsize::new(0), version: AtomicU32::new(0) }
    }

    /// Asks `fit` about the next slice for body `mtype` (a new body starts over). `fit` = Some(fits) or None (no
    /// answer: the item stays unasked). Returns false when a lookup faulted (`Err`): the caller stops asking.
    pub fn step(&self, mtype: u8, fit: &mut dyn FnMut(u8, u32) -> Result<Option<bool>, ()>) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if self.mtype.swap(u16::from(mtype), Relaxed) != u16::from(mtype) {
            for s in &self.state {
                s.store(0, Relaxed);
            }
            self.cursor.store(0, Relaxed);
            self.version.fetch_add(1, Relaxed);
        }
        let start = self.cursor.load(Relaxed);
        if start >= self.items.len() {
            return true;
        }
        let end = (start + FIT_PER_TICK).min(self.items.len());
        let mut changed = false;
        for i in start..end {
            match fit(mtype, self.items[i]) {
                Err(()) => return false,
                Ok(Some(f)) => {
                    self.state[i].store(if f { 1 } else { 2 }, Relaxed);
                    changed = true;
                }
                Ok(None) => {}
            }
        }
        self.cursor.store(end, Relaxed);
        if changed {
            self.version.fetch_add(1, Relaxed);
        }
        true
    }

    pub fn version(&self) -> u32 {
        self.version.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Sets one item's answer (an item added to the game's table after it was asked: add_items). False = not listed.
    pub fn set_answer(&self, item: u32, fits: bool) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        let Ok(i) = self.items.binary_search(&item) else { return false };
        self.state[i].store(if fits { 1 } else { 2 }, Relaxed);
        self.version.fetch_add(1, Relaxed);
        true
    }

    /// The items the game refused for the current body.
    pub fn refused(&self) -> Vec<u32> {
        use std::sync::atomic::Ordering::Relaxed;
        self.items.iter().zip(&self.state).filter(|(_, s)| s.load(Relaxed) == 2).map(|(i, _)| *i).collect()
    }
}

pub fn body_of_model(key: u64) -> u8 {
    match key {
        0xfbf1_dae4_1545_b75d => 1,
        LUCIA_KEY => 2,
        _ => 0,
    }
}

/// The `PLAYER_BODY` code for a body marker type (`PlayerRead::mtype`: 0 = male marker, else female).
pub fn body_of_mtype(mtype: u8) -> u8 {
    if mtype == 0 { 1 } else { 2 }
}

pub fn set_takeover_pick(item: u32) {
    set_takeover_pick_styled(item, 0);
}

/// The menu's wear style for its pick (findings/CS-wear-styles.md): (item << 32) | variant, 0 = none. Written before
/// `TAKEOVER_PICK` by the UI thread, read with it by the takeover (`style_of_pick`).
pub static TAKEOVER_STYLE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A pick with the wear style chosen for it in the menu (`var` 0: none chosen, the item keeps its own: a kept style,
/// the player's, else the default; the default variant itself is a choice like any other).
pub fn set_takeover_pick_styled(item: u32, var: u32) {
    use std::sync::atomic::Ordering::{Relaxed, SeqCst};
    TAKEOVER_STYLE.store(if var == 0 { 0 } else { (u64::from(item) << 32) | u64::from(var) }, SeqCst);
    let seq = ((TAKEOVER_PICK.load(Relaxed) >> 32) as u32).wrapping_add(1).max(1);
    TAKEOVER_PICK.store((u64::from(seq) << 32) | u64::from(item), SeqCst);
}

/// The pick word that means "no pick" (item 0, a new sequence): the takeover ignores it and `bump_takeover_pick` has
/// nothing to re-fire. Pure.
pub fn cleared_pick(cur: u64) -> u64 {
    u64::from(((cur >> 32) as u32).wrapping_add(1).max(1)) << 32
}

/// Forgets the last pick (owner 12-17: after Restore Original the Eyes tab's colour bump re-fired the old pick and the
/// last outfit showed on the copy again): called where the look the pick belonged to is gone.
pub fn clear_takeover_pick() {
    use std::sync::atomic::Ordering::{Relaxed, SeqCst};
    TAKEOVER_STYLE.store(0, SeqCst);
    TAKEOVER_PICK.store(cleared_pick(TAKEOVER_PICK.load(Relaxed)), SeqCst);
}

/// Clears the pick and drops any queued Keep / Combine commands so a click right before a character switch or restore
/// cannot apply to the next character.
pub fn cancel_takeover_keeps() {
    clear_takeover_pick();
    if let Ok(mut q) = TAKEOVER_CMDS.lock() {
        q.retain(|c| !matches!(c, TakeoverCmd::Keep(_) | TakeoverCmd::Combine(_)));
    }
}

/// Re-triggers the current preview or base look (e.g. after a colourway book change or `add_items` colourway creation).
pub fn bump_takeover_pick() {
    use std::sync::atomic::Ordering::{Relaxed, SeqCst};
    let cur = TAKEOVER_PICK.load(Relaxed);
    let item = cur as u32;
    if item != 0 {
        let seq = ((cur >> 32) as u32).wrapping_add(1).max(1);
        TAKEOVER_PICK.store((u64::from(seq) << 32) | u64::from(item), SeqCst);
    }
    push_takeover_cmd(TakeoverCmd::Refresh);
}

/// The variant a style word gives `item` (0 = none: the word is for another item, or empty).
pub fn style_of_pick(style: u64, item: u32) -> u32 {
    if (style >> 32) as u32 == item { style as u32 } else { 0 }
}

/// (sequence, item) of a packed pick; None before the first pick.
pub fn unpack_pick(v: u64) -> Option<(u32, u32)> {
    let seq = (v >> 32) as u32;
    (seq != 0).then_some((seq, v as u32))
}

/// NotReady answers retried before an item is skipped.
pub const TAKEOVER_NOT_READY_RETRIES: u32 = 4;
/// Base pieces put back per takeover tick (the game's equip queue turns away a burst).
pub const RESTORE_PER_TICK: usize = 16;
/// A new copy is dressed as the player before the first preview, for at most this many ticks (owner 12-10 r17p:
/// "default jason gets loaded still": the base went on 6 a tick and only between previews, so it never caught up).
pub const DRESS_TICKS: u16 = 24;
/// Longest a `TakeoverCmd::Rebase` waits for pswap to dress the player before the copy is taken anyway.
pub const REBASE_TIMEOUT_MS: u64 = 1500;
/// Refusals of one base piece before it is given up (about 15 s at the takeover's 500 ms tick).
pub const RESTORE_REFUSALS: u8 = 30;
/// Ticks a base piece may take to load before it is given up (about 15 s at the takeover's 500 ms tick).
pub const RESTORE_LOAD_TICKS: u8 = 30;

/// What the game's fit lookup said: Ok(Some(false)) skips the item, Ok(None) = unknown (tried anyway, BuildItemKey refuses
/// a misfit), Err = the lookup faulted (the takeover stops).
pub type FitAnswer = Result<Option<bool>, ()>;

pub(super) fn piece(item: u32) -> Piece {
    Piece { item, pack: 0 }
}

/// Whether a readback that lacked the shown `item` (preview number `no`) takes the pinned pick back to the base: only
/// while the pick is that item, the readback is about the preview still on the copy (`preview_no`), and no other look is
/// in flight (a style change of the same item posts a new look; the older readback must not undo it).
pub(super) fn not_drawn_revert(pinned: Option<u32>, item: u32, no: u32, preview_no: u32, job_in_flight: bool) -> bool {
    pinned == Some(item) && no == preview_no && !job_in_flight
}

/// The start outfit kept across a rebase (`Takeover::rebase_start`): only for the same character (`key`) and when its
/// look page was not restored from the book (that page has its own start).
pub(super) fn kept_start(kept: Option<&(u64, Vec<u32>)>, key: u64, restored: bool) -> Option<Vec<u32>> {
    kept.filter(|(k, _)| !restored && *k == key).map(|(_, st)| st.clone())
}
