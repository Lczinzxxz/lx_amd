//! Wear on the player: the pure part (host-tested through `dll/probe-pure`, `#[path]` include). Which owned wardrobe
//! items come off and which go on so the player's inventory wardrobe matches the menu's base look, how an inventory
//! record reads, and which wardrobe belongs to the played character. The game calls are in `player_wear.rs`.
//!
//! Method: Kerosene (THIRD-PARTY, MIT, Copyright 2026 ACDevkit and the Kerosene contributors; see NOTICE.md),
//! `src/wardrobe.cpp` `load`, `applyList`, `isBody` (issue #13: the body item is never taken off), `Rec`.

/// The body items every story wardrobe holds (Kerosene kMale / kFemale). Never taken off, never put on, never counted.
pub const BODY_MALE: u32 = 0x28B9_713F;
pub const BODY_FEMALE: u32 = 0xF318_83A7;
/// Inventory tree items and slot (Kerosene kCharacterItem, kWardrobeItem, kWardrobeSlot).
pub const CHARACTER_ITEM: u32 = 0x4F31_C2D3;
pub const WARDROBE_ITEM: u32 = 0x350B_CC77;
pub const WARDROBE_SLOT: u32 = 0x3DAB_BFA7;
/// VI_GET_PERSCHAR_CHARACTER_HASH answers for Lucia (Kerosene kLucia); anything else is Jason.
pub const CHAR_LUCIA: u32 = 0xD058_819F;
pub const CHAR_JASON: u32 = 0x072B_3FF4;
/// Size of the record INVENTORY_GET_INVENTORY_ITEM fills (Kerosene `Rec`, 128 bytes, 16-aligned).
pub const REC_SIZE: usize = 128;

pub fn is_body(item: u32) -> bool {
    item == BODY_MALE || item == BODY_FEMALE
}

/// One inventory record (Kerosene `Rec`): +0x00 GUID (16), +0x10 item, +0x14 parent GUID (16), +0x24 slot,
/// +0x28 worn flag, +0x38 child count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rec {
    pub guid: [u64; 2],
    pub item: u32,
    pub parent: [u64; 2],
    pub slot: u32,
    pub worn: bool,
    pub kids: u32,
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

impl Rec {
    pub fn parse(b: &[u8; REC_SIZE]) -> Rec {
        Rec {
            guid: [u64_at(b, 0), u64_at(b, 8)],
            item: u32_at(b, 0x10),
            // the parent GUID starts at +0x14 (not 8-aligned): two unaligned reads
            parent: [u64_at(b, 0x14), u64_at(b, 0x1C)],
            slot: u32_at(b, 0x24),
            worn: b[0x28] != 0,
            kids: u32_at(b, 0x38),
        }
    }

    /// Kerosene `hasParent`: any of the four parent words is set.
    pub fn has_parent(&self) -> bool {
        self.parent != [0, 0]
    }
}

/// An item in the character's wardrobe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owned {
    pub item: u32,
    pub worn: bool,
    pub guid: [u64; 2],
}

/// One character wardrobe found under the inventory root: whose body it holds (`Some(true)` male) and its items.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wardrobe {
    pub male: Option<bool>,
    pub items: Vec<Owned>,
}

impl Wardrobe {
    /// The body item decides whose wardrobe it is (Kerosene `load`).
    pub fn from_items(items: Vec<Owned>) -> Wardrobe {
        let mut male = None;
        for o in &items {
            if o.item == BODY_MALE {
                male = Some(true);
            }
            if o.item == BODY_FEMALE {
                male = Some(false);
            }
        }
        Wardrobe { male, items }
    }
}

/// Whose wardrobe the played character uses: Lucia's for her character hash, Jason's otherwise (Kerosene `load`).
pub fn male_of_character(char_hash: u32) -> bool {
    char_hash != CHAR_LUCIA
}

/// The wardrobe whose body matches; the first one when none does (Kerosene `load`: `best = 0`). None when empty.
pub fn pick_wardrobe(found: &[Wardrobe], male: bool) -> Option<usize> {
    if found.is_empty() {
        return None;
    }
    Some(found.iter().position(|w| w.male == Some(male)).unwrap_or(0))
}

/// The owned copy of `item` that counts: the worn one, else the first (Kerosene `owned`).
pub fn owned_of(items: &[Owned], item: u32) -> Option<usize> {
    let mut first = None;
    for (i, o) in items.iter().enumerate() {
        if o.item == item {
            if o.worn {
                return Some(i);
            }
            first.get_or_insert(i);
        }
    }
    first
}

/// What Wear does to the wardrobe.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Indices into the wardrobe's items: worn, catalog, not body, not in the look: unequipped.
    pub off: Vec<usize>,
    /// Indices into the wardrobe's items: in the look, owned, not worn yet: equipped.
    pub on: Vec<usize>,
    /// Look pieces (catalog, not body) the wardrobe does not hold: they can only go on the live look (not persistent).
    pub not_owned: Vec<u32>,
    /// Look pieces worn already (nothing to do).
    pub already: Vec<u32>,
    /// Look pieces outside the Villain Wear catalog (the adult wardrobe): never equipped, never taken off.
    pub not_catalog: Vec<u32>,
    /// Worn wardrobe pieces the look lacks but that stay on: the look holds live-only pieces (`not_owned`,
    /// `not_catalog`), and the title rebuilds the player from the wardrobe (menu close, a mask taken off in its item
    /// menu); taken off, the player came back nude (owner 12-13). The live look still shows the look.
    pub kept_on: Vec<usize>,
}

/// Why Wear refuses before any call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refuse {
    /// The look holds no catalog piece: wearing it would only take clothes off.
    EmptyLook,
}

/// The diff from the wardrobe as it is to the look (Kerosene `applyList`, 1:1): what the look does not have comes off
/// (only catalog pieces, never the body item), what it has goes on. `in_catalog` is the Villain Wear catalog.
pub fn plan(items: &[Owned], look: &[u32], in_catalog: &dyn Fn(u32) -> bool) -> Result<Plan, Refuse> {
    plan_with(items, look, in_catalog, &|_| false, false)
}

