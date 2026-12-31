//! Story-body repair, the pure part: when the title equips a hollow story body (no eyes, head, torso or legs, only the
//! character's own remnants), which absent anatomy pieces to add on that exact actor. Nothing else changes: every worn
//! garment, variant and order is kept, and no stored wardrobe, selection or visibility flag is read or written here.
//!
//! Port of Modmee 0.41.1 `story_body.inc` (`hollow`, `fill` without a selected look, `inspect`, `own`, the 1.0.2.1 stock
//! tables) and `bed_body.inc` (restore only the absent anatomy), GPL-3.0-or-later. The caller reads the actor's worn
//! pairs, calls `missing_anatomy`, and dresses `worn + missing` through whatever path it already owns.
//!
//! Limit against Modmee: its `place()` also reads the live metaped slot of an unknown item; this module knows only the
//! story tables and the baked people lists, so an unknown foreign eyes piece is not seen (the head, torso and legs
//! checks, the other lead's pieces and two own remnants still gate the repair).

use cac_core::minor_facts::CHILD_ITEMS;
use cac_core::people_facts::{BODY_LOWER, BODY_UPPER, HEADS};

/// `joaat("player_lucia")`, `joaat("player_jason")` (as `player_wear_logic::CHAR_*`).
pub const CHAR_LUCIA: u32 = 0xD058_819F;
pub const CHAR_JASON: u32 = 0x072B_3FF4;
/// The base variant of an anatomy piece.
pub const BASE: u32 = 0x44e2_1c90;
/// Jason's eyes also come in these two variants.
const JASON_EYE_VARIANTS: [u32; 2] = [0x6fa3_4840, 0xb8cc_c339];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Face,
    Head,
    Upper,
    Lower,
    Hair,
    Colour,
    Other,
}

#[derive(Clone, Copy)]
struct Part {
    item: u32,
    place: Place,
    variant: u32,
}

/// Lucia's 1.0.2.1 fresh outfit, Modmee `story_body.inc` `lucia[]`.
const LUCIA: [Part; 25] = [
    Part { item: 0xadb206b7, place: Place::Other, variant: BASE },
    Part { item: 0x9b098d4e, place: Place::Face, variant: BASE },
    Part { item: 0x144e6ee3, place: Place::Head, variant: BASE },
    Part { item: 0x9a20772d, place: Place::Other, variant: BASE },
    Part { item: 0x343c3d48, place: Place::Other, variant: BASE },
    Part { item: 0x07d27af3, place: Place::Lower, variant: BASE },
    Part { item: 0x492eee75, place: Place::Upper, variant: BASE },
    Part { item: 0x2e50b2e8, place: Place::Other, variant: BASE },
    Part { item: 0x20b0fcc8, place: Place::Other, variant: BASE },
    Part { item: 0x117d2b10, place: Place::Other, variant: BASE },
    Part { item: 0x09ee558b, place: Place::Other, variant: BASE },
    Part { item: 0x3556a951, place: Place::Other, variant: BASE },
    Part { item: 0xc59b1098, place: Place::Other, variant: BASE },
    Part { item: 0x5305781b, place: Place::Other, variant: BASE },
    Part { item: 0x9d40f390, place: Place::Other, variant: BASE },
    Part { item: 0x776b20b8, place: Place::Other, variant: BASE },
    Part { item: 0x72c83830, place: Place::Other, variant: BASE },
    Part { item: 0x9df06b83, place: Place::Other, variant: BASE },
    Part { item: 0xc4a50ff5, place: Place::Other, variant: BASE },
    Part { item: 0x1058a252, place: Place::Other, variant: BASE },
    Part { item: 0x5ba5864b, place: Place::Other, variant: BASE },
    Part { item: 0x49400ca6, place: Place::Other, variant: BASE },
    Part { item: 0x446b58a5, place: Place::Other, variant: BASE },
    Part { item: 0x02b84ee7, place: Place::Hair, variant: BASE },
    Part { item: 0xafa8b4c2, place: Place::Colour, variant: BASE },
];

