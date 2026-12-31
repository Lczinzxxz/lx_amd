//! Skin tone, the pure part of the game side: how the tone and warmth pair travel together, the amount a zone gets, the
//! entries the sorter adds, the places of our preset records and the rebuild rate limit. The memory work is `skin_tone.rs`.
//!
//! Ported from Modmee skin.inc (KLVS, Z-ROX), GPL-3.0-or-later (Modmee Character Editor 0.38.1): `sk_pair`, `sk_warm`,
//! `sk_tone`, `sk_zpack`, `sk_zone_tone`, the list edit of `sk_sort_inner`, the placing of `sk_register_block` and
//! `sk_limit`.

/// The game's zones of a skin: 0 head, 1 upper body, 2 lower body, 3 hair and the like, 4 arms and hands.
pub const ZONES: usize = 5;
/// 0 darker, 1 lighter.
pub const KINDS: usize = 2;
/// Our presets in one block: a darker and a lighter one for every zone.
pub const N: usize = ZONES * KINDS;
/// The zones we add to (hair, zone 3, went grey).
pub const ZONE_MASK: u32 = 0x17;
/// The game's second mode-4 slot (12 holds the flush, 13 the pigment).
pub const SLOT_PIGMENT: u8 = 13;
pub const SLOT_FLUSH: u8 = 12;
/// Melanin shift at 100 % toward lighter. The shader's whole axis is 0.5, but its lightest end is a ghost-white with
/// grey shading and no skin the title uses: the lightest swatch stays inside the natural range.
pub const D_MEL_LIGHT: f32 = 0.26;
/// Melanin shift at 100 % toward darker: the full axis flattens the shading, so it stops short of it.
pub const D_MEL_DARK: f32 = 0.34;
/// The melanin shift of a preset of one block: kind 0 darker, 1 lighter.
pub fn mel_shift(kind: usize) -> f32 {
    if kind == 1 { -D_MEL_LIGHT } else { D_MEL_DARK }
}
/// Flush shift of the warm block at 100 % (the sign says warm or cool).
pub const D_FLUSH: f32 = 0.15;

pub const PRE: usize = 0x58;
pub const REF: usize = 0x80;
pub const LAY: usize = 0x60;
pub const MAT: usize = 0xB0;

pub fn clamp100(v: i32) -> i32 {
    v.clamp(-100, 100)
}

/// Tone and warmth as one number, as the sorter's table keeps them (a plain tone still means neutral warmth).
pub fn pair(tone: i32, warmth: i32) -> i32 {
    clamp100(tone) + 256 * clamp100(warmth)
}

pub fn warm_of(pair: i32) -> i32 {
    let v = pair.clamp(-25700, 25700);
    (v + if v >= 0 { 128 } else { -128 }) / 256
}

pub fn tone_of(pair: i32) -> i32 {
    clamp100(pair - warm_of(pair) * 256)
}

/// The three zone amounts (head, upper body, lower body) in one number, a signed byte each.
pub fn zpack(z: [i32; 3]) -> i32 {
    let mut out = 0;
    for (i, v) in z.iter().enumerate() {
        out |= (clamp100(*v) & 0xFF) << (8 * i);
    }
    out
}

pub fn zof(packed: i32, i: usize) -> i32 {
    i32::from(((packed >> (8 * i)) & 0xFF) as u8 as i8)
}

pub fn zone_extra(zones: i32, zone: usize) -> i32 {
    if zones == 0 {
        return 0;
    }
    match zone {
        0 => zof(zones, 0),
        1 | 4 => zof(zones, 1),
        2 => zof(zones, 2),
        _ => 0,
    }
}

/// What a zone gets of the tone: the one tone plus a body correction (arms and body) plus the zone's own amount.
pub fn zone_tone(tone: i32, shift: i32, zone: usize, zones: i32) -> i32 {
    let t = if matches!(zone, 1 | 2 | 4) { tone + shift } else { tone };
    if zones != 0 || t != tone {
        clamp100(t + zone_extra(zones, zone))
    } else {
        tone
    }
}