/// `plan`; `undress` (Take Off Everything / Stay Undressed): a look without any catalog piece is fine, and what the look
/// lacks comes off whatever else the look holds (no `kept_on`). `unlisted`: clothing by its slot that the catalog does
/// not have; it comes off too, and is never put on.
pub fn plan_with(items: &[Owned], look: &[u32], in_catalog: &dyn Fn(u32) -> bool, unlisted: &dyn Fn(u32) -> bool, undress: bool) -> Result<Plan, Refuse> {
    let mut want: Vec<u32> = Vec::new();
    let mut p = Plan::default();
    for &id in look {
        if id == 0 || is_body(id) || want.contains(&id) || p.not_catalog.contains(&id) {
            continue;
        }
        if in_catalog(id) {
            want.push(id);
        } else {
            p.not_catalog.push(id);
        }
    }
    if want.is_empty() && !undress {
        return Err(Refuse::EmptyLook);
    }
    for (i, o) in items.iter().enumerate() {
        if o.worn && !is_body(o.item) && !want.contains(&o.item) && (in_catalog(o.item) || (unlisted(o.item) && !look.contains(&o.item))) {
            p.off.push(i);
        }
    }
    for &id in &want {
        match owned_of(items, id) {
            None => p.not_owned.push(id),
            Some(i) if items[i].worn => p.already.push(id),
            Some(i) => p.on.push(i),
        }
    }
    // Only hold back wardrobe unequips when the look contains live-only CLOTHING (unowned wardrobe items or unlisted
    // clothing items); non-clothing anatomy/head/hair items in `not_catalog` must not block unequipping old clothes.
    let has_unlisted_clothing = p.not_catalog.iter().any(|&id| unlisted(id));
    if !undress && (!p.not_owned.is_empty() || has_unlisted_clothing) {
        p.kept_on = std::mem::take(&mut p.off);
    }
    Ok(p)
}

/// The equip calls that put a wardrobe back after `calls` ran (a refused all-or-nothing look): each call that went
/// through, reversed and in reverse order (what went on comes off first). Calls whose piece is in `failed` changed
/// nothing and are left out.
pub fn undo_calls(calls: &[(usize, bool)], before: &[Owned], failed: &[u32]) -> Vec<(usize, bool)> {
    calls.iter().rev().filter(|&&(i, _)| before.get(i).is_some_and(|o| !failed.contains(&o.item))).map(|&(i, on)| (i, !on)).collect()
}

/// After the equips: the pieces whose worn flag is not what the plan asked (re-read wardrobe). `(stayed_on, not_on)`:
/// pieces that should have come off and are still worn; pieces that should be on and are not.
pub fn refused(before: &[Owned], p: &Plan, after: &[Owned]) -> (Vec<u32>, Vec<u32>) {
    let worn_now = |item: u32| after.iter().any(|o| o.item == item && o.worn);
    let stayed: Vec<u32> = p.off.iter().map(|&i| before[i].item).filter(|&it| worn_now(it)).collect();
    let not_on: Vec<u32> = p.on.iter().map(|&i| before[i].item).filter(|&it| !worn_now(it)).collect();
    (stayed, not_on)
}

/// The requested live pairs split into those the ped's worn list shows (on) and the rest (not on), Modmee dressgate
/// observe. An unreadable or empty worn list confirms nothing: unsure means not published.
pub fn confirm_worn(pairs: &[(u32, u32)], worn: Option<&[u32]>) -> (Vec<(u32, u32)>, Vec<u32>) {
    let Some(w) = worn.filter(|w| !w.is_empty()) else {
        return (Vec::new(), pairs.iter().map(|p| p.0).collect());
    };
    let (on, off): (Vec<_>, Vec<_>) = pairs.iter().copied().partition(|p| w.contains(&p.0));
    (on, off.into_iter().map(|p| p.0).collect())
}

/// The file beside the DLL that keeps a character's original look (Modmee orig.inc `modmee_original_*.txt`).
pub fn original_file(key: u64) -> String {
    format!("villain-wear-original-{key:016x}.txt")
}

/// One line, `item:slot` hex pairs.
pub fn encode_original(slots: &[(u32, u32)]) -> String {
    let mut t = String::from("# Villain Wear: this character as the title had them, for Restore (delete this file to have it taken again)\n");
    t.push_str(&slots.iter().map(|(i, c)| format!("{i:08x}:{c:08x}")).collect::<Vec<_>>().join(" "));
    t.push('\n');
    t
}

/// The kept look, or `None` when it is not a whole outfit: Modmee's `orig_parse` (under 5 pieces is no outfit, at most
/// 300) plus the anatomy check (a head slot and 4 pieces), so a file never holds a headless or bodiless look.
pub fn parse_original(text: &str) -> Option<Vec<(u32, u32)>> {
    let line = text.lines().find(|l| !l.trim_start().starts_with('#') && !l.trim().is_empty())?;
    let mut v = Vec::new();
    for w in line.split_whitespace().take(301) {
        let (i, c) = w.split_once(':')?;
        let (i, c) = (u32::from_str_radix(i, 16).ok()?, u32::from_str_radix(c, 16).ok()?);
        if i != 0 {
            v.push((i, c));
        }
    }
    (v.len() >= 5 && v.len() <= 300 && crate::fitness::has_valid_anatomy(&v)).then_some(v)
}