/// Jason's 1.0.2.1 fresh outfit, Modmee `story_body.inc` `jason[]`.
const JASON: [Part; 32] = [
    Part { item: 0x6324c736, place: Place::Hair, variant: BASE },
    Part { item: 0x025f155a, place: Place::Other, variant: BASE },
    Part { item: 0x5d08bce5, place: Place::Other, variant: BASE },
    Part { item: 0xc8c73da0, place: Place::Other, variant: BASE },
    Part { item: 0xbf43d9dd, place: Place::Other, variant: BASE },
    Part { item: 0x90355d25, place: Place::Face, variant: BASE },
    Part { item: 0x9bb292b4, place: Place::Other, variant: BASE },
    Part { item: 0x1ffa54dc, place: Place::Head, variant: BASE },
    Part { item: 0xb9bab173, place: Place::Upper, variant: BASE },
    Part { item: 0x25789079, place: Place::Lower, variant: BASE },
    Part { item: 0xb543c553, place: Place::Other, variant: BASE },
    Part { item: 0x32fe9e34, place: Place::Other, variant: BASE },
    Part { item: 0xb2024167, place: Place::Other, variant: BASE },
    Part { item: 0x8595c4c1, place: Place::Other, variant: BASE },
    Part { item: 0xbdbfef4d, place: Place::Other, variant: BASE },
    Part { item: 0xbb795106, place: Place::Other, variant: BASE },
    Part { item: 0x38c92bd2, place: Place::Other, variant: BASE },
    Part { item: 0xaf03009b, place: Place::Other, variant: BASE },
    Part { item: 0xaf85056d, place: Place::Other, variant: BASE },
    Part { item: 0x9b355f82, place: Place::Other, variant: BASE },
    Part { item: 0x0a10293e, place: Place::Other, variant: BASE },
    Part { item: 0x97cea2b6, place: Place::Other, variant: BASE },
    Part { item: 0x55a08b23, place: Place::Other, variant: BASE },
    Part { item: 0x879757f2, place: Place::Other, variant: BASE },
    Part { item: 0x1aa4451f, place: Place::Other, variant: BASE },
    Part { item: 0x404369b4, place: Place::Other, variant: BASE },
    Part { item: 0x4763f298, place: Place::Other, variant: BASE },
    Part { item: 0x7d49e472, place: Place::Other, variant: 0x339ebdba },
    Part { item: 0x76978833, place: Place::Other, variant: BASE },
    Part { item: 0x8580b9d6, place: Place::Other, variant: BASE },
    Part { item: 0xca00e972, place: Place::Colour, variant: BASE },
    Part { item: 0xb0d52151, place: Place::Other, variant: BASE },
];

fn table(who: u32) -> Option<&'static [Part]> {
    match who {
        CHAR_LUCIA => Some(&LUCIA),
        CHAR_JASON => Some(&JASON),
        _ => None,
    }
}

/// Lucia's own brows, lashes, and the two tints that come with them. No menu row offers the first two.
const LUCIAS_FACE: [u32; 4] = [0x2e50_b2e8, 0x5305_781b, 0x776b_20b8, 0x72c8_3830];
const LUCIAS_HEAD: u32 = 0x144e_6ee3;
/// The worn slots of a head (as `fitness`).
const HEAD_SLOTS: [u32; 3] = [0x378a_d10c, 0xc43c_d230, 0x6132_6bc9];

pub fn lucias_brows_or_lashes(item: u32) -> bool {
    LUCIAS_FACE[..2].contains(&item)
}

/// Saves exist in which another character's outfit holds Lucia's brows and lashes (hairs across the cheeks). Each of
/// `LUCIAS_FACE` on a head not hers gives way to what belongs there: what `pieces` has in that slot besides, then what
/// the player chose (`chosen`), then what the first of `looks` with the same head wears there, which may be nothing.
/// Jason's stock look is always the last of them. A head none of them has: left as it is. True when `pieces` changed.
pub fn right_face(pieces: &mut Vec<(u32, u32)>, chosen: &[(u32, u32)], looks: &[Vec<(u32, u32)>], slot: &dyn Fn(u32) -> Option<u32>) -> bool {
    if !pieces.iter().any(|p| lucias_brows_or_lashes(p.0)) {
        return false;
    }
    let is_head = |i: u32| slot(i).is_some_and(|s| HEAD_SLOTS.contains(&s));
    let Some(head) = pieces.iter().map(|p| p.0).find(|&i| is_head(i)).filter(|&h| h != LUCIAS_HEAD) else { return false };
    let stock: Vec<(u32, u32)> = JASON.iter().map(|p| (p.item, p.variant)).collect();
    // a look that has her brows too says nothing about the right ones
    let own = looks.iter().chain([&stock]).find(|l| l.iter().any(|p| p.0 == head) && !l.iter().any(|p| lucias_brows_or_lashes(p.0)));
    let before = pieces.clone();
    for hers in LUCIAS_FACE {
        let (Some(at), Some(place)) = (pieces.iter().position(|p| p.0 == hers), slot(hers)) else { continue };
        let there = |l: &[(u32, u32)]| l.iter().copied().find(|p| p.0 != hers && slot(p.0) == Some(place));
        if there(pieces).is_some() {
            pieces.remove(at);
            continue;
        }
        match (there(chosen), own) {
            (Some(p), _) => pieces[at] = p,
            (None, Some(own)) => match own.iter().copied().find(|p| slot(p.0) == Some(place)) {
                Some(p) => pieces[at] = p,
                None => drop(pieces.remove(at)),
            },
            (None, None) => {}
        }
    }
    *pieces != before
}

fn is_child(item: u32) -> bool {
    CHILD_ITEMS.binary_search(&item).is_ok()
}

fn baked_body(item: u32) -> bool {
    HEADS.binary_search(&item).is_ok() || BODY_UPPER.binary_search(&item).is_ok() || BODY_LOWER.binary_search(&item).is_ok()
}

/// A piece that is the body itself, whatever any learnt table says: the story tables' eyes, head, torso and legs, and
/// the baked head and body lists (Modmee `story_body::essential(place(h))` in `creator.inc` pg_cls).
pub fn is_anatomy(item: u32) -> bool {
    baked_body(item) || matches!(place(item), Place::Face | Place::Head | Place::Upper | Place::Lower)
}