/// Which of the two blocks an entry is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Tone,
    Warmth,
}

/// One entry the sorter adds: its zone, its block and its signed amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Add {
    pub zone: usize,
    pub channel: Channel,
    pub amount: i32,
}

/// Writes the entries for a pair and the zone amounts into a stack buffer (no heap allocation, safe on game threads).
/// Returns the number of entries written.
pub fn plan_into(pair_value: i32, shift: i32, zones: i32, mask: u32, out: &mut [Add; ZONES * 2]) -> usize {
    let (tone, warmth) = (tone_of(pair_value), warm_of(pair_value));
    let mut n = 0;
    for zone in 0..ZONES {
        if mask & (1 << zone) == 0 {
            continue;
        }
        let t = zone_tone(tone, shift, zone, zones);
        if t != 0 {
            out[n] = Add { zone, channel: Channel::Tone, amount: t };
            n += 1;
        }
        if warmth != 0 {
            out[n] = Add { zone, channel: Channel::Warmth, amount: warmth };
            n += 1;
        }
    }
    n
}

/// The entries for a pair and the zone amounts, zone by zone (tone, then warmth), for the zones in `mask`.
pub fn plan(pair_value: i32, shift: i32, zones: i32, mask: u32) -> Vec<Add> {
    let mut buf = [Add { zone: 0, channel: Channel::Tone, amount: 0 }; ZONES * 2];
    let n = plan_into(pair_value, shift, zones, mask, &mut buf);
    buf[..n].to_vec()
}

/// The index of an entry's preset in its block: darker is even, lighter odd.
pub fn preset_index(zone: usize, amount: i32) -> usize {
    zone * KINDS + usize::from(amount < 0)
}

/// Puts `adds` (hash, strength) ahead of the first `n0` entries of the two lists. The game pairs percents with presets
/// only when the lists are the same length: otherwise every preset gets 100 % first. `cap` is the room of the shorter
/// list; with too little the lists stay as they were and the result is `None`. Returns the new count.
pub fn insert_front(pres: &mut [u32], ops: &mut [u32], n0: usize, ops_count: usize, adds: &[(u32, u32)]) -> Option<usize> {
    let k = adds.len();
    let cap = pres.len().min(ops.len());
    if n0 > cap || k == 0 || k > cap - n0 {
        return None;
    }
    if ops_count != n0 {
        for o in ops.iter_mut().take(n0) {
            *o = 100;
        }
    }
    pres.copy_within(0..n0, k);
    ops.copy_within(0..n0, k);
    for (i, (h, a)) in adds.iter().enumerate() {
        pres[i] = *h;
        ops[i] = *a;
    }
    Some(n0 + k)
}

/// Where our preset records go: the first `k` with `base + k * PRE` at or after `from`, 8-aligned, with room for all of
/// them before `end` and an index that fits 32 bits. Returns (first record address, k).
pub fn place_records(base: usize, from: usize, end: usize) -> Option<(usize, usize)> {
    if from <= base {
        return None;
    }
    let mut k = (from - base + PRE - 1) / PRE;
    let mut first = base + k * PRE;
    for _ in 0..8 {
        if first & 7 == 0 {
            break;
        }
        k += 1;
        first = base + k * PRE;
    }
    (first & 7 == 0 && first + N * PRE <= end && (k + N) as u64 <= 0xFFFF_FFFF).then_some((first, k))
}

/// The most appearances rebuilt: one build every 0.12 s per appearance and the same tone at most 3 times in 10 s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Go {
    Now,
    Wait,
    GaveUp,
}

#[derive(Clone, Copy, Debug)]
pub struct Limit {
    pub app: usize,
    key: (i32, i32),
    n: u32,
    t0: f64,
    pub last: f64,
    pub said: bool,
}

impl Default for Limit {
    fn default() -> Limit {
        Limit { app: 0, key: (0, 0), n: 0, t0: 0.0, last: -1e9, said: false }
    }
}

pub struct Limits(pub [Limit; 48]);

