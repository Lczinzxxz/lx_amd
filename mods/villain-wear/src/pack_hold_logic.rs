//! Pack hold, the pure part (findings/DW-pack-hold-build.md; findings/DQ-unloaded-packs.md s7-8, route A).
//!
//! A pack-only item (the 15 fur ids of villain-wear-unavailable.tsv, the 199 pack-only People's Pieces) is known to
//! the game only while the "0DRP" pack holding its record is merged, and that pack is its OWNER MODEL's wardrobe (model
//! record +0x21C, DQ s8.1). INSERT_OUTFIT_COLLECTION_ITEM, the fit lookup and BuildItemKey never load packs (DQ s7.1);
//! a request for the owner's look does (run 38, cs_raul: pack 1861 read, our builds accepted his piece, refused again
//! ~1 min after nothing held it). So while such an item is previewed, kept or worn, the owner's look stays asked for.
//!
//! Here: the config key, the item -> owner table (`villain-wear-pack-owners.tsv`), which unavailable ids the menu still
//! hides, and the per-owner hold machine with Modmee's timings (creator.inc `hold_outfit`, wear.inc retry policy; KLVS
//! and Z-ROX, GPL-3.0-or-later; facts only): wait up to 9 s for an owner, re-ask after 15 s, drop 30 s after the last
//! use, back off 1, 2, 4, 8, 16 min after a refusal. The look request (Kerosene looks.cpp, ACDevkit, MIT: re-asked each
//! second) goes first; the model + outfit request with its explicit release (Modmee) is added when the look request has
//! not brought the items in after `LOOK_FALLBACK_MS`. No I/O here: `dll/src/pack_hold.rs` is the game side.
//! Host-tested by dll/probe-pure.

use std::collections::HashMap;

use crate::probe_logic::config_value;

pub const KEY: &str = "pack_hold";
/// The table beside the DLL (repo copy at the cac-menu root, made by tools/gen_pack_owners.py).
pub const FILE: &str = "villain-wear-pack-owners.tsv";
/// The card note while the owner's pack loads.
pub const LOADING_NOTE: &str = "Loading...";

/// `pack_hold = off|on` (default ON for owner testing; anything else is on, with a warning).
pub fn parse_mode(cfg_text: &str) -> (bool, Option<String>) {
    match config_value(cfg_text, KEY).map(|v| v.to_ascii_lowercase()) {
        None => (true, None),
        Some(v) => match v.as_str() {
            "on" | "" => (true, None),
            "off" => (false, None),
            _ => (true, Some(format!("{KEY} = {v}: not off|on; on"))),
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub key: u64,
    pub name: String,
}

/// item -> owner model.
pub type Owners = HashMap<u32, Owner>;

fn hex(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s)
}

/// `item<TAB>owner_key<TAB>owner_model<TAB>source`, `#` comments: (table, numbers of unreadable lines).
pub fn parse_owners(text: &str) -> (Owners, Vec<usize>) {
    let mut out = Owners::new();
    let mut bad = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("");
        if line.trim().is_empty() {
            continue;
        }
        let mut cols = line.split('\t');
        let item = hex(cols.next().unwrap_or(""));
        let key = hex(cols.next().unwrap_or(""));
        let name = cols.next().unwrap_or("").trim().to_string();
        match (u32::from_str_radix(item, 16), u64::from_str_radix(key, 16)) {
            (Ok(i), Ok(k)) if i != 0 && k != 0 && item.len() <= 8 && key.len() <= 16 => {
                out.insert(i, Owner { key: k, name });
            }
            _ => bad.push(n + 1),
        }
    }
    (out, bad)
}

/// The unavailable ids the menu still hides: with the hold on, only those whose owner is not known.
pub fn still_unavailable(unavailable: impl IntoIterator<Item = u32>, owners: &Owners, on: bool) -> Vec<u32> {
    let mut v: Vec<u32> = unavailable.into_iter().filter(|i| !on || !owners.contains_key(i)).collect();
    v.sort_unstable();
    v
}

/// (item, owner key) for every item of `look` that has an owner.
pub fn owned(look: &[u32], owners: &Owners) -> Vec<(u32, u64)> {
    look.iter().filter_map(|i| owners.get(i).map(|o| (*i, o.key))).collect()
}

/// Probe items from four unrelated NPC packs that the stock title does not load at spawn:
/// `ie_polcc_m_00` (Fox shoes, pack 2571), `ag_beu_m_00` (Apex suit, pack 972),
/// `ex_discohs_m_00` (animal onesie, pack 2174), and `cs_mandy` (parlor bra).
/// When all four are already resident without any active hold, a startup-merged ped-kit file is loaded.
pub const MERGED_KIT_PROBES: [(u32, u64); 4] = [
    (0x07e7_5ff4, 0xc10b_46c5_b409_c8e8),
    (0x6515_cecd, 0x8405_23a8_d5e0_6b7f),
    (0x8335_0801, 0xa49b_6fa4_011a_1447),
    (crate::probe_logic::PARLOR_BRA, crate::parlor_logic::MANDY_MODEL),
];