/// The place of an item: the story tables first (the story heads are not in the baked head list), then the baked lists.
fn place(item: u32) -> Place {
    for p in LUCIA.iter().chain(JASON.iter()) {
        if p.item == item {
            return p.place;
        }
    }
    if item == 0xc3705dc9 {
        return Place::Hair; // the fresh editor Lucia also uses this cut
    }
    if HEADS.binary_search(&item).is_ok() {
        Place::Head
    } else if BODY_UPPER.binary_search(&item).is_ok() {
        Place::Upper
    } else if BODY_LOWER.binary_search(&item).is_ok() {
        Place::Lower
    } else {
        Place::Other
    }
}

#[derive(Default)]
struct Seen {
    f: Option<(u32, u32)>,
    h: Option<(u32, u32)>,
    u: Option<(u32, u32)>,
    l: Option<(u32, u32)>,
    has_lucia: bool,
    has_jason: bool,
}

impl Seen {
    /// The other lead's anatomy or identity pieces are on the row: a switch read, not this actor's own look.
    fn mixed(&self, who: u32) -> bool {
        (who == CHAR_LUCIA && self.has_jason) || (who == CHAR_JASON && self.has_lucia)
    }
}

/// The torso and the legs among `items`.
pub fn torso_and_legs(items: &[u32]) -> (Option<u32>, Option<u32>) {
    let last = |want: Place| items.iter().copied().filter(|&i| i != 0 && place(i) == want).last();
    (last(Place::Upper), last(Place::Lower))
}

fn part_at(parts: &[Part], want: Place) -> Option<u32> {
    parts.iter().find(|p| p.place == want).map(|p| p.item)
}

/// Whether a row of lead `who` holds somebody else's body: another head, or eyes, torso, legs, brows or lashes of the
/// other lead, or `others_eyes`. A piece that is only absent does not count (`missing_anatomy` puts those back).
pub fn anothers_body(who: u32, items: &[u32], others_eyes: &dyn Fn(u32) -> bool) -> bool {
    let (Some(own), Some(other)) = (table(who), table(if who == CHAR_LUCIA { CHAR_JASON } else { CHAR_LUCIA })) else { return false };
    let part = |parts: &[Part], i: u32| parts.iter().any(|p| p.item == i && matches!(p.place, Place::Face | Place::Head | Place::Upper | Place::Lower));
    items.iter().any(|&i| {
        !part(own, i) && (part(other, i) || place(i) == Place::Head || (who == CHAR_JASON && lucias_brows_or_lashes(i)) || others_eyes(i))
    })
}

/// A lead's whole fresh outfit, (item, variant).
pub fn fresh_outfit(who: u32) -> Vec<(u32, u32)> {
    table(who).unwrap_or_default().iter().map(|p| (p.item, p.variant)).collect()
}

/// The torso and legs that belong to a lead's own head.
pub fn own_body_of_head(head: u32) -> Option<(u32, Option<u32>)> {
    let own = [&LUCIA[..], &JASON[..]].into_iter().find(|t| part_at(t, Place::Head) == Some(head))?;
    Some((part_at(own, Place::Upper)?, part_at(own, Place::Lower)))
}

/// Whether `torso` is a lead's own.
pub fn is_leads_torso(torso: u32) -> bool {
    own_legs_of_torso(torso).is_some()
}

/// The legs of the lead whose torso this is.
pub fn own_legs_of_torso(torso: u32) -> Option<u32> {
    let own = [&LUCIA[..], &JASON[..]].into_iter().find(|t| part_at(t, Place::Upper) == Some(torso))?;
    part_at(own, Place::Lower)
}

/// The title's slots of a torso and of legs (`bodyuppers`, `bodylowers`).
const TORSO_SLOT: u32 = 0x3817_131d;
const LEGS_SLOT: u32 = 0x4492_5bfd;
/// `fullbody` and the other forms of the three: a body made another way, which lacks nothing.
const OTHER_BODY_SLOTS: [u32; 7] = [0xAC82_AD6B, 0x20AA_FA4D, 0x5E03_C64B, 0xCFDF_F07D, 0x4B89_4C48, 0x71D8_70AD, 0xA684_DF51];
/// Two people whose own outfit has a torso and no legs, with the legs every other body with that torso has (Modmee
/// `story_body.inc` `complete_lower`).
const LEGS_OF: [(u32, u32); 2] = [(0x7333_67a8, 0x53a7_5c53), (0x8c35_2341, 0x6326_fdcb)];