/// A saved outfit on the body that wears it: `look`, and of `worn` (item, slot) each piece in a `body` slot the look
/// brings nothing for (a saved outfit is kept without the head, skin and body of the character it was saved on).
pub fn on_worn_body(look: &[u32], worn: &[(u32, u32)], body: impl Fn(u32) -> bool, slot_of: impl Fn(u32) -> Option<u32>) -> Vec<u32> {
    let brought: Vec<u32> = look.iter().filter_map(|&i| worn.iter().find(|w| w.0 == i).map(|w| w.1).or_else(|| slot_of(i))).collect();
    let mut out = look.to_vec();
    for &(item, slot) in worn {
        if item != 0 && body(slot) && !brought.contains(&slot) && !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// The look for the live apply: no zero ids, no repeats, sorted (the collection takes it as it is).
pub fn live_look(look: &[u32]) -> Vec<u32> {
    let mut v: Vec<u32> = look.iter().copied().filter(|i| *i != 0).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Whether the live player should be dressed with the saved eye colour's private eye child without the menu (owner
/// 12-17: the title loaded Lucia with stock brown eyes until the menu opened). Pure.
#[derive(Clone, Copy, Debug, Default)]
pub struct LiveEye {
    pub global_scope: bool,
    pub tex_enabled: bool,
    /// `EYE_ON`: the book holds a colour for the live model.
    pub eye_on: bool,
    pub menu_open: bool,
    pub job_busy: bool,
    pub model: u64,
    /// The model this was last started for (0: none since the last load).
    pub done_for: u64,
    /// `add_items` still has an eye child queued, not yet created.
    pub wants_pending: bool,
    /// A guard (loading, cutscene, fade, switch, dead) is up.
    pub blocked: bool,
    pub wears_child: bool,
}

pub fn live_eye_dress_due(s: &LiveEye) -> bool {
    !s.global_scope
        && s.tex_enabled
        && s.eye_on
        && !s.menu_open
        && !s.job_busy
        && s.model != 0
        && s.done_for != s.model
        && !s.wants_pending
        && !s.blocked
        && !s.wears_child
}

/// How a save files clothes under its wardrobe: every item in one slot, or each under its metaped category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotRule {
    Fixed(u32),
    ByCategory,
}

/// The slot rule read off the clothes already in the wardrobe: `(slot, metaped category)` of up to 24 of its
/// non-body items. Two thirds or more filed under their own category: by category; else the most common slot;
/// `WARDROBE_SLOT` when nothing was read (Bandaid 0.0.3 handoff, iteration 4: saves differ between ports).
pub fn infer_slot(samples: &[(u32, Option<u32>)]) -> SlotRule {
    let samples = &samples[..samples.len().min(24)];
    if samples.is_empty() {
        return SlotRule::Fixed(WARDROBE_SLOT);
    }
    let by_cat = samples.iter().filter(|(s, c)| *c == Some(*s)).count();
    if samples.len() >= 3 && by_cat * 3 >= samples.len() * 2 {
        return SlotRule::ByCategory;
    }
    let mut counts: Vec<(u32, usize)> = Vec::new();
    for (s, _) in samples {
        match counts.iter_mut().find(|(k, _)| k == s) {
            Some(e) => e.1 += 1,
            None => counts.push((*s, 1)),
        }
    }
    // first of the most common: ties go to the one seen first
    let best = counts.iter().fold((WARDROBE_SLOT, 0), |b, &(k, n)| if n > b.1 { (k, n) } else { b });
    SlotRule::Fixed(best.0)
}

/// The slot a new item goes in under `rule`; `WARDROBE_SLOT` when its category is unknown.
pub fn slot_for(rule: SlotRule, cat: Option<u32>) -> u32 {
    match rule {
        SlotRule::Fixed(s) => s,
        SlotRule::ByCategory => cat.unwrap_or(WARDROBE_SLOT),
    }
}

/// Pieces Wear may add to the wardrobe: not owned, stock game items only (`safe`: not Villain Wear's own items, not
/// an add-on's), no body item, each once, at most 24.
pub fn unlockable(not_owned: &[u32], safe: impl Fn(u32) -> bool) -> Vec<u32> {
    let mut v: Vec<u32> = Vec::new();
    for &i in not_owned {
        if i != 0 && !is_body(i) && safe(i) && !v.contains(&i) {
            v.push(i);
        }
    }
    v.truncate(24);
    v
}

/// File beside the DLL that persists each lead's chosen hairstyle across game restarts (barber/hair items are not
/// stored under `WARDROBE_ITEM`, so a restart reverts to the save's hair unless re-applied at load).
pub const HAIRSTYLE_FILE: &str = "villain-wear-hairstyle.txt";

/// Parses `villain-wear-hairstyle.txt`: `<model_hex> <item_hex> <var_hex>` per line (at most 8 entries).
pub fn parse_hairstyles(text: &str) -> Vec<(u64, u32, u32)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut it = line.split_whitespace();
        let (Some(m), Some(i), Some(v)) = (it.next(), it.next(), it.next()) else { continue };
        let (Ok(model), Ok(item), Ok(var)) = (
            u64::from_str_radix(m.trim_start_matches("0x"), 16),
            u32::from_str_radix(i.trim_start_matches("0x"), 16),
            u32::from_str_radix(v.trim_start_matches("0x"), 16),
        ) else {
            continue;
        };
        if model != 0 && item != 0 && !out.iter().any(|&(k, _, _)| k == model) && out.len() < 8 {
            out.push((model, item, var));
        }
    }
    out
}

/// Encodes per-lead persisted hairstyles for `villain-wear-hairstyle.txt`.
pub fn encode_hairstyles(entries: &[(u64, u32, u32)]) -> String {
    let mut out = String::from("# Villain Wear: persisted hairstyle per lead (re-applied at load)\n");
    for &(model, item, var) in entries {
        out.push_str(&format!("{model:016x} {item:08x} {var:08x}\n"));
    }
    out
}

/// Updates or removes `model`'s saved hairstyle entry; returns true if `entries` changed.
pub fn set_hairstyle_entry(entries: &mut Vec<(u64, u32, u32)>, model: u64, pick: Option<(u32, u32)>) -> bool {
    if model == 0 {
        return false;
    }
    match pick {
        Some((item, var)) if item != 0 => {
            if let Some(e) = entries.iter_mut().find(|(m, _, _)| *m == model) {
                if e.1 == item && e.2 == var {
                    return false;
                }
                e.1 = item;
                e.2 = var;
                true
            } else {
                {
                    if entries.len() >= 8 {
                        entries.remove(0); // the oldest gives way
                    }
                    entries.push((model, item, var));
                }
                true
            }
        }
        _ => {
            let before = entries.len();
            entries.retain(|(m, _, _)| *m != model);
            entries.len() != before
        }
    }
}