/// True when every unrelated probe item is already resident in the title's metaped store and none of their
/// owners is currently held by `pack_hold` (distinguishes a startup-merged kit file from a held pack or a single
/// passing street NPC).
pub fn detect_merged_kit(holds: &HashMap<u64, Hold>, mut is_known: impl FnMut(u32) -> bool) -> bool {
    MERGED_KIT_PROBES
        .iter()
        .all(|&(item, owner)| !holds.contains_key(&owner) && is_known(item))
}

/// Whether `item` still needs a `pack_hold` owner request: skipped only when a startup-merged ped-kit file is
/// detected AND `item` itself is already resident in the metaped store (partial merged kits still fall back cleanly).
pub fn need_item_hold(merged_kit: bool, is_known: bool) -> bool {
    !(merged_kit && is_known)
}

// ---------------------------------------------------------------------------------------------------- timings

/// The look request alone gets this long; then the model + outfit request is added (Kerosene: looks in ~0.5 s).
pub const LOOK_FALLBACK_MS: u64 = 4_000;
/// The look request is asked again this often while the items are not in (Kerosene: each second).
pub const LOOK_REASK_MS: u64 = 1_000;
/// A dress waits at most this long for an owner, then goes on without (Modmee: 8-9 s).
pub const WAIT_MS: u64 = 9_000;
/// Asked, not in for this long: asked again (Modmee). While in, the look request is renewed this often too.
pub const REASK_MS: u64 = 15_000;
/// Let go this long after the last use (Modmee).
pub const DROP_MS: u64 = 30_000;
/// While the menu is open, an owner nothing wears stays held this long after its last use (browsing back to a card
/// does not wait on its pack again; a long stay in the menu still lets go of what was only looked at, owner 12-19).
pub const MENU_DROP_MS: u64 = 180_000;
/// While the menu is open, past this many held owners not in use now, the least recently used one is let go.
pub const IDLE_BUDGET: usize = 24;
/// An owner wanted within this long is in use now (never counted against the budget).
pub const IN_USE_MS: u64 = 2_000;
/// Prefetches (cards on screen) load at most this many owners at once, so opening a tab never asks for a burst.
pub const SOFT_LOADING: usize = 2;
/// Resident but the items still unknown for this long: the pack does not hold them (wrong owner), refused.
pub const MERGE_GRACE_MS: u64 = 3_000;
/// Model re-asks before a refusal ("not resident").
pub const REASKS: u32 = 2;

/// cs_mandy's own pieces that only her wardrobe pack adds to the item table (packs.rpf pack 1767, her wardrobe
/// 0xd7c0cdff = joaat("cs_mandy"); none in the base tables). 12-13 trace (findings/DG-mandy-parlor.md): 250-500 ms after
/// her parlor copy's first apply the first 8 left the table while worn and INSERT refused them; the last 4 were refused
/// in earlier sessions. Held for the parlor copy under her own model key (`parlor_logic::MANDY_MODEL`).
pub const MANDY_PACK_ITEMS: [u32; 12] = [
    0x2d33_8191, 0x5d78_8b10, 0x806b_7d17, 0x8ee4_1e40, 0x9342_c964, 0xd7ec_ebfc, 0xda41_b1ae, 0xec48_7e52, // trace 12-13
    0x0a2d_00a2, 0x9a93_3fc0, 0xbcb9_eef9, 0xf239_9373, // refused 12-12 / 12-13 01:00
];
/// How long the parlor copy waits for her pack before it is made without it (logged as unprotected).
pub const MANDY_WAIT_MS: u64 = 12_000;

/// The parlor copy's pack, as the copy's lifecycle asks for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParlorPack {
    /// Every piece of `MANDY_PACK_ITEMS` is known: make the copy.
    In,
    /// Asked (or about to be): wait.
    Loading,
    /// No hold will come (feature off, routines differ, refused, not in within `MANDY_WAIT_MS`): made without it.
    Unprotected(&'static str),
}

/// The parlor pack's state from the hold (`None`: not asked yet).
pub fn parlor_pack(hold: Option<&Hold>, now: u64) -> ParlorPack {
    match hold.map(|h| h.phase) {
        Some(Phase::In { .. }) => ParlorPack::In,
        Some(Phase::Asked { since, .. }) if now.saturating_sub(since) >= MANDY_WAIT_MS => ParlorPack::Unprotected("her pack not in after 12 s"),
        Some(Phase::Backoff { .. }) => ParlorPack::Unprotected("her pack refused (back-off)"),
        _ => ParlorPack::Loading,
    }
}

/// The back-off after the `n`th refusal (0-based): 1, 2, 4, 8, 16 min, then 16 min.
pub fn backoff_ms(n: u32) -> u64 {
    60_000 << n.min(4)
}

// ---------------------------------------------------------------------------------------------------- machine

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// DEFAULT_LOOK -> RequestMetaPedAsset (Kerosene).
    Look,
    /// PED_OUTFIT_LIST -> PED_OUTFIT_ID -> MODEL_REQUEST, released explicitly (Modmee).
    Model,
}