impl Default for Limits {
    fn default() -> Limits {
        Limits([Limit::default(); 48])
    }
}

impl Limits {
    /// `key` is what was asked of the appearance (the pair and the zone amounts).
    pub fn check(&mut self, app: usize, key: (i32, i32), now: f64) -> Go {
        let at = match self.0.iter().position(|x| x.app == app) {
            Some(i) => i,
            None => {
                let i = (0..self.0.len()).min_by(|a, b| self.0[*a].last.total_cmp(&self.0[*b].last)).unwrap_or(0);
                self.0[i] = Limit { app, key, t0: now, ..Limit::default() };
                i
            }
        };
        let e = &mut self.0[at];
        if e.key != key || now - e.t0 > 10.0 {
            e.key = key;
            e.n = 0;
            e.t0 = now;
            e.said = false;
        }
        if now - e.last < 0.12 {
            return Go::Wait;
        }
        if e.n >= 3 {
            return Go::GaveUp;
        }
        e.n += 1;
        e.last = now;
        Go::Now
    }

    /// True once per appearance that was given up on (for one log line).
    pub fn first_giving_up(&mut self, app: usize) -> bool {
        match self.0.iter_mut().find(|x| x.app == app) {
            Some(e) if !e.said => {
                e.said = true;
                true
            }
            _ => false,
        }
    }
}

/// What the stacks of an appearance say about one zone: which of our entries stand there and whether they are what is wanted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ZoneSeen {
    pub tone: Option<i32>,
    pub warmth: Option<i32>,
    /// Two of ours of the same channel, or one in the wrong zone.
    pub wrong: bool,
}

/// Adds an entry of ours read from a zone's stack: `index` is its place in its block, `percent` its strength.
pub fn note_ours(seen: &mut ZoneSeen, zone: usize, channel: Channel, index: usize, percent: i32) {
    let v = if index % KINDS == 1 { -percent } else { percent };
    let slot = match channel {
        Channel::Tone => &mut seen.tone,
        Channel::Warmth => &mut seen.warmth,
    };
    if index / KINDS != zone || slot.is_some() {
        seen.wrong = true;
    }
    *slot = Some(v);
}

/// Whether the zone must be built again: what stands there is not what is wanted.
pub fn zone_dirty(seen: &ZoneSeen, want_tone: i32, want_warmth: i32) -> bool {
    seen.wrong || seen.tone.unwrap_or(0) != want_tone || seen.warmth.unwrap_or(0) != want_warmth
}

/// The first 64 KiB-aligned address from `start` in each gap between the sorted mapped `ranges` where `len` bytes fit,
/// the block ending at or below `limit`.
pub fn free_slots(ranges: &[(usize, usize)], start: usize, len: usize, limit: usize) -> impl Iterator<Item = usize> + '_ {
    let up = |a: usize| (a + 0xFFFF) & !0xFFFF;
    let mut cursor = up(start);
    let mut rest = ranges.iter().copied().skip_while(move |&(_, hi)| hi <= cursor).peekable();
    std::iter::from_fn(move || loop {
        let end = cursor.checked_add(len).filter(|&e| e <= limit)?;
        match rest.next() {
            Some((lo, hi)) if lo < end => cursor = cursor.max(up(hi)),
            Some((_, hi)) => {
                let at = cursor;
                cursor = cursor.max(up(hi));
                return Some(at);
            }
            None => {
                let at = cursor;
                cursor = usize::MAX - len;
                return Some(at);
            }
        }
    })
}

/// Addresses to ask the OS for a block of `len` bytes, 64 KiB apart from `start`, the block ending at or below
/// `limit`, at most `max` of them. A taken address is refused by the OS itself (no scan of the process's mappings).
pub fn slot_candidates(start: usize, len: usize, limit: usize, max: usize) -> impl Iterator<Item = usize> {
    let first = (start + 0xFFFF) & !0xFFFF;
    (0..max).map(move |i| first + i * 0x1_0000).take_while(move |&at| at.checked_add(len).is_some_and(|e| e <= limit))
}