/// The torso or the legs `items` lack while they have the other of the two, None when nothing is missing or nobody knows
/// what belongs there. A lead's own half first, then that of the first of `looks` holding the half that is there. No
/// outfit of the title's has one without the other: a piece whose files were late is silently left off a dress.
pub fn missing_half(items: &[u32], slot: &dyn Fn(u32) -> Option<u32>, looks: &[&[u32]]) -> Option<u32> {
    let have = lone_half(items, slot)?;
    let want = if half(have, slot) == Some(Place::Upper) { Place::Lower } else { Place::Upper };
    let leads = [&LUCIA[..], &JASON[..]].into_iter().find(|t| t.iter().any(|p| p.item == have)).and_then(|t| part_at(t, want));
    leads
        .or_else(|| looks.iter().filter(|l| l.contains(&have)).find_map(|l| find_half(l, want, slot)))
        .or_else(|| LEGS_OF.iter().find(|p| want == Place::Lower && p.0 == have).map(|p| p.1))
        .filter(|&i| !is_child(i))
}

/// Whether an item is a torso or legs: the tables first, then the slot it is worn in.
fn half(item: u32, slot: &dyn Fn(u32) -> Option<u32>) -> Option<Place> {
    match place(item) {
        p @ (Place::Upper | Place::Lower) => Some(p),
        Place::Other => match slot(item)? {
            TORSO_SLOT => Some(Place::Upper),
            LEGS_SLOT => Some(Place::Lower),
            _ => None,
        },
        _ => None,
    }
}

fn find_half(items: &[u32], want: Place, slot: &dyn Fn(u32) -> Option<u32>) -> Option<u32> {
    items.iter().copied().find(|&i| i != 0 && half(i, slot) == Some(want))
}

/// The torso worn without legs, or the legs worn without a torso.
pub fn lone_half(items: &[u32], slot: &dyn Fn(u32) -> Option<u32>) -> Option<u32> {
    let have = match (find_half(items, Place::Upper, slot), find_half(items, Place::Lower, slot)) {
        (Some(one), None) | (None, Some(one)) => one,
        _ => return None,
    };
    (!items.iter().any(|&i| slot(i).is_some_and(|s| OTHER_BODY_SLOTS.contains(&s)))).then_some(have)
}

/// Both halves are in a worn list of (item, slot).
pub fn is_whole(worn: &[(u32, u32)]) -> bool {
    let items: Vec<u32> = worn.iter().map(|p| p.0).collect();
    let slot = |i: u32| worn.iter().find(|p| p.0 == i).map(|p| p.1);
    find_half(&items, Place::Upper, &slot).is_some() && find_half(&items, Place::Lower, &slot).is_some()
}

/// Whether an outfit has a body to show: a torso and legs, anybody's, or a body made another way.
pub fn shows_body(items: &[u32], slot: &dyn Fn(u32) -> Option<u32>) -> bool {
    (find_half(items, Place::Upper, slot).is_some() && find_half(items, Place::Lower, slot).is_some())
        || items.iter().any(|&i| slot(i).is_some_and(|s| OTHER_BODY_SLOTS.contains(&s)))
}

fn identity_piece(parts: &[Part], item: u32) -> bool {
    parts.iter().any(|p| p.item == item && p.place != Place::Hair && p.place != Place::Colour)
}

fn inspect(items: &[(u32, u32)]) -> Seen {
    let mut s = Seen::default();
    for &(item, var) in items {
        s.has_lucia |= identity_piece(&LUCIA, item);
        s.has_jason |= identity_piece(&JASON, item);
        match place(item) {
            Place::Face => s.f = Some((item, var)),
            Place::Head => s.h = Some((item, var)),
            Place::Upper => s.u = Some((item, var)),
            Place::Lower => s.l = Some((item, var)),
            _ => {}
        }
    }
    s
}

/// The character's own pieces that are neither anatomy nor salon choices (teeth, join, brows, shape and so on).
fn own_marks(parts: &[Part], items: &[(u32, u32)]) -> usize {
    parts
        .iter()
        .filter(|p| !matches!(p.place, Place::Face | Place::Head | Place::Upper | Place::Lower | Place::Hair | Place::Colour))
        .filter(|p| items.iter().any(|i| i.0 == p.item))
        .count()
}

/// A story outfit the game left without its anatomy: no head, torso or legs, and no eyes (or the character's own),
/// with at least two of the character's own non-anatomy pieces and nothing of the other lead. Refused: a list under 8
/// or over 255 pieces (streaming, or not a story row), an empty or child item, any piece the baked people lists know
/// as a head, torso or legs, a foreign eyes piece. Port of Modmee `story_body::hollow` (without the selected look).
pub fn hollow(who: u32, items: &[(u32, u32)]) -> bool {
    let Some(parts) = table(who) else { return false };
    if items.len() < 8 || items.len() > 255 {
        return false;
    }
    if items.iter().any(|&(i, _)| i == 0 || is_child(i) || baked_body(i)) {
        return false;
    }
    let s = inspect(items);
    if s.mixed(who) || s.h.is_some() || s.u.is_some() || s.l.is_some() {
        return false;
    }
    if let Some((f, v)) = s.f {
        let own = if who == CHAR_LUCIA {
            (f, v) == (0x9b09_8d4e, BASE)
        } else {
            f == 0x9035_5d25 && (v == BASE || JASON_EYE_VARIANTS.contains(&v))
        };
        if !own {
            return false;
        }
    }
    own_marks(parts, items) >= 2
}