impl Route {
    pub fn as_str(self) -> &'static str {
        match self {
            Route::Look => "look",
            Route::Model => "model",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// First asked at `since`; last look ask `look_at`; the model route asked at `model_at` (None: not yet), `reasks`
    /// model re-asks; `resident_at`: the look or model first reported resident with the items still unknown.
    Asked { since: u64, look_at: u64, model_at: Option<u64>, reasks: u32, resident_at: Option<u64> },
    /// The items are known since `since`; the look request last renewed at `look_at`.
    In { since: u64, look_at: u64 },
    /// Refused: not asked again before `until`.
    Backoff { until: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub phase: Phase,
    pub last_want: u64,
    /// Refusals in a row (the back-off grows with them; reset when the items come in).
    pub refusals: u32,
    /// Items wanted since the hold began (checked for "known"), at most `MAX_WANTED`.
    pub wanted: Vec<u32>,
    /// The model route's request is held (released on drop / refusal).
    pub model_held: bool,
}

const MAX_WANTED: usize = 16;

/// What the game side does or logs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// Ask for the owner (`again`: a renewal of a request already made on that route).
    Ask { owner: u64, item: u32, route: Route, again: bool },
    /// The owner's items came in, `ms` after the first ask.
    Resident { owner: u64, ms: u64 },
    /// Let go of the owner (the model route's request, if held; the look request is no longer renewed).
    Release { owner: u64, why: &'static str },
    /// Refused; not asked again for `backoff_ms`.
    Refused { owner: u64, why: String, backoff_ms: u64 },
}

/// What the game side saw for an owner this tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// The look (IsMetaPedAssetResident) or the model + outfit (loaded) is resident.
    pub resident: bool,
    /// Every wanted item is known to the item table (0x65FB0 != 0).
    pub known: bool,
}

/// The owner's state as the menu shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    None,
    Loading,
    Ready,
    Failed,
}

#[derive(Default, Debug)]
pub struct Table {
    pub holds: HashMap<u64, Hold>,
    /// The menu is open: used owners are kept (budgeted) instead of let go `DROP_MS` after their last use.
    pub menu_open: bool,
}

impl Table {
    /// The item is used now (card hovered or previewed, kept, worn on the copy or the player).
    pub fn want(&mut self, owner: u64, item: u32, now: u64) -> Vec<Act> {
        let h = self.holds.entry(owner).or_insert(Hold { phase: Phase::Idle, last_want: now, refusals: 0, wanted: Vec::new(), model_held: false });
        h.last_want = now;
        if !h.wanted.contains(&item) && h.wanted.len() < MAX_WANTED {
            h.wanted.push(item);
        }
        let ask = match h.phase {
            Phase::Idle => true,
            Phase::Backoff { until } => now >= until,
            _ => false,
        };
        if !ask {
            return Vec::new();
        }
        h.phase = Phase::Asked { since: now, look_at: now, model_at: None, reasks: 0, resident_at: None };
        vec![Act::Ask { owner, item, route: Route::Look, again: false }]
    }

    /// A prefetch (a card on screen): keeps an owner already asked for in use; a new one is asked only while fewer than
    /// `SOFT_LOADING` owners are loading (the rest are asked on later ticks, as earlier ones come in).
    pub fn want_soft(&mut self, owner: u64, item: u32, now: u64) -> Vec<Act> {
        let held = self.holds.get(&owner).is_some_and(|h| matches!(h.phase, Phase::Asked { .. } | Phase::In { .. }));
        let backing_off = self.holds.get(&owner).is_some_and(|h| matches!(h.phase, Phase::Backoff { until } if now < until));
        if held {
            return self.want(owner, item, now);
        }
        let loading = self.holds.values().filter(|h| matches!(h.phase, Phase::Asked { .. })).count();
        if backing_off || loading >= SOFT_LOADING {
            return Vec::new();
        }
        self.want(owner, item, now)
    }

    /// Wants every owned item of a look about to be dressed; true: dress now (no owner of it is still loading within
    /// `WAIT_MS` of its first ask).
    pub fn gate(&mut self, items: &[(u32, u64)], now: u64) -> (bool, Vec<Act>) {
        let mut acts = Vec::new();
        for &(item, owner) in items {
            acts.extend(self.want(owner, item, now));
        }
        let wait = items.iter().any(|(_, o)| matches!(self.holds.get(o).map(|h| h.phase), Some(Phase::Asked { since, .. }) if now.saturating_sub(since) < WAIT_MS));
        (!wait, acts)
    }

    /// Refuses `owner` now (a request could not be made, or the items did not come): back-off and release.
    pub fn refuse(&mut self, owner: u64, why: &str, now: u64) -> Vec<Act> {
        let Some(h) = self.holds.get_mut(&owner) else { return Vec::new() };
        Self::refuse_hold(owner, h, why, now)
    }

    fn refuse_hold(owner: u64, h: &mut Hold, why: &str, now: u64) -> Vec<Act> {
        let b = backoff_ms(h.refusals);
        h.refusals = h.refusals.saturating_add(1);
        h.phase = Phase::Backoff { until: now + b };
        h.model_held = false;
        vec![Act::Refused { owner, why: why.to_string(), backoff_ms: b }, Act::Release { owner, why: "refused" }]
    }

    /// The model route's request was made (held until released).
    pub fn model_asked(&mut self, owner: u64) {
        if let Some(h) = self.holds.get_mut(&owner) {
            h.model_held = true;
        }
    }