/// Replaces any existing hairstyle in `worn` with `hair_item`, keeping every other piece intact.
pub fn replace_hairstyle(worn: &[u32], hair_item: u32, is_hair: impl Fn(u32) -> bool) -> Vec<u32> {
    let mut v: Vec<u32> = worn.iter().copied().filter(|&i| i != 0 && !is_hair(i)).collect();
    if hair_item != 0 {
        v.push(hair_item);
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// The pick a barber's or mirror's choice took the place of, with whose it was (the lead, the character they play as):
/// back when they leave without buying.
#[derive(Clone, Debug, Default)]
pub struct BarberPick(Option<((usize, u64), Option<(u32, u32)>)>);

impl BarberPick {
    pub const fn new() -> Self {
        BarberPick(None)
    }

    /// `who`'s saved pick and what the title shows as `chosen` for them now: the pick to save instead, if any.
    pub fn step(&mut self, who: (usize, u64), saved: Option<(u32, u32)>, chosen: Option<(u32, u32)>) -> Option<Option<(u32, u32)>> {
        match chosen {
            Some(_) if saved != chosen => {
                if self.0.is_none_or(|b| b.0 != who) {
                    self.0 = Some((who, saved));
                }
                Some(chosen)
            }
            Some(_) => None,
            None => self.0.take_if(|b| b.0 == who).map(|b| b.1),
        }
    }

    /// The choice stands: nothing to go back to.
    pub fn keep(&mut self) {
        self.0 = None;
    }
}

/// What became of the hairstyle picked in the menu, from what the live player wears now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HairSeen {
    /// Nothing to do: it is on, or nothing changed since the last look.
    Same,
    /// The title dressed the player with its own hair (a hat, a mask, another outfit): the picked one goes back on.
    TitleDressed,
    /// Only the hair changed (a barber, a mirror), be it to the lead's own: that one stays.
    Haircut,
}

/// Dresses in a row that may put the picked hairstyle back before it is seen worn again.
pub const HAIR_PUT_BACKS: u8 = 3;
/// Looks in a row without the hairstyle that was asked for before it is asked for again.
const HAIR_MISSED_LOOKS: u8 = 4;

/// Watches the picked hairstyle on the live player. A title dress and a haircut both show another hairstyle; the clothes
/// tell them apart (9070xt 12-23: a hat or another outfit was read as a haircut, and the picked hair forgotten).
#[derive(Clone, Debug, Default)]
pub struct HairWatch {
    /// The lead model the rest is about.
    pub model: u64,
    /// The title's own hairstyle of this lead, as last seen without a pick (0: not seen).
    pub own: u32,
    /// The picked hairstyle was seen worn since the last dress.
    on: bool,
    hair: u32,
    clothes: Vec<u32>,
    put_back: u8,
    /// The pick was asked for and not seen worn since, and for how many looks.
    asked: bool,
    missed: u8,
    /// The last look had the clothes of the one before it.
    still: bool,
    /// The worn hair's slot words and its variant when they were last read.
    words: Option<[u32; 8]>,
    var: Option<u32>,
    /// The pick is worn in a headwear variant, and was seen so under headwear.
    tucked: bool,
    under: bool,
}

impl HairWatch {
    /// A pick just worn over `before` (the hairstyle until then; `last_pick`: the pick until then).
    pub fn picked(&mut self, model: u64, pick: u32, before: Option<u32>, last_pick: Option<u32>) {
        if self.model != model {
            *self = HairWatch { model, ..Default::default() };
        }
        if let Some(b) = before.filter(|&b| b != 0 && b != pick && Some(b) != last_pick) {
            self.own = b;
        }
        self.on = true;
        self.hair = pick;
        self.clothes.clear();
        self.put_back = 0;
        (self.asked, self.missed) = (false, 0);
        (self.words, self.var) = (None, None);
        (self.tucked, self.under) = (false, false);
    }

    /// The pick is about to go on at a load, over the title's `hair`.
    pub fn at_load(&mut self, model: u64, hair: Option<u32>, clothes: Vec<u32>) {
        *self = HairWatch { model, own: hair.unwrap_or(0), hair: hair.unwrap_or(0), clothes, put_back: 1, asked: true, ..Default::default() };
    }

    /// The pick is not on although it was asked for: again after a few looks, never for ever.
    fn missed(&mut self, clothes: Vec<u32>) -> HairSeen {
        self.missed += 1;
        if self.missed < HAIR_MISSED_LOOKS {
            return HairSeen::Same;
        }
        self.clothes = clothes;
        self.missed = 0;
        self.asked = self.put_back < HAIR_PUT_BACKS;
        if !self.asked {
            return HairSeen::Same;
        }
        self.put_back += 1;
        HairSeen::TitleDressed
    }

    /// One look at the live player: the hairstyle worn (None: none), whether something on the head hides it (`covered`),
    /// and the clothes with headwear.
    pub fn see(&mut self, pick: u32, hair: Option<u32>, covered: bool, mut clothes: Vec<u32>, is_headwear: &dyn Fn(u32) -> bool) -> HairSeen {
        clothes.sort_unstable();
        let Some(hair) = hair.filter(|&h| h != 0) else {
            if covered {
                (self.clothes, self.missed) = (clothes, 0);
                return HairSeen::Same;
            }
            // no hair and nothing over it: chosen at a barber with the same clothes on, else lost in a dress or a load.
            // The clothes of the last look stay, so the lead's own hair coming next is not read as a haircut.
            let lost = self.asked || (self.put_back < HAIR_PUT_BACKS && self.clothes != clothes);
            return if lost { self.missed(clothes) } else { HairSeen::Same };
        };
        if hair == pick {
            self.still = self.clothes == clothes;
            self.under |= covered;
            (self.on, self.hair, self.clothes, self.put_back) = (true, hair, clothes, 0);
            (self.asked, self.missed) = (false, 0);
            return HairSeen::Same;
        }
        // a barber may take a hat off: that alone is no title dress
        let dressed = !self.clothes.is_empty()
            && (clothes.iter().any(|i| !self.clothes.contains(i)) || self.clothes.iter().any(|&i| !clothes.contains(&i) && !is_headwear(i)));
        if self.asked && !dressed {
            self.hair = hair;
            return self.missed(clothes);
        }
        let new_hair = self.hair != hair;
        let was_on = std::mem::take(&mut self.on);
        self.hair = hair;
        let before = std::mem::replace(&mut self.clothes, clothes);
        if !new_hair && !dressed {
            return HairSeen::Same;
        }
        // the lead's own hair as a hat comes off is the title's; with the same clothes on it was chosen
        if dressed || (hair == self.own && before != self.clothes) {
            self.missed = 0;
            self.asked = self.put_back < HAIR_PUT_BACKS;
            if !self.asked {
                return HairSeen::Same;
            }
            self.put_back += 1;
            return HairSeen::TitleDressed;
        }
        if was_on { HairSeen::Haircut } else { HairSeen::Same }
    }

    /// After `see` found the pick worn: the variant it was given at a mirror or barber since, to keep as the pick's.
    /// `read` is asked only when the hair's slot changed. A headwear variant is not a choice.
    pub fn restyled(&mut self, words: [u32; 8], read: impl FnOnce() -> Option<u32>) -> Option<u32> {
        if !self.on || self.words == Some(words) {
            return None;
        }
        let var = read().filter(|&v| v != 0)?;
        self.words = Some(words);
        self.tucked = cac_core::styles::is_headwear_hair_var(var);
        if self.tucked {
            return None;
        }
        let last = self.var.replace(var);
        (self.still && last.is_some_and(|l| l != var)).then_some(var)
    }

    /// After `restyled`: the headwear is off and the title left the pick tucked. Said once, after a look of waiting for
    /// the title to let it down. Hair tucked by something else (a hood) was never seen under headwear and stays.
    pub fn left_tucked(&mut self, covered: bool) -> bool {
        if covered || !self.still {
            return false;
        }
        let left = self.tucked && self.under;
        self.under = false;
        self.tucked &= !left;
        left
    }
}

/// Whether a request or a running Wear is still for the character played now (0: that model was not read).
pub fn same_character(asked_for: u64, played: u64) -> bool {
    asked_for == 0 || played == 0 || asked_for == played
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_round_trips_and_needs_anatomy() {
        let ok = [(1, 0x378A_D10C), (2, 5), (3, 6), (4, 7), (5, 8)];
        let t = encode_original(&ok);
        assert_eq!(parse_original(&t), Some(ok.to_vec()));
        // no head slot, too few pieces, garbage
        assert_eq!(parse_original(&encode_original(&[(1, 1), (2, 2), (3, 3), (4, 4), (5, 5)])), None);
        assert_eq!(parse_original(&encode_original(&ok[..4])), None);
        assert_eq!(parse_original("# x\nnot a look\n"), None);
        assert_eq!(parse_original(""), None);
    }

    #[test]
    fn original_file_is_per_key() {
        assert_ne!(original_file(1), original_file(2));
    }

    #[test]
    fn confirm_worn_splits_on_and_not_on() {
        let pairs = [(1, 10), (2, 20), (3, 30)];
        let (on, off) = confirm_worn(&pairs, Some(&[1, 3, 9]));
        assert_eq!(on, vec![(1, 10), (3, 30)]);
        assert_eq!(off, vec![2]);
    }

    #[test]
    fn confirm_worn_unreadable_confirms_nothing() {
        let pairs = [(1, 10)];
        assert_eq!(confirm_worn(&pairs, None), (vec![], vec![1]));
        assert_eq!(confirm_worn(&pairs, Some(&[])), (vec![], vec![1]));
    }

    #[test]
    fn slot_rule_from_existing_clothes() {
        assert_eq!(infer_slot(&[]), SlotRule::Fixed(WARDROBE_SLOT));
        assert_eq!(infer_slot(&[(1, Some(1)), (2, Some(2)), (3, Some(3))]), SlotRule::ByCategory);
        assert_eq!(infer_slot(&[(7, Some(1)), (7, Some(2)), (9, Some(3))]), SlotRule::Fixed(7));
        assert_eq!(infer_slot(&[(1, Some(1)), (7, Some(2))]), SlotRule::Fixed(1), "two samples never read as by-category");
        assert_eq!(slot_for(SlotRule::ByCategory, Some(5)), 5);
        assert_eq!(slot_for(SlotRule::ByCategory, None), WARDROBE_SLOT);
        assert_eq!(slot_for(SlotRule::Fixed(7), Some(5)), 7);
    }

    #[test]
    fn unlockable_keeps_stock_items_once() {
        let v = unlockable(&[5, BODY_MALE, 5, 0, 6, 0xFFFB_3001], |i| i != 0xFFFB_3001);
        assert_eq!(v, vec![5, 6]);
    }

    fn o(item: u32, worn: bool) -> Owned {
        Owned { item, worn, guid: [u64::from(item), 1] }
    }

    fn cat(id: u32) -> bool {
        id < 0x1000 // the test catalog: small ids
    }

    #[test]
    fn undo_reverses_each_call_that_went_through_in_reverse_order() {
        let before = vec![o(0xa, true), o(0xb, false), o(0xc, false)];
        // took a off, put b and c on; c's equip failed (changed nothing)
        let calls = vec![(0, false), (1, true), (2, true)];
        assert_eq!(undo_calls(&calls, &before, &[0xc]), vec![(1, false), (0, true)]);
        assert!(undo_calls(&[], &before, &[]).is_empty());
        // an index outside the wardrobe read is never called
        assert_eq!(undo_calls(&[(7, true), (1, true)], &before, &[]), vec![(1, false)]);
    }

    #[test]
    fn diff_takes_off_what_the_look_lacks_and_puts_on_what_it_has() {
        let w = vec![o(BODY_MALE, true), o(1, true), o(2, true), o(3, false), o(4, false)];
        let p = plan(&w, &[2, 3], &cat).unwrap();
        assert_eq!(p.off, vec![1], "1 is worn and not in the look");
        let p = plan(&w, &[2, 3, 5], &cat).unwrap();
        assert!(p.off.is_empty() && p.kept_on == vec![1], "a live-only piece (5): the wardrobe keeps its clothes on");
        assert_eq!(p.on, vec![3], "3 is owned and not worn");
        assert_eq!(p.already, vec![2]);
        assert_eq!(p.not_owned, vec![5], "5 is not in the wardrobe: live look only");
        assert!(p.not_catalog.is_empty());
    }

    #[test]
    fn body_item_is_never_taken_off_or_put_on() {
        // Kerosene issue #13: the body item is in the wardrobe and worn; a look without it must not remove it
        for body in [BODY_MALE, BODY_FEMALE] {
            let w = vec![o(body, true), o(7, true), o(8, false)];
            let p = plan(&w, &[8], &|_| true).unwrap();
            assert!(p.off.iter().all(|&i| !is_body(w[i].item)), "body sent for removal");
            assert_eq!(p.off, vec![1]);
            // a look holding the body item does not equip it either
            let w = vec![o(body, false), o(7, false)];
            let p = plan(&w, &[body, 7], &|_| true).unwrap();
            assert_eq!(p.on, vec![1]);
            assert!(!p.not_owned.contains(&body) && !p.already.contains(&body));
        }
    }

    #[test]
    fn pieces_outside_the_catalog_are_left_alone() {
        // a worn head or skin piece the catalog does not list stays on; a look piece outside the catalog is not equipped
        let w = vec![o(0x5000, true), o(1, true), o(0x6000, false)];
        let p = plan(&w, &[1, 0x6000], &cat).unwrap();
        assert!(p.off.is_empty(), "{p:?}");
        assert!(p.on.is_empty());
        assert_eq!(p.not_catalog, vec![0x6000]);
        assert_eq!(p.already, vec![1]);
    }

    #[test]
    fn clothing_the_catalog_does_not_list_comes_off_with_its_outfit() {
        // 0x5000 a head, 0x5001 the lamp of the last outfit
        let w = vec![o(0x5000, true), o(0x5001, true), o(1, true), o(2, true), o(3, false)];
        let lamp = |i: u32| i == 0x5001;
        assert_eq!(plan_with(&w, &[1, 2], &cat, &lamp, false).unwrap().off, vec![1]);
        assert_eq!(plan_with(&w, &[], &cat, &lamp, true).unwrap().off, vec![1, 2, 3]);
        // Non-clothing anatomy (0x5000) in `look` must NOT block unequipping old owned clothes (2).
        let p = plan_with(&w, &[0x5000, 1, 3], &cat, &lamp, false).unwrap();
        assert_eq!(p.off, vec![1, 3], "old shirt (2) and lamp still unequip alongside head 0x5000: {p:?}");
        assert!(p.kept_on.is_empty());
        // Unlisted live-only clothing (0x5001) in `look` DOES keep old wardrobe clothes in `kept_on` to avoid nudity.
        let p = plan_with(&w, &[1, 0x5001], &cat, &lamp, false).unwrap();
        assert!(p.off.is_empty() && p.kept_on == vec![3], "{p:?}");
    }

    #[test]
    fn an_empty_look_is_refused() {
        let w = vec![o(BODY_MALE, true), o(1, true)];
        assert_eq!(plan(&w, &[], &cat), Err(Refuse::EmptyLook));
        assert_eq!(plan(&w, &[0, BODY_MALE, 0x7000], &cat), Err(Refuse::EmptyLook));
    }

    #[test]
    fn duplicates_and_zero_ids_count_once_and_the_worn_copy_wins() {
        let w = vec![o(4, false), o(4, true), o(6, false), o(6, false)];
        let p = plan(&w, &[4, 4, 0, 6, 6], &cat).unwrap();
        assert_eq!(p.already, vec![4], "the worn copy of 4 counts");
        assert_eq!(p.on, vec![2], "the first copy of 6, once");
        assert_eq!(owned_of(&w, 4), Some(1));
        assert_eq!(owned_of(&w, 9), None);
    }

    #[test]
    fn refused_lists_flags_that_did_not_change() {
        let before = vec![o(1, true), o(2, true), o(3, false), o(4, false)];
        let p = plan(&before, &[3, 4], &cat).unwrap();
        assert_eq!((p.off.clone(), p.on.clone()), (vec![0, 1], vec![2, 3]));
        let after = vec![o(1, false), o(2, true), o(3, true), o(4, false)];
        assert_eq!(refused(&before, &p, &after), (vec![2], vec![4]));
        let after = vec![o(1, false), o(2, false), o(3, true), o(4, true)];
        assert_eq!(refused(&before, &p, &after), (vec![], vec![]));
    }

    #[test]
    fn record_reads_kerosene_offsets() {
        let mut b = [0u8; REC_SIZE];
        b[0..8].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        b[8..16].copy_from_slice(&0x99AA_BBCC_DDEE_FF00u64.to_le_bytes());
        b[0x10..0x14].copy_from_slice(&WARDROBE_ITEM.to_le_bytes());
        b[0x14..0x1C].copy_from_slice(&7u64.to_le_bytes());
        b[0x24..0x28].copy_from_slice(&WARDROBE_SLOT.to_le_bytes());
        b[0x28] = 1;
        b[0x38..0x3C].copy_from_slice(&42u32.to_le_bytes());
        let r = Rec::parse(&b);
        assert_eq!(r.guid, [0x1122_3344_5566_7788, 0x99AA_BBCC_DDEE_FF00]);
        assert_eq!((r.item, r.slot, r.worn, r.kids), (WARDROBE_ITEM, WARDROBE_SLOT, true, 42));
        assert!(r.has_parent());
        assert!(!Rec::parse(&[0u8; REC_SIZE]).has_parent());
    }

    #[test]
    fn the_played_characters_wardrobe_is_chosen_by_body() {
        let jason = Wardrobe::from_items(vec![o(BODY_MALE, true), o(1, true)]);
        let lucia = Wardrobe::from_items(vec![o(2, true), o(BODY_FEMALE, true)]);
        assert_eq!(jason.male, Some(true));
        assert_eq!(lucia.male, Some(false));
        let found = vec![jason, lucia];
        assert!(!male_of_character(CHAR_LUCIA));
        assert!(male_of_character(CHAR_JASON));
        assert_eq!(pick_wardrobe(&found, male_of_character(CHAR_LUCIA)), Some(1));
        assert_eq!(pick_wardrobe(&found, true), Some(0));
        assert_eq!(pick_wardrobe(&found[1..], true), Some(0), "none matches: the first");
        assert_eq!(pick_wardrobe(&[], true), None);
    }

    /// A tester's log of 2026-12-24: Put on now dressed the player in 35 pieces, without head, skin and nails.
    #[test]
    fn a_saved_outfit_goes_onto_the_body_that_wears_it() {
        const HEAD: u32 = 100;
        const SKIN: u32 = 101;
        const SHIRT: u32 = 200;
        let body = |s: u32| s < 200;
        let worn = [(1, HEAD), (2, SKIN), (3, SKIN), (4, SHIRT)];
        assert_eq!(on_worn_body(&[50, 60], &worn, body, |_| Some(SHIRT)), [50, 60, 1, 2, 3], "the shirt worn before does not come back");
        assert_eq!(on_worn_body(&[7, 60], &worn, body, |i| (i == 7).then_some(HEAD)), [7, 60, 2, 3], "a head of its own wins");
        assert_eq!(on_worn_body(&[1, 2, 3, 60], &worn, body, |_| None), [1, 2, 3, 60], "all of it already in the look");
    }

    #[test]
    fn live_look_is_sorted_without_repeats_or_zeros() {
        assert_eq!(live_look(&[5, 0, 3, 5, BODY_MALE]), vec![3, 5, BODY_MALE]);
    }

    fn due() -> LiveEye {
        LiveEye { tex_enabled: true, eye_on: true, model: 7, ..Default::default() }
    }

    #[test]
    fn live_eye_dress_fires_once_per_model() {
        assert!(live_eye_dress_due(&due()));
        assert!(!live_eye_dress_due(&LiveEye { done_for: 7, ..due() }), "already started for this model");
        assert!(live_eye_dress_due(&LiveEye { done_for: 3, ..due() }), "model changed");
    }

    #[test]
    fn live_eye_dress_waits_or_skips() {
        for s in [
            LiveEye { eye_on: false, ..due() },
            LiveEye { global_scope: true, ..due() },
            LiveEye { tex_enabled: false, ..due() },
            LiveEye { menu_open: true, ..due() },
            LiveEye { job_busy: true, ..due() },
            LiveEye { model: 0, ..due() },
            LiveEye { wants_pending: true, ..due() },
            LiveEye { blocked: true, ..due() },
            LiveEye { wears_child: true, ..due() },
        ] {
            assert!(!live_eye_dress_due(&s), "{s:?}");
        }
    }

    #[test]
    fn hairstyle_persistence_round_trips_and_replaces_only_hair() {
        let mut entries = Vec::new();
        assert!(set_hairstyle_entry(&mut entries, 0x6b13_b6b4_3f95_9856, Some((0x935c_3e48, 0x44e2_1c90))));
        assert!(!set_hairstyle_entry(&mut entries, 0x6b13_b6b4_3f95_9856, Some((0x935c_3e48, 0x44e2_1c90))));
        let text = encode_hairstyles(&entries);
        assert_eq!(parse_hairstyles(&text), entries);
        assert!(set_hairstyle_entry(&mut entries, 0x6b13_b6b4_3f95_9856, None));
        assert!(entries.is_empty());

        let worn = [10, 20, 30, 40];
        assert_eq!(replace_hairstyle(&worn, 99, |i| i == 20), vec![10, 30, 40, 99]);
    }

    const PICK: u32 = 99;
    const OWN: u32 = 20;
    const CUT: u32 = 77;
    const HAT: u32 = 500;
    const CAP: u32 = 501;

    fn hat(i: u32) -> bool {
        i >= 500
    }

    /// `PICK` worn from the menu over the lead's own hair, and seen on them in `clothes`.
    fn watched(clothes: &[u32]) -> HairWatch {
        let mut w = HairWatch::default();
        w.picked(1, PICK, Some(OWN), None);
        assert_eq!(w.see(PICK, Some(PICK), false, clothes.to_vec(), &hat), HairSeen::Same);
        w
    }

    #[test]
    fn a_hat_a_mask_or_another_outfit_never_loses_the_picked_hair() {
        // each with the lead's own hair, then with hair that comes with the outfit
        for hair in [OWN, 21] {
            for now in [&[1, 2, HAT][..], &[3, 4]] {
                let mut w = watched(&[1, 2]);
                assert_eq!(w.see(PICK, Some(hair), false, now.to_vec(), &hat), HairSeen::TitleDressed, "{hair} {now:?}");
                assert_eq!(w.see(PICK, Some(hair), false, now.to_vec(), &hat), HairSeen::Same, "asked for once");
                assert_eq!(w.see(PICK, Some(PICK), false, now.to_vec(), &hat), HairSeen::Same);
            }
        }
        // the hat comes off again and the lead's own hair is back
        let mut w = watched(&[1, 2, HAT]);
        assert_eq!(w.see(PICK, Some(OWN), false, vec![1, 2], &hat), HairSeen::TitleDressed);
        // a full mask shows no hair at all: nothing to do until it is off
        let mut w = watched(&[1, 2]);
        assert_eq!(w.see(PICK, None, true, vec![1, 2, HAT], &hat), HairSeen::Same);
        assert_eq!(w.see(PICK, Some(OWN), false, vec![1, 2], &hat), HairSeen::TitleDressed);
    }

    #[test]
    fn leaving_the_barber_without_buying_brings_the_pick_back() {
        let (lucia, jason) = ((0, 7), (1, 7));
        let mut b = BarberPick::default();
        assert_eq!(b.step(lucia, Some((PICK, 1)), Some((CUT, 1))), Some(Some((CUT, 1))));
        assert_eq!(b.step(lucia, Some((CUT, 1)), Some((CUT, 1))), None);
        assert_eq!(b.step(jason, None, None), None, "the other lead was at no barber");
        assert_eq!(b.step(lucia, Some((CUT, 1)), None), Some(Some((PICK, 1))));
        assert_eq!(b.step(lucia, Some((PICK, 1)), None), None);
    }

    #[test]
    fn a_haircut_stays() {
        let mut w = watched(&[1, 2]);
        assert_eq!(w.see(PICK, Some(CUT), false, vec![2, 1], &hat), HairSeen::Haircut);
        let mut w = watched(&[1, 2, HAT]);
        assert_eq!(w.see(PICK, Some(CUT), false, vec![1, 2], &hat), HairSeen::Haircut, "the barber took the hat off");
        let mut w = watched(&[1, 2]);
        assert_eq!(w.see(PICK, Some(OWN), false, vec![1, 2], &hat), HairSeen::Haircut, "their own hair, chosen again");
    }

    #[test]
    fn a_restyle_at_the_mirror_is_kept_and_a_hats_variant_is_not() {
        let hat_var = cac_core::styles::HAT_HAIR_VAR;
        let mut w = watched(&[1, 2]);
        w.see(PICK, Some(PICK), false, vec![1, 2], &hat);
        assert_eq!(w.restyled([1; 8], || Some(5)), None, "the first reading is the pick's own");
        assert_eq!(w.restyled([1; 8], || unreachable!()), None);
        assert_eq!(w.restyled([2; 8], || Some(6)), Some(6));
        w.see(PICK, Some(PICK), false, vec![1, 2, HAT], &hat);
        assert_eq!(w.restyled([3; 8], || Some(hat_var)), None);
        w.see(PICK, Some(PICK), false, vec![1, 2], &hat);
        assert_eq!(w.restyled([2; 8], || Some(6)), None, "the hat came off");
        w.see(PICK, Some(PICK), false, vec![1, 3], &hat);
        assert_eq!(w.restyled([4; 8], || Some(7)), None, "a title dress is no choice");
    }

    #[test]
    fn hair_left_tucked_comes_down_once_the_headwear_is_off() {
        let mask_var = cac_core::styles::MASKHAIR_ALT_VAR;
        let look = |w: &mut HairWatch, covered: bool, clothes: &[u32], words: u32, var: u32| {
            assert_eq!(w.see(PICK, Some(PICK), covered, clothes.to_vec(), &hat), HairSeen::Same);
            assert_eq!(w.restyled([words; 8], || Some(var)), None);
            w.left_tucked(covered)
        };
        let mut w = watched(&[1, 2]);
        assert!(!look(&mut w, false, &[1, 2], 1, 5));
        assert!(!look(&mut w, true, &[1, 2, HAT], 2, mask_var));
        assert!(!look(&mut w, true, &[1, 2, HAT], 2, mask_var), "still on");
        assert!(!look(&mut w, false, &[1, 2], 2, mask_var), "the title may let it down itself");
        assert!(look(&mut w, false, &[1, 2], 2, mask_var));
        assert!(!look(&mut w, false, &[1, 2], 2, mask_var), "asked for once");
        // the title let it down
        let mut w = watched(&[1, 2]);
        look(&mut w, true, &[1, 2, HAT], 2, mask_var);
        assert!(!look(&mut w, false, &[1, 2], 1, 5));
        assert!(!look(&mut w, false, &[1, 2], 1, 5));
        // a hood is no headwear
        let mut w = watched(&[1, 2]);
        assert!((0..4).all(|_| !look(&mut w, false, &[1, 3], 2, mask_var)));
    }

    #[test]
    fn hair_that_will_not_stay_on_is_not_put_back_for_ever() {
        let mut w = watched(&[1, 2]);
        let n = (0..20).filter(|i| w.see(PICK, Some(OWN), false, vec![1, 2, if i % 2 == 0 { HAT } else { CAP }], &hat) == HairSeen::TitleDressed).count();
        assert_eq!(n, usize::from(HAIR_PUT_BACKS));
        assert_eq!(w.see(PICK, Some(PICK), false, vec![1, 2], &hat), HairSeen::Same);
        assert_eq!(w.see(PICK, Some(OWN), false, vec![1, 2, HAT], &hat), HairSeen::TitleDressed, "seen worn again: it counts anew");
    }

    #[test]
    fn the_leads_own_hair_is_known_from_a_load_and_kept_over_a_second_pick() {
        let mut w = HairWatch::default();
        w.at_load(1, Some(OWN), vec![1, 2]);
        assert_eq!(w.see(PICK, Some(OWN), false, vec![1, 2], &hat), HairSeen::Same, "the load's own dress is on its way");
        assert_eq!(w.see(PICK, Some(PICK), false, vec![1, 2], &hat), HairSeen::Same);
        w.picked(1, 98, Some(PICK), Some(PICK));
        assert_eq!(w.own, OWN);
        assert_eq!(w.see(98, Some(OWN), false, vec![1, 2], &hat), HairSeen::TitleDressed);
    }

    #[test]
    fn hair_missing_after_a_load_is_asked_for_again() {
        // the first request did not go through: no hair at all, or the lead's own
        for hair in [None, Some(OWN)] {
            let mut w = HairWatch::default();
            w.at_load(1, hair, vec![1, 2]);
            let n = (0..40).filter(|_| w.see(PICK, hair, false, vec![1, 2], &hat) == HairSeen::TitleDressed).count();
            assert_eq!(n + 1, usize::from(HAIR_PUT_BACKS), "{hair:?}: with the load's own, and then no more");
        }
        // worn at the load, then lost to a late dress
        let mut w = HairWatch::default();
        w.picked(1, PICK, None, None);
        assert!((0..8).any(|_| w.see(PICK, None, false, vec![1, 2], &hat) == HairSeen::TitleDressed));
    }

    #[test]
    fn no_hair_is_left_alone_under_a_mask_and_after_a_shave() {
        let mut w = watched(&[1, 2]);
        assert!((0..20).all(|_| w.see(PICK, None, true, vec![1, 2, HAT], &hat) == HairSeen::Same), "the mask hides it");
        let mut w = watched(&[1, 2]);
        assert!((0..20).all(|_| w.see(PICK, None, false, vec![1, 2], &hat) == HairSeen::Same), "shaved at the barber");
        // a mask comes off: a moment with no hair, then the lead's own
        let mut w = watched(&[1, 2]);
        w.see(PICK, None, true, vec![1, 2, HAT], &hat);
        assert_eq!(w.see(PICK, None, false, vec![1, 2], &hat), HairSeen::Same);
        assert_eq!(w.see(PICK, Some(OWN), false, vec![1, 2], &hat), HairSeen::TitleDressed, "no haircut");
    }

    #[test]
    fn a_wear_is_only_for_the_character_it_was_asked_for() {
        let (lucia, jason) = (cac_core::LUCIA_KEY, cac_core::JASON_KEY);
        assert!(same_character(lucia, lucia));
        assert!(!same_character(lucia, jason), "switched before or during the dress");
        assert!(same_character(0, jason) && same_character(lucia, 0), "a model not read stops nothing");
    }
}