/// The block holding one of our records: blocks start one guard page past a 64 KiB boundary and are 64 KiB long.
pub fn block_of_record(rec: usize, guard: usize) -> Option<usize> {
    Some((rec.checked_sub(guard)? & !0xFFFF) + guard)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slots_step_64k_and_stop_at_the_limit_and_blocks_are_found_from_a_record() {
        let got: Vec<usize> = slot_candidates(0x10_0001, 0x1_2000, 0x14_2000, 100).collect();
        assert_eq!(got, vec![0x11_0000, 0x12_0000, 0x13_0000]);
        assert_eq!(slot_candidates(0x10_0000, 0x1_0000, 0x90_0000, 2).count(), 2);
        assert_eq!(block_of_record(0x11_1000, 0x1000), Some(0x11_1000));
        assert_eq!(block_of_record(0x12_0FF8, 0x1000), Some(0x11_1000));
        assert_eq!(block_of_record(0x800, 0x1000), None);
    }

    #[test]
    fn free_slots_skip_every_mapped_range_and_stop_at_the_limit() {
        let ranges = [(0x10_0000, 0x20_0000), (0x21_0000, 0x40_0000), (0x60_0000, 0x70_0000)];
        let got: Vec<usize> = free_slots(&ranges, 0x10_0000, 0x2_0000, 0x80_0000).collect();
        assert_eq!(got, vec![0x40_0000, 0x70_0000]);
        assert_eq!(free_slots(&ranges, 0x10_0000, 0x2_0000, 0x40_0000).next(), None);
        assert_eq!(free_slots(&[], 0x10_0000, 0x1_0000, 0x20_0000).next(), Some(0x10_0000));
        assert_eq!(free_slots(&ranges, 0x30_0000, 0x1_0000, 0x90_0000).collect::<Vec<_>>(), vec![0x40_0000, 0x70_0000]);
    }

    #[test]
    fn melanin_shift_stays_inside_the_natural_range() {
        assert!(mel_shift(1) < 0.0 && mel_shift(0) > 0.0);
        assert!(-mel_shift(1) < 0.3 && mel_shift(0) < 0.4);
        assert!(-mel_shift(1) < 0.5 && mel_shift(0) < 0.5);
        // the lightest swatch (-60 %) moves less than a third of the axis
        assert!(0.6 * -mel_shift(1) < 0.5 / 3.0);
    }

    #[test]
    fn pair_round_trips() {
        for t in [-100, -37, 0, 5, 100] {
            for w in [-100, -9, 0, 64, 100] {
                let p = pair(t, w);
                assert_eq!((tone_of(p), warm_of(p)), (t, w), "{t} {w}");
            }
        }
        assert_eq!(pair(300, -300), 100 - 256 * 100);
    }

    #[test]
    fn zone_amounts_pack_and_add() {
        let z = zpack([10, -20, 100]);
        assert_eq!((zof(z, 0), zof(z, 1), zof(z, 2)), (10, -20, 100));
        assert_eq!(zone_tone(30, 0, 0, z), 40);
        assert_eq!(zone_tone(30, 0, 1, z), 10);
        assert_eq!(zone_tone(30, 0, 4, z), 10, "the arms follow the upper body");
        assert_eq!(zone_tone(30, 0, 2, z), 100, "clamped");
        assert_eq!(zone_tone(30, 0, 3, z), 30, "hair keeps the tone");
        assert_eq!(zone_tone(30, 0, 1, 0), 30);
        assert_eq!(zone_tone(30, 5, 0, 0), 30, "the body shift leaves the head");
        assert_eq!(zone_tone(30, 5, 2, 0), 35);
    }

    #[test]
    fn plan_skips_hair_and_zeros() {
        let v = plan(pair(40, 0), 0, 0, ZONE_MASK);
        assert_eq!(v.iter().map(|a| a.zone).collect::<Vec<_>>(), vec![0, 1, 2, 4]);
        assert!(v.iter().all(|a| a.channel == Channel::Tone && a.amount == 40));
        let w = plan(pair(0, -30), 0, 0, ZONE_MASK);
        assert!(w.iter().all(|a| a.channel == Channel::Warmth && a.amount == -30));
        // a zone whose amounts cancel gets no tone entry
        let z = zpack([-40, 0, 0]);
        assert!(plan(pair(40, 0), 0, z, ZONE_MASK).iter().all(|a| a.zone != 0));
        assert_eq!(preset_index(2, 10), 4);
        assert_eq!(preset_index(2, -10), 5);
    }

    #[test]
    fn insert_front_moves_the_games_and_pairs_percents() {
        let mut p = [7, 8, 9, 0, 0, 0];
        let mut o = [50, 60, 0, 0, 0, 0];
        // percent list shorter than the presets: the game's own get 100
        assert_eq!(insert_front(&mut p, &mut o, 3, 2, &[(1, 40), (2, 25)]), Some(5));
        assert_eq!(&p[..5], &[1, 2, 7, 8, 9]);
        assert_eq!(&o[..5], &[40, 25, 100, 100, 100]);
        // no room: nothing changes
        let mut p = [7, 8, 9];
        let mut o = [1, 2, 3];
        assert_eq!(insert_front(&mut p, &mut o, 3, 3, &[(1, 1)]), None);
        assert_eq!((p, o), ([7, 8, 9], [1, 2, 3]));
        // paired lists keep their percents
        let mut p = [7, 0, 0];
        let mut o = [50, 0, 0];
        assert_eq!(insert_front(&mut p, &mut o, 1, 1, &[(1, 40)]), Some(2));
        assert_eq!((p[1], o[1]), (7, 50));
    }

    #[test]
    fn records_are_index_aligned() {
        let base = 0x1000_0000usize;
        let (first, k) = place_records(base, base + 0x1234, base + 0x10000).unwrap();
        assert_eq!(first, base + k * PRE);
        assert!(first >= base + 0x1234 && first & 7 == 0);
        assert_eq!(place_records(base, base, base + 0x10000), None, "below the array");
        assert_eq!(place_records(base, base + 0x10, base + 0x10 + 5 * PRE), None, "no room");
        // a base that is not 8-aligned never gets an aligned place
        assert_eq!(place_records(base + 4, base + 0x100, base + 0x10000), None);
    }

    #[test]
    fn limiter_spaces_builds_and_gives_up() {
        let mut l = Limits::default();
        assert_eq!(l.check(1, (5, 0), 100.0), Go::Now);
        assert_eq!(l.check(1, (5, 0), 100.05), Go::Wait);
        assert_eq!(l.check(1, (5, 0), 100.2), Go::Now);
        assert_eq!(l.check(1, (5, 0), 100.4), Go::Now);
        assert_eq!(l.check(1, (5, 0), 100.6), Go::GaveUp);
        assert!(l.first_giving_up(1));
        assert!(!l.first_giving_up(1));
        // another request, or ten seconds on, start again
        assert_eq!(l.check(1, (6, 0), 100.8), Go::Now);
        assert_eq!(l.check(2, (5, 0), 100.8), Go::Now);
        assert_eq!(l.check(1, (6, 0), 111.0), Go::Now);
    }

    #[test]
    fn stack_reading_finds_wrong_entries() {
        let mut s = ZoneSeen::default();
        note_ours(&mut s, 1, Channel::Tone, preset_index(1, -30), 30);
        assert_eq!(s.tone, Some(-30));
        assert!(!zone_dirty(&s, -30, 0));
        assert!(zone_dirty(&s, 30, 0));
        assert!(zone_dirty(&s, -30, 10), "a warmth is missing");
        assert!(zone_dirty(&ZoneSeen::default(), 5, 0));
        assert!(!zone_dirty(&ZoneSeen::default(), 0, 0));
        note_ours(&mut s, 1, Channel::Tone, preset_index(1, 30), 30);
        assert!(s.wrong, "a duplicate");
        let mut t = ZoneSeen::default();
        note_ours(&mut t, 2, Channel::Tone, preset_index(1, 30), 30);
        assert!(t.wrong, "ours of another zone");
    }
}