    /// One step for every owner. `seen(owner, wanted items)` reads the game.
    pub fn tick(&mut self, now: u64, mut seen: impl FnMut(u64, &[u32]) -> Seen) -> Vec<Act> {
        let mut acts = Vec::new();
        let mut owners: Vec<u64> = self.holds.keys().copied().collect();
        owners.sort_unstable();
        // menu open: over the budget, the least recently used idle owner goes (one per tick)
        let mut drop_now: Option<u64> = None;
        if self.menu_open {
            let mut idle: Vec<(u64, u64)> = self
                .holds
                .iter()
                .filter(|(_, h)| matches!(h.phase, Phase::Asked { .. } | Phase::In { .. }) && now.saturating_sub(h.last_want) >= IN_USE_MS)
                .map(|(o, h)| (h.last_want, *o))
                .collect();
            if idle.len() > IDLE_BUDGET {
                idle.sort_unstable();
                drop_now = idle.first().map(|x| x.1);
            }
        }
        // owners unused for `DROP_MS` (menu open: `MENU_DROP_MS`) go one per tick (a burst of unloads hitches)
        let drop_ms = if self.menu_open { MENU_DROP_MS } else { DROP_MS };
        let mut dropped = false;
        for owner in owners {
            let h = self.holds.get_mut(&owner).expect("listed");
            let item = h.wanted.first().copied().unwrap_or(0);
            match h.phase {
                Phase::Idle => {}
                Phase::Backoff { until } => {
                    if now >= until && now.saturating_sub(h.last_want) >= DROP_MS {
                        h.phase = Phase::Idle;
                        h.wanted.clear();
                    }
                }
                Phase::Asked { .. } | Phase::In { .. }
                    if drop_now == Some(owner) || (!dropped && now.saturating_sub(h.last_want) >= drop_ms) =>
                {
                    dropped |= drop_now != Some(owner);
                    h.phase = Phase::Idle;
                    h.wanted.clear();
                    h.model_held = false;
                    acts.push(Act::Release { owner, why: if drop_now == Some(owner) { "over_budget" } else { "unused" } });
                }
                Phase::Asked { since, look_at, model_at, reasks, resident_at } => {
                    let s = seen(owner, &h.wanted);
                    if s.known {
                        h.phase = Phase::In { since: now, look_at };
                        h.refusals = 0;
                        acts.push(Act::Resident { owner, ms: now.saturating_sub(since) });
                        continue;
                    }
                    if s.resident {
                        let at = resident_at.unwrap_or(now);
                        if now.saturating_sub(at) >= MERGE_GRACE_MS {
                            acts.extend(Self::refuse_hold(owner, h, "resident, items still unknown (not in this owner's pack)", now));
                            continue;
                        }
                        h.phase = Phase::Asked { since, look_at, model_at, reasks, resident_at: Some(at) };
                        continue;
                    }
                    let mut look_at = look_at;
                    if now.saturating_sub(look_at) >= LOOK_REASK_MS {
                        look_at = now;
                        acts.push(Act::Ask { owner, item, route: Route::Look, again: true });
                    }
                    let (mut model_at, mut reasks) = (model_at, reasks);
                    match model_at {
                        None if now.saturating_sub(since) >= LOOK_FALLBACK_MS => {
                            model_at = Some(now);
                            acts.push(Act::Ask { owner, item, route: Route::Model, again: false });
                        }
                        Some(at) if now.saturating_sub(at) >= REASK_MS => {
                            if reasks >= REASKS {
                                acts.extend(Self::refuse_hold(owner, h, "not resident after re-asks", now));
                                continue;
                            }
                            reasks += 1;
                            model_at = Some(now);
                            acts.push(Act::Ask { owner, item, route: Route::Model, again: true });
                        }
                        _ => {}
                    }
                    h.phase = Phase::Asked { since, look_at, model_at, reasks, resident_at: None };
                }
                Phase::In { since, look_at } => {
                    let s = seen(owner, &h.wanted);
                    if !s.known {
                        // let go by the game (or a new item of the owner is not in): asked anew
                        h.phase = Phase::Asked { since: now, look_at: now, model_at: h.model_held.then_some(now), reasks: 0, resident_at: None };
                        acts.push(Act::Ask { owner, item, route: Route::Look, again: true });
                        continue;
                    }
                    if now.saturating_sub(look_at) >= REASK_MS {
                        h.phase = Phase::In { since, look_at: now };
                        acts.push(Act::Ask { owner, item, route: Route::Look, again: true });
                    }
                }
            }
        }
        acts
    }

    /// Lets go of `owner` now (its user is done: the parlor copy finished): one `Release` when a request is held, then
    /// idle; a back-off stays (its request was released with the refusal). Nothing for an owner not held.
    pub fn finish(&mut self, owner: u64, why: &'static str) -> Vec<Act> {
        let Some(h) = self.holds.get_mut(&owner) else { return Vec::new() };
        let mut acts = Vec::new();
        if matches!(h.phase, Phase::Asked { .. } | Phase::In { .. }) || h.model_held {
            acts.push(Act::Release { owner, why });
        }
        if !matches!(h.phase, Phase::Backoff { .. }) {
            h.phase = Phase::Idle;
        }
        h.model_held = false;
        h.wanted.clear();
        acts
    }