/// The pieces to add to a hollow row: the stock pieces of the places it lacks (eyes, head, torso, legs), in stock-table
/// order. Empty when the row is not hollow or the result would not be this character's whole body. Port of Modmee
/// `story_body::fill` without a selected look and `bed_body.inc` (only absent anatomy, on that exact actor).
pub fn missing_anatomy(who: u32, items: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let Some(parts) = table(who) else { return Vec::new() };
    if !hollow(who, items) {
        return Vec::new();
    }
    let s = inspect(items);
    let mut out = Vec::new();
    for p in parts {
        let have = match p.place {
            Place::Face => s.f.is_some(),
            Place::Head => s.h.is_some(),
            Place::Upper => s.u.is_some(),
            Place::Lower => s.l.is_some(),
            _ => continue,
        };
        if !have {
            out.push((p.item, p.variant));
        }
    }
    let mut all = items.to_vec();
    all.extend_from_slice(&out);
    let t = inspect(&all);
    let whole = t.f.is_some() && t.h.is_some() && t.u.is_some() && t.l.is_some() && !t.mixed(who);
    if out.is_empty() || !whole || all.len() > 255 {
        return Vec::new();
    }
    out
}

/// Which story character a hollow row is: the one whose own pieces it holds (`hollow` needs two of them and nothing of
/// the other lead), so a row never reads as both.
pub fn who_of(items: &[(u32, u32)]) -> Option<u32> {
    [CHAR_LUCIA, CHAR_JASON].into_iter().find(|w| hollow(*w, items))
}

/// `story_body_repair = on|off` in the render config; on when the line is missing or not understood.
pub fn repair_enabled(cfg: &str) -> bool {
    let mut on = true;
    for line in cfg.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case("story_body_repair") {
            on = !v.trim().eq_ignore_ascii_case("off");
        }
    }
    on
}