    /// Lets go of every held owner (DLL unload, feature off).
    pub fn release_all(&mut self, why: &'static str) -> Vec<Act> {
        let mut acts = Vec::new();
        let mut owners: Vec<u64> = self.holds.keys().copied().collect();
        owners.sort_unstable();
        for owner in owners {
            let h = self.holds.get_mut(&owner).expect("listed");
            if matches!(h.phase, Phase::Asked { .. } | Phase::In { .. }) || h.model_held {
                acts.push(Act::Release { owner, why });
            }
            h.phase = Phase::Idle;
            h.model_held = false;
            h.wanted.clear();
        }
        acts
    }

    pub fn shown(&self, owner: u64) -> Shown {
        match self.holds.get(&owner).map(|h| h.phase) {
            Some(Phase::Asked { .. }) => Shown::Loading,
            Some(Phase::In { .. }) => Shown::Ready,
            Some(Phase::Backoff { .. }) => Shown::Failed,
            _ => Shown::None,
        }
    }

    /// The menu's item lists: (loading, failed), sorted.
    pub fn ui_lists(&self, owners: &Owners) -> (Vec<u32>, Vec<u32>) {
        let (mut loading, mut failed) = (Vec::new(), Vec::new());
        for (item, o) in owners {
            match self.shown(o.key) {
                Shown::Loading => loading.push(*item),
                Shown::Failed => failed.push(*item),
                _ => {}
            }
        }
        loading.sort_unstable();
        failed.sort_unstable();
        (loading, failed)
    }
}

/// Reads of a look's key tried before the look route gives up for an owner (Kerosene looks.cpp `kKeyReads`): the first
/// read after a model change can fault and work a moment later.
pub const KEY_READS: u32 = 3;
/// Gap between two key reads (Kerosene `kKeyAgainEvery`, 0.2 s).
pub const KEY_AGAIN_MS: u64 = 200;

/// What a faulted key read leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStep {
    /// Read again after `KEY_AGAIN_MS`.
    Wait,
    /// `KEY_READS` reads faulted: the look route is not used for this owner now (the model route follows).
    Exhausted,
}

/// Faulted key reads per owner: (reads so far, the owner's model number then, when the next read is due).
#[derive(Default)]
pub struct KeyReads {
    m: HashMap<u64, (u32, u32, u64)>,
}

impl KeyReads {
    /// A key read of `owner` (model `number`) faulted at `now`. A different model number than the last read restarts the
    /// count (the model changed under the reads: Kerosene's "it changed model").
    pub fn fault(&mut self, owner: u64, number: u32, now: u64) -> KeyStep {
        let e = self.m.entry(owner).or_insert((0, number, 0));
        if e.1 != number {
            *e = (0, number, 0);
        }
        e.0 += 1;
        e.2 = now + KEY_AGAIN_MS;
        if e.0 >= KEY_READS {
            KeyStep::Exhausted
        } else {
            KeyStep::Wait
        }
    }

    /// Reads are being repeated for this owner (the table's asks wait for them).
    pub fn waiting(&self, owner: u64) -> bool {
        self.m.get(&owner).is_some_and(|e| e.0 < KEY_READS)
    }

    /// The reads gave up for this owner.
    pub fn exhausted(&self, owner: u64) -> bool {
        self.m.get(&owner).is_some_and(|e| e.0 >= KEY_READS)
    }

    /// Owners whose next read is due.
    pub fn due(&self, now: u64) -> Vec<u64> {
        self.m.iter().filter(|(_, e)| e.0 < KEY_READS && now >= e.2).map(|(o, _)| *o).collect()
    }

    pub fn clear(&mut self, owner: u64) {
        self.m.remove(&owner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_faulted_key_read_is_repeated_three_times_then_gives_up() {
        let mut k = KeyReads::default();
        assert_eq!(k.fault(7, 100, 1_000), KeyStep::Wait);
        assert!(k.waiting(7) && k.due(1_100).is_empty() && k.due(1_200) == vec![7]);
        assert_eq!(k.fault(7, 100, 1_200), KeyStep::Wait);
        assert_eq!(k.fault(7, 100, 1_400), KeyStep::Exhausted);
        assert!(k.exhausted(7) && !k.waiting(7) && k.due(9_999).is_empty());
        k.clear(7);
        assert!(!k.exhausted(7));
        // the model changed between reads: the count starts again
        let mut k = KeyReads::default();
        k.fault(7, 100, 0);
        k.fault(7, 100, 200);
        assert_eq!(k.fault(7, 101, 400), KeyStep::Wait);
    }

    const CHASE: u64 = 0xc10b_46c5_b409_c8e8;
    const TAIL: u32 = 0x7fe3_98da;

    fn asks(a: &[Act], route: Route) -> usize {
        a.iter().filter(|x| matches!(x, Act::Ask { route: r, .. } if *r == route)).count()
    }

    #[test]
    fn merged_kit_detection_and_fast_path() {
        let mut t = Table::default();
        // All four unrelated probe items already known with zero active holds -> merged kit detected.
        assert!(detect_merged_kit(&t.holds, |_| true));
        // Missing even one probe -> not a merged kit (guards against a single passing street NPC).
        assert!(!detect_merged_kit(&t.holds, |i| i != MERGED_KIT_PROBES[0].0));
        // If we are holding any probe owner ourselves -> must not trigger merged kit detection.
        let _ = t.want(MERGED_KIT_PROBES[0].1, MERGED_KIT_PROBES[0].0, 100);
        assert!(!detect_merged_kit(&t.holds, |_| true));
        // Per-item fast-path: skip hold only when merged_kit AND item is actually known (partial merged kits fall back).
        assert!(!need_item_hold(true, true));
        assert!(need_item_hold(true, false));
        assert!(need_item_hold(false, true));
        assert!(need_item_hold(false, false));
    }

    #[test]
    fn config_default_on() {
        assert_eq!(parse_mode(""), (true, None));
        assert_eq!(parse_mode("pack_hold = off\n"), (false, None));
        assert_eq!(parse_mode("pack_hold = ON # x\n"), (true, None));
        let (on, w) = parse_mode("pack_hold = maybe\n");
        assert!(on && w.is_some());
    }

    #[test]
    fn owners_parse_and_availability() {
        let (o, bad) = parse_owners("# h\n7fe398da\tc10b46c5b409c8e8\tie_polcc_m_00\tfur pack 2571\nzz\t1\n0x0dfc4319\t0520920fdf951443\n");
        assert_eq!(bad, vec![3]);
        assert_eq!(o[&TAIL], Owner { key: CHASE, name: "ie_polcc_m_00".into() });
        assert_eq!(o[&0x0dfc_4319].key, 0x0520_920f_df95_1443);
        assert_eq!(still_unavailable([TAIL, 0xed18_ae9d], &o, true), vec![0xed18_ae9d]);
        assert_eq!(still_unavailable([TAIL, 0xed18_ae9d], &o, false), vec![TAIL, 0xed18_ae9d]);
        assert_eq!(owned(&[1, TAIL, 2], &o), vec![(TAIL, CHASE)]);
    }

    #[test]
    fn the_repo_owner_table_parses_and_covers_the_unavailable_list() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let Ok(text) = std::fs::read_to_string(format!("{dir}/{FILE}")) else { return };
        let (o, bad) = parse_owners(&text);
        assert!(bad.is_empty(), "bad lines {bad:?}");
        assert_eq!(o.len(), 214, "15 fur ids + 199 People's Pieces (DQ s2, s7.4)");
        // the Chase Fox set (DQ s8.1): pack 2571 = ie_polcc_m_00's wardrobe
        for i in [0x7fe398da, 0x31e1a092, 0x408405aa, 0x5424b945, 0x1a63cd8e, 0xd33c31b3, 0x07e75ff4, 0xa839d1acu32] {
            assert_eq!(o[&i].key, CHASE, "{i:08x}");
        }
        for i in [0x6515cecd, 0x23a0040f, 0x8c896b7au32] {
            assert_eq!(o[&i].key, 0x8405_23a8_d5e0_6b7f, "{i:08x} ag_beu_m_00");
        }
        if let Ok(un) = std::fs::read_to_string(format!("{dir}/villain-wear-unavailable.tsv")) {
            let ids: Vec<u32> = un.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).filter_map(|l| u32::from_str_radix(l.split('\t').next()?, 16).ok()).collect();
            assert_eq!(ids.len(), 15);
            assert!(still_unavailable(ids.iter().copied(), &o, true).is_empty(), "every unavailable id has an owner");
            assert_eq!(still_unavailable(ids, &o, false).len(), 15);
        }
    }

    #[test]
    fn look_first_then_resident() {
        let mut t = Table::default();
        let a = t.want(CHASE, TAIL, 0);
        assert_eq!(a, vec![Act::Ask { owner: CHASE, item: TAIL, route: Route::Look, again: false }]);
        assert!(t.want(CHASE, TAIL, 10).is_empty(), "one ask per hold");
        assert_eq!(t.shown(CHASE), Shown::Loading);
        let (go, _) = t.gate(&[(TAIL, CHASE)], 500);
        assert!(!go, "a dress waits while the owner loads");
        let a = t.tick(1_000, |_, _| Seen::default());
        assert_eq!(asks(&a, Route::Look), 1, "look re-asked each second");
        let a = t.tick(1_500, |o, items| {
            assert_eq!((o, items), (CHASE, &[TAIL][..]));
            Seen { resident: true, known: true }
        });
        assert_eq!(a, vec![Act::Resident { owner: CHASE, ms: 1_500 }]);
        assert_eq!(t.shown(CHASE), Shown::Ready);
        assert!(t.gate(&[(TAIL, CHASE)], 1_600).0);
    }