/// A hash of the row (order-blind): one hollow episode is one actor with one row hash.
pub fn row_hash(items: &[(u32, u32)]) -> u64 {
    let mut v = items.to_vec();
    v.sort_unstable();
    v.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &(i, w)| (h ^ (u64::from(i) << 32 | u64::from(w))).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Applies of one hollow episode at most (the first and two retries), as Modmee re-reads what is shown, discards and
/// retries (`dressgate.inc` 2576-2600) but never without end.
pub const MAX_TRIES: u8 = 3;
/// Wait before the retry after apply number `n` (1-based), ms: backs off.
pub fn backoff_ms(n: u8) -> u64 {
    1_500u64 << n.saturating_sub(1).min(4)
}

/// What the repair of one actor slot remembers: the row hash tried, how many applies it had, when the next retry is
/// due. A row that is no longer hollow (the game dressed the body, or the repair took) ends the episode.
#[derive(Default)]
pub struct Episode {
    hash: Option<u64>,
    tries: u8,
    retry_at: u64,
}

impl Episode {
    /// `hollow_row`: the actor's row when it is hollow, else None. True: repair it now (counts as one apply).
    pub fn should_repair(&mut self, hollow_row: Option<&[(u32, u32)]>, now: u64) -> bool {
        let Some(row) = hollow_row else {
            *self = Episode::default();
            return false;
        };
        let h = row_hash(row);
        if self.hash != Some(h) {
            *self = Episode { hash: Some(h), ..Episode::default() };
        }
        if self.tries >= MAX_TRIES || now < self.retry_at {
            return false;
        }
        self.tries += 1;
        self.retry_at = now + backoff_ms(self.tries);
        true
    }

    /// The row read back after an apply: still hollow keeps the episode (and its count) on that row, whole ends it.
    pub fn read_back(&mut self, hollow_row: Option<&[(u32, u32)]>) {
        match hollow_row {
            None => *self = Episode::default(),
            Some(r) => self.hash = Some(row_hash(r)),
        }
    }
}

/// One log line for the repair of `who`: what was found and added.
pub fn log_line(who: &str, worn: usize, added: &[(u32, u32)]) -> String {
    let ids: Vec<String> = added.iter().map(|(i, v)| format!("{i:08x}/{v:08x}")).collect();
    format!("story body: {who} without a whole body ({worn} worn), adding absent anatomy {}", ids.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stock(who: u32, skip: &[Place]) -> Vec<(u32, u32)> {
        table(who).unwrap().iter().filter(|p| !skip.contains(&p.place)).map(|p| (p.item, p.variant)).collect()
    }
    const ANATOMY: [Place; 4] = [Place::Face, Place::Head, Place::Upper, Place::Lower];

    /// A player as Mandy: an outfit from the wardrobe with her body in it held 25 of her look's 39 pieces, since most of
    /// the others are that look's clothes, and was taken for one without a body.
    #[test]
    fn an_outfit_with_other_clothes_still_shows_its_body() {
        const HEAD: u32 = 0xda41_b1ae;
        const TORSO: u32 = 0x806b_7d17;
        const LEGS: u32 = 0x2d33_8191;
        const CLOTHES: [u32; 4] = [0x6df7_6a12, 0x92d3_d2bd, 0xe675_6d72, 0x4110_2f7b];
        let none = |_: u32| None;
        let with = |body: &[u32]| [body, &CLOTHES].concat();
        assert!(shows_body(&with(&[HEAD, TORSO, LEGS]), &none));
        assert!(!shows_body(&with(&[HEAD]), &none), "floating clothes");
        assert!(!shows_body(&with(&[HEAD, TORSO]), &none));
        assert!(!shows_body(&with(&[HEAD, LEGS]), &none));
        // a body nobody has listed, by its slots
        assert!(shows_body(&with(&[0xA1, 0xA2]), &|i| match i {
            0xA1 => Some(TORSO_SLOT),
            0xA2 => Some(LEGS_SLOT),
            _ => None,
        }));
        assert!(shows_body(&with(&[0xA3]), &|i| (i == 0xA3).then_some(OTHER_BODY_SLOTS[0])), "one piece for all of it");
    }

    #[test]
    fn a_save_with_two_bodies_in_it_is_told_from_a_leads_own() {
        const SHIRT: u32 = 0x1234_5678;
        const EYES: u32 = 0x2345_6789;
        let eyes = |i: u32| i == EYES;
        for (who, other) in [(CHAR_JASON, CHAR_LUCIA), (CHAR_LUCIA, CHAR_JASON)] {
            let own: Vec<u32> = fresh_outfit(who).iter().map(|p| p.0).collect();
            assert!(!anothers_body(who, &own, &eyes));
            assert!(!anothers_body(who, &[&own[..], &[SHIRT]].concat(), &eyes), "other clothes are the player's choice");
            assert!(!anothers_body(who, &own[..own.len() / 3], &eyes), "absent pieces are not another's");
            for place in [Place::Face, Place::Head, Place::Upper, Place::Lower] {
                let theirs = part_at(table(other).unwrap(), place).unwrap();
                assert!(anothers_body(who, &[&own[..], &[theirs]].concat(), &eyes), "{theirs:08x}");
            }
            assert!(anothers_body(who, &[&own[..], &[HEADS[0]]].concat(), &eyes), "a passer-by's head");
            assert!(anothers_body(who, &[&own[..], &[EYES]].concat(), &eyes));
        }
        let jason: Vec<u32> = fresh_outfit(CHAR_JASON).iter().map(|p| p.0).collect();
        assert!(anothers_body(CHAR_JASON, &[&jason[..], &LUCIAS_FACE[..1]].concat(), &eyes), "her brows on him");
    }

    #[test]
    fn half_a_body_gets_its_other_half() {
        const TORSO: u32 = 0x492e_ee75;
        const LEGS: u32 = 0x07d2_7af3;
        const SHORTS: u32 = 0x1234_5678;
        let none = |_: u32| None;
        assert_eq!(missing_half(&[TORSO, SHORTS], &none, &[]), Some(LEGS), "Lucia in shorts without her legs");
        assert_eq!(missing_half(&[SHORTS, LEGS], &none, &[]), Some(TORSO));
        assert_eq!(missing_half(&[TORSO, LEGS, SHORTS], &none, &[]), None, "whole");
        assert_eq!(missing_half(&[SHORTS], &none, &[]), None, "no body at all is `hollow`'s");

        // another person: from a look that has the half that is there
        let slot = |i: u32| match i {
            0xA1 => Some(TORSO_SLOT),
            0xA2 | 0xB2 => Some(LEGS_SLOT),
            0xF0 => Some(OTHER_BODY_SLOTS[0]),
            _ => None,
        };
        let looks: [&[u32]; 3] = [&[0xB1, 0xB2], &[0xA1, SHORTS], &[0xA1, 0xA2]];
        assert_eq!(missing_half(&[0xA1, SHORTS], &slot, &looks), Some(0xA2));
        assert_eq!(missing_half(&[0xA1, SHORTS], &slot, &looks[..2]), None, "nobody knows");
        assert_eq!(missing_half(&[0xA1, 0xA2], &slot, &looks), None);
        assert_eq!(missing_half(&[0xA1, 0xF0], &slot, &looks), None, "a body in one piece");
        assert_eq!(missing_half(&[LEGS_OF[0].0], &none, &[]), Some(LEGS_OF[0].1));
        assert!(is_whole(&[(0xA1, TORSO_SLOT), (0xA2, LEGS_SLOT)]) && !is_whole(&[(TORSO, TORSO_SLOT), (SHORTS, 7)]));
    }

    #[test]
    fn brows_and_lashes_follow_the_head() {
        const HIS: [u32; 4] = [0x025f_155a, 0x5d08_bce5, 0xbdbf_ef4d, 0x1aa4_451f];
        const JASONS_HEAD: u32 = 0x1ffa_54dc;
        const RONNYS: [(u32, u32); 3] = [(0xA0, BASE), (0xA1, 5), (0xA2, 6)]; // head, brows, lashes; no tints
        let slot = |i: u32| {
            let face = LUCIAS_FACE.iter().position(|&f| f == i).or(HIS.iter().position(|&f| f == i));
            match i {
                JASONS_HEAD | LUCIAS_HEAD | 0xA0 | 0xC0 => Some(HEAD_SLOTS[0]),
                0xA1 | 0xB1 => Some(1),
                0xA2 => Some(2),
                _ => face.map(|n| n as u32 + 1),
            }
        };
        let hers = || LUCIAS_FACE.map(|i| (i, BASE));
        let own = stock(CHAR_JASON, &[]);
        let body: Vec<_> = own.iter().copied().filter(|p| !HIS.contains(&p.0)).collect();
        let on = |head: &[(u32, u32)]| head.iter().copied().chain(hers()).collect::<Vec<_>>();
        let sorted = |mut v: Vec<(u32, u32)>| {
            v.sort_unstable();
            v
        };

        let mut fine = own.clone();
        assert!(!right_face(&mut fine, &[(0xB1, 7)], &[], &slot), "his own face stays");
        let mut wrong = on(&body);
        assert!(right_face(&mut wrong, &[], &[], &slot));
        assert_eq!(sorted(wrong), sorted(own.clone()));
        let mut both = on(&own);
        assert!(right_face(&mut both, &[], &[], &slot));
        assert_eq!(both, own);

        let mut chosen = on(&body);
        assert!(right_face(&mut chosen, &[(0xB1, 7)], &[], &slot));
        assert!(chosen.contains(&(0xB1, 7)) && !chosen.iter().any(|p| p.0 == HIS[0]), "the brows chosen, in their colour");
        assert!(chosen.contains(&(HIS[1], BASE)), "his own lashes with them");

        // the look he had before, unless it is damaged as well
        let had: Vec<_> = body.iter().copied().chain([(0xB1, 3)]).collect();
        let mut before = on(&body);
        assert!(right_face(&mut before, &[], &[on(&body), had], &slot));
        assert!(before.contains(&(0xB1, 3)));

        let mut ronny = on(&RONNYS[..1]);
        assert!(right_face(&mut ronny, &[], &[own.clone(), RONNYS.to_vec()], &slot));
        assert_eq!(ronny, RONNYS, "another head gets its own, and no tints it never had");
        let mut unknown = on(&[(0xC0, BASE)]);
        assert!(!right_face(&mut unknown, &[], &[own.clone()], &slot), "nothing known of that head");
        let mut lucia = on(&[(LUCIAS_HEAD, BASE)]);
        assert!(!right_face(&mut lucia, &[], &[own], &slot));
    }

    #[test]
    fn hollow_lucia_gets_her_four_pieces_and_nothing_else() {
        let row = stock(CHAR_LUCIA, &ANATOMY);
        assert!(hollow(CHAR_LUCIA, &row));
        let add = missing_anatomy(CHAR_LUCIA, &row);
        assert_eq!(add, vec![(0x9b09_8d4e, BASE), (0x144e_6ee3, BASE), (0x07d2_7af3, BASE), (0x492e_ee75, BASE)]);
    }

    #[test]
    fn hollow_jason_gets_his_four_pieces() {
        let row = stock(CHAR_JASON, &ANATOMY);
        let add = missing_anatomy(CHAR_JASON, &row);
        let ids: Vec<u32> = add.iter().map(|a| a.0).collect();
        assert_eq!(ids, vec![0x9035_5d25, 0x1ffa_54dc, 0xb9ba_b173, 0x2578_9079]);
    }

    #[test]
    fn whole_body_or_partial_body_is_left_alone() {
        assert!(missing_anatomy(CHAR_LUCIA, &stock(CHAR_LUCIA, &[])).is_empty());
        // a bare head keeps its torso and legs: only the head is absent here, still not "hollow" (head piece is a story head)
        let mut row = stock(CHAR_LUCIA, &[Place::Head, Place::Upper, Place::Lower, Place::Face]);
        row.push((0x144e_6ee3, BASE));
        assert!(!hollow(CHAR_LUCIA, &row));
    }

    #[test]
    fn eyes_present_are_kept_and_not_added_twice() {
        let row = stock(CHAR_LUCIA, &[Place::Head, Place::Upper, Place::Lower]);
        let add = missing_anatomy(CHAR_LUCIA, &row);
        assert_eq!(add.len(), 3);
        assert!(add.iter().all(|a| a.0 != 0x9b09_8d4e));
    }

    #[test]
    fn worn_garments_do_not_block_and_are_not_returned() {
        let mut row = stock(CHAR_LUCIA, &ANATOMY);
        row.push((0x1234_5678, 0x1111_1111));
        let add = missing_anatomy(CHAR_LUCIA, &row);
        assert_eq!(add.len(), 4);
        assert!(!add.iter().any(|a| a.0 == 0x1234_5678));
    }

    #[test]
    fn other_lead_foreign_eyes_short_row_and_child_refuse() {
        let mut row = stock(CHAR_LUCIA, &ANATOMY);
        row.push((0x1ffa_54dc, BASE)); // Jason's head on Lucia
        assert!(!hollow(CHAR_LUCIA, &row));
        let mut row = stock(CHAR_LUCIA, &ANATOMY);
        row.push((0x9035_5d25, BASE)); // Jason's eyes
        assert!(!hollow(CHAR_LUCIA, &row));
        let mut row = stock(CHAR_LUCIA, &ANATOMY);
        row.push((0x9b09_8d4e, 0x6fa3_4840)); // her eyes, wrong variant
        assert!(!hollow(CHAR_LUCIA, &row));
        assert!(!hollow(CHAR_LUCIA, &stock(CHAR_LUCIA, &ANATOMY)[..7]));
        let mut row = stock(CHAR_LUCIA, &ANATOMY);
        row.push((CHILD_ITEMS[0], BASE));
        assert!(!hollow(CHAR_LUCIA, &row));
        let mut row = stock(CHAR_LUCIA, &ANATOMY);
        row.push((0, 0));
        assert!(!hollow(CHAR_LUCIA, &row));
    }

    #[test]
    fn a_baked_torso_means_not_hollow_and_a_non_story_actor_is_refused() {
        let mut row = stock(CHAR_JASON, &ANATOMY);
        row.push((BODY_UPPER[0], BASE));
        assert!(!hollow(CHAR_JASON, &row));
        assert!(!hollow(0x1234_5678, &stock(CHAR_JASON, &ANATOMY)));
        assert!(missing_anatomy(0x1234_5678, &stock(CHAR_JASON, &ANATOMY)).is_empty());
    }

    #[test]
    fn jason_eye_variants_and_two_remnants_are_required() {
        let mut row = stock(CHAR_JASON, &ANATOMY);
        row.push((0x9035_5d25, 0x6fa3_4840));
        assert!(hollow(CHAR_JASON, &row));
        let few: Vec<(u32, u32)> = (0..9).map(|i| (0x7000_0000 + i, BASE)).chain([(0x025f_155a, BASE)]).collect();
        assert!(!hollow(CHAR_JASON, &few), "one own remnant is not enough");
    }

    #[test]
    fn story_heads_are_story_places_not_baked() {
        for h in [0x144e_6ee3u32, 0x1ffa_54dc] {
            assert!(!baked_body(h));
            assert_eq!(place(h), Place::Head);
        }
    }

    #[test]
    fn log_line_names_the_character() {
        assert!(log_line("player", 12, &[(1, 2)]).contains("player without a whole body (12 worn)"));
    }

    #[test]
    fn episode_repairs_until_the_row_changes_or_clears() {
        let row = stock(CHAR_LUCIA, &ANATOMY);
        let mut e = Episode::default();
        assert!(e.should_repair(Some(&row), 0));
        assert!(!e.should_repair(Some(&row), 10), "no retry storm");
        let mut other = row.clone();
        other.reverse();
        assert!(!e.should_repair(Some(&other), 20), "order does not make a new episode");
        other.push((0x1234_5678, 1));
        assert!(e.should_repair(Some(&other), 30), "a changed hollow row is a new episode");
        assert!(!e.should_repair(None, 40));
        assert!(e.should_repair(Some(&row), 50), "after the body was whole, a new hollow is a new episode");
    }

    #[test]
    fn failed_apply_is_retried_with_backoff_three_times_at_most() {
        let row = stock(CHAR_LUCIA, &ANATOMY);
        let mut e = Episode::default();
        assert!(e.should_repair(Some(&row), 0));
        e.read_back(Some(&row));
        assert!(!e.should_repair(Some(&row), backoff_ms(1) - 1), "too early");
        assert!(e.should_repair(Some(&row), backoff_ms(1)), "retry 1");
        let t2 = backoff_ms(1) + backoff_ms(2);
        assert!(backoff_ms(2) > backoff_ms(1));
        assert!(!e.should_repair(Some(&row), t2 - 1));
        assert!(e.should_repair(Some(&row), t2), "retry 2");
        assert!(!e.should_repair(Some(&row), 10_000_000), "no fourth apply");
        e.read_back(None);
        assert!(e.should_repair(Some(&row), 10_000_001), "healed then hollow again is new");
    }

    #[test]
    fn read_back_still_hollow_keeps_the_count_on_the_new_row() {
        let row = stock(CHAR_LUCIA, &ANATOMY);
        let mut part = row.clone();
        part.push((0x1234_5678, 1));
        let mut e = Episode::default();
        assert!(e.should_repair(Some(&row), 0));
        e.read_back(Some(&part));
        assert!(!e.should_repair(Some(&part), 1), "counted, backing off");
        assert!(e.should_repair(Some(&part), backoff_ms(1)));
    }

    #[test]
    fn who_of_and_switch() {
        assert_eq!(who_of(&stock(CHAR_JASON, &ANATOMY)), Some(CHAR_JASON));
        assert_eq!(who_of(&stock(CHAR_LUCIA, &ANATOMY)), Some(CHAR_LUCIA));
        assert_eq!(who_of(&stock(CHAR_LUCIA, &[])), None);
        assert!(repair_enabled(""));
        assert!(repair_enabled("story_body_repair = maybe"));
        assert!(!repair_enabled("Story_Body_Repair = off # x"));
        assert!(repair_enabled("story_body_repair = off\nstory_body_repair = on"));
    }
}