    #[test]
    fn model_fallback_reask_then_refusal_and_backoff() {
        let mut t = Table::default();
        t.want(CHASE, TAIL, 0);
        let mut model = 0;
        let mut now = 0;
        let mut refused = None;
        while now < 60_000 && refused.is_none() {
            now += 500;
            t.want(CHASE, TAIL, now);
            for a in t.tick(now, |_, _| Seen::default()) {
                match a {
                    Act::Ask { route: Route::Model, again, .. } => {
                        if model == 0 {
                            assert_eq!(now, LOOK_FALLBACK_MS, "model route after the look's time");
                            assert!(!again);
                        }
                        model += 1;
                        t.model_asked(CHASE);
                    }
                    Act::Refused { backoff_ms, .. } => refused = Some((now, backoff_ms)),
                    _ => {}
                }
            }
            if now == WAIT_MS - 500 {
                assert!(!t.gate(&[(TAIL, CHASE)], now).0);
            }
            if now == WAIT_MS {
                assert!(t.gate(&[(TAIL, CHASE)], now).0, "the dress goes on without after 9 s");
            }
        }
        assert_eq!(model, 1 + REASKS as usize);
        let (at, b) = refused.unwrap();
        assert_eq!(at, LOOK_FALLBACK_MS + REASK_MS * (u64::from(REASKS) + 1));
        assert_eq!(b, 60_000);
        assert_eq!(t.shown(CHASE), Shown::Failed);
        assert!(!t.holds[&CHASE].model_held);
        // no ask during the back-off; after it, the next want asks again
        assert!(t.want(CHASE, TAIL, at + 59_000).is_empty());
        assert_eq!(asks(&t.want(CHASE, TAIL, at + 60_000), Route::Look), 1);
        // the next refusal doubles
        let a = t.refuse(CHASE, "x", at + 61_000);
        assert!(matches!(a[0], Act::Refused { backoff_ms: 120_000, .. }));
        assert_eq!(backoff_ms(4), 16 * 60_000);
        assert_eq!(backoff_ms(9), 16 * 60_000);
    }

    #[test]
    fn resident_but_unknown_is_refused() {
        let mut t = Table::default();
        t.want(CHASE, TAIL, 0);
        t.tick(100, |_, _| Seen { resident: true, known: false });
        t.want(CHASE, TAIL, 2_000);
        assert!(t.tick(2_000, |_, _| Seen { resident: true, known: false }).is_empty());
        let a = t.tick(3_100, |_, _| Seen { resident: true, known: false });
        assert!(matches!(&a[0], Act::Refused { why, .. } if why.contains("not in this owner's pack")));
        assert!(matches!(a[1], Act::Release { why: "refused", .. }));
    }

    #[test]
    fn the_menu_keeps_unworn_owners_three_minutes_then_one_per_tick() {
        let mut t = Table { menu_open: true, ..Table::default() };
        let ok = |_: u64, _: &[u32]| Seen { resident: true, known: true };
        for o in 1..=3u64 {
            t.want(o, o as u32, 0);
        }
        t.tick(500, ok);
        let rel = |a: &[Act]| a.iter().filter(|x| matches!(x, Act::Release { .. })).count();
        assert_eq!(rel(&t.tick(DROP_MS + 1_000, ok)), 0, "the menu is open: 30 s is not enough");
        assert_eq!(rel(&t.tick(MENU_DROP_MS, ok)), 1, "three minutes: one goes");
        assert_eq!(rel(&t.tick(MENU_DROP_MS + 200, ok)), 1, "the next tick another");
        // closed: back to 30 s
        let mut c = Table::default();
        c.want(9, 9, 0);
        c.tick(500, ok);
        assert_eq!(rel(&c.tick(DROP_MS, ok)), 1);
    }

    #[test]
    fn over_the_budget_the_least_recently_used_goes() {
        let mut t = Table { menu_open: true, ..Table::default() };
        let ok = |_: u64, _: &[u32]| Seen { resident: true, known: true };
        for o in 0..=IDLE_BUDGET as u64 {
            t.want(o + 1, 1, o * 10);
        }
        let a = t.tick(10_000, ok);
        assert!(a.contains(&Act::Release { owner: 1, why: "over_budget" }), "{a:?}");
        assert!(t.tick(10_400, ok).iter().all(|x| !matches!(x, Act::Release { .. })), "back within the budget");
    }

    #[test]
    fn prefetches_load_a_few_owners_at_a_time() {
        let mut t = Table::default();
        let asked: usize = (1..=5u64).map(|o| asks(&t.want_soft(o, 1, 0), Route::Look)).sum();
        assert_eq!(asked, SOFT_LOADING);
        // a hover is never held back
        assert_eq!(asks(&t.want(9, 1, 0), Route::Look), 1);
        t.tick(500, |_, _| Seen { resident: true, known: true });
        assert_eq!(asks(&t.want_soft(3, 1, 600), Route::Look), 1, "the earlier ones came in: the next is asked");
    }

    #[test]
    fn dropped_30s_after_last_use_kept_while_used() {
        let mut t = Table::default();
        t.want(CHASE, TAIL, 0);
        t.tick(500, |_, _| Seen { resident: true, known: true });
        // worn on the player: wanted every second, never dropped; renewed every 15 s
        let mut renew = 0;
        for s in 1..120u64 {
            t.want(CHASE, TAIL, s * 1_000);
            let a = t.tick(s * 1_000, |_, _| Seen { resident: true, known: true });
            assert!(!a.iter().any(|x| matches!(x, Act::Release { .. })));
            renew += asks(&a, Route::Look);
        }
        assert_eq!(renew, 7);
        // the menu closed and nothing wears it: let go 30 s after the last use
        assert!(t.tick(148_999, |_, _| Seen { resident: true, known: true }).iter().all(|a| !matches!(a, Act::Release { .. })));
        assert_eq!(t.tick(149_000, |_, _| Seen { resident: true, known: true }), vec![Act::Release { owner: CHASE, why: "unused" }]);
        assert_eq!(t.shown(CHASE), Shown::None);
    }

    #[test]
    fn let_go_by_the_game_is_asked_anew() {
        let mut t = Table::default();
        t.want(CHASE, TAIL, 0);
        t.tick(500, |_, _| Seen { resident: true, known: true });
        t.want(CHASE, TAIL, 1_000);
        let a = t.tick(1_000, |_, _| Seen::default());
        assert_eq!(asks(&a, Route::Look), 1);
        assert_eq!(t.shown(CHASE), Shown::Loading);
    }

    #[test]
    fn release_all_and_ui_lists() {
        let (o, _) = parse_owners("7fe398da\tc10b46c5b409c8e8\n6515cecd\t840523a8d5e06b7f\n0dfc4319\t0520920fdf951443\n");
        let mut t = Table::default();
        t.want(CHASE, TAIL, 0);
        t.want(0x8405_23a8_d5e0_6b7f, 0x6515_cecd, 0);
        t.refuse(0x8405_23a8_d5e0_6b7f, "x", 0);
        assert_eq!(t.ui_lists(&o), (vec![TAIL], vec![0x6515_cecd]));
        let a = t.release_all("dll_unload");
        assert_eq!(a, vec![Act::Release { owner: CHASE, why: "dll_unload" }]);
        assert_eq!(t.ui_lists(&o), (vec![], vec![]));
    }

    const MANDY: u64 = crate::parlor_logic::MANDY_MODEL;

    fn releases(a: &[Act]) -> usize {
        a.iter().filter(|x| matches!(x, Act::Release { .. })).count()
    }

    #[test]
    fn parlor_pack_held_while_wanted_then_finished_once() {
        let mut t = Table::default();
        let mut a = Vec::new();
        for i in MANDY_PACK_ITEMS {
            a.extend(t.want(MANDY, i, 0));
        }
        assert_eq!(asks(&a, Route::Look), 1, "one ask for the owner");
        assert_eq!(t.holds[&MANDY].wanted.len(), 12);
        assert_eq!(parlor_pack(t.holds.get(&MANDY), 100), ParlorPack::Loading);
        t.tick(200, |_, items| Seen { resident: true, known: items.len() == 12 });
        assert_eq!(parlor_pack(t.holds.get(&MANDY), 200), ParlorPack::In);
        // wanted every tick for 2 minutes: never let go as unused
        for ms in (200..120_000).step_by(200) {
            for i in MANDY_PACK_ITEMS {
                t.want(MANDY, i, ms);
            }
            assert_eq!(releases(&t.tick(ms, |_, _| Seen { resident: true, known: true })), 0, "at {ms}");
        }
        // finished: one release, then nothing more (a second finish, the drop timer)
        assert_eq!(t.finish(MANDY, "parlor_done"), vec![Act::Release { owner: MANDY, why: "parlor_done" }]);
        assert!(t.finish(MANDY, "parlor_done").is_empty());
        assert_eq!(releases(&t.tick(200_000, |_, _| Seen::default())), 0);
        assert_eq!(t.holds[&MANDY].phase, Phase::Idle);
    }

    #[test]
    fn parlor_pack_finish_after_model_route_releases_once_and_keeps_backoff() {
        let mut t = Table::default();
        t.want(MANDY, MANDY_PACK_ITEMS[0], 0);
        t.model_asked(MANDY);
        assert_eq!(releases(&t.finish(MANDY, "parlor_done")), 1);
        assert!(!t.holds[&MANDY].model_held);
        // a refused owner: its request went with the refusal; finish adds no second release and keeps the back-off
        let mut t = Table::default();
        t.want(MANDY, MANDY_PACK_ITEMS[0], 0);
        assert_eq!(releases(&t.refuse(MANDY, "x", 10)), 1);
        assert_eq!(parlor_pack(t.holds.get(&MANDY), 20), ParlorPack::Unprotected("her pack refused (back-off)"));
        assert!(t.finish(MANDY, "parlor_done").is_empty());
        assert!(matches!(t.holds[&MANDY].phase, Phase::Backoff { .. }));
        // never held: nothing
        assert!(Table::default().finish(MANDY, "parlor_done").is_empty());
    }

    #[test]
    fn parlor_pack_waits_then_goes_unprotected() {
        let mut t = Table::default();
        assert_eq!(parlor_pack(None, 0), ParlorPack::Loading);
        t.want(MANDY, MANDY_PACK_ITEMS[0], 1_000);
        assert_eq!(parlor_pack(t.holds.get(&MANDY), 1_000 + MANDY_WAIT_MS - 1), ParlorPack::Loading);
        assert_eq!(parlor_pack(t.holds.get(&MANDY), 1_000 + MANDY_WAIT_MS), ParlorPack::Unprotected("her pack not in after 12 s"));
    }

    #[test]
    fn mandy_pack_items_are_distinct_and_fit_one_hold() {
        let set: std::collections::HashSet<_> = MANDY_PACK_ITEMS.iter().collect();
        assert_eq!(set.len(), MANDY_PACK_ITEMS.len());
        assert!(MANDY_PACK_ITEMS.len() <= MAX_WANTED);
    }

}
