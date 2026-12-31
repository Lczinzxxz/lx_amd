//! The Animations tab (findings/CN-animations-and-wheel.md): the list of animations, the favourites file and the
//! request / play / stop machine that runs on the game's script thread (the DLL's `anim_play` is its host). Nothing
//! here touches the game.
//!
//! The list is read at run time from a local TSV (columns category, name, dict_hash, clip_hash, looped, upper_body,
//! group). The research list findings/CN-anims/menyoo-3.7.0-animations.tsv is Menyoo's (not MIT): it is local data
//! only and never compiled into anything; the DLL reads it from a file beside itself.
//!
//! Extra entries (group `adult-tab` / `adult-tab-candidate` / `extra` / `adult`) are hidden unless `extra` is enabled.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

/// One animation of the list. `dict` / `clip` are JOAAT32 hashes (the game takes hashes, never names).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub category: String,
    pub name: String,
    pub dict: u32,
    pub clip: u32,
    pub looped: bool,
    pub upper: bool,
    /// Hidden unless `extra` is enabled.
    pub adult: bool,
    /// Tagged `club` (nightclub sets): listed first in their category.
    pub club: bool,
}

impl Entry {
    pub fn clip_ref(&self) -> Clip {
        Clip { dict: self.dict, clip: self.clip, looped: self.looped, upper: self.upper }
    }
    pub fn fav_key(&self) -> FavKey {
        FavKey { dict: self.dict, clip: self.clip, name: self.name.clone() }
    }
}

/// Default category name under which extra entries are listed while `extra` is enabled.
pub const EXTRA_CATEGORY: &str = "Extra";

/// Display label for the extra animation category (`addon::tab_label()`, else [`EXTRA_CATEGORY`]).
pub fn extra_category_label() -> String {
    crate::addon::tab_label().unwrap_or_else(|| EXTRA_CATEGORY.to_string())
}
/// The favourites category (second, after Dances).
pub const FAVOURITES: &str = "Favourites";
/// Listed first (owner: nightclub animations first).
pub const FIRST_CATEGORY: &str = "Dances";

fn parse_hash(s: &str) -> Option<u32> {
    let s = s.trim();
    let h = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    u32::from_str_radix(h, 16).ok()
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" | "" => Some(false),
        _ => None,
    }
}

/// Parses the TSV. Comment lines (`#`) and the header (`category` first) are skipped; a bad row is reported and left
/// out, never guessed at.
pub fn parse_tsv(text: &str) -> (Vec<Entry>, Vec<String>) {
    let (mut out, mut warn) = (vec![], vec![]);
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        if f[0].trim().eq_ignore_ascii_case("category") {
            continue;
        }
        if f.len() < 6 {
            warn.push(format!("line {}: {} columns, need 6", n + 1, f.len()));
            continue;
        }
        let (Some(dict), Some(clip)) = (parse_hash(f[2]), parse_hash(f[3])) else {
            warn.push(format!("line {}: bad hash", n + 1));
            continue;
        };
        let (Some(looped), Some(upper)) = (parse_bool(f[4]), parse_bool(f[5])) else {
            warn.push(format!("line {}: bad looped / upper_body", n + 1));
            continue;
        };
        let (category, name) = (f[0].trim().to_string(), f[1].trim().to_string());
        if category.is_empty() || name.is_empty() || dict == 0 {
            warn.push(format!("line {}: empty category, name or dict", n + 1));
            continue;
        }
        let group = f.get(6).map(|g| g.trim().to_ascii_lowercase()).unwrap_or_default();
        let adult = matches!(group.as_str(), "adult-tab" | "adult-tab-candidate" | "extra" | "adult");
        out.push(Entry { category, name, dict, clip, looped, upper, adult, club: group == "club" });
    }
    (out, warn)
}

/// A favourite: dict + clip + name (some entries share dict and clip, e.g. three Menyoo dances).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavKey {
    pub dict: u32,
    pub clip: u32,
    pub name: String,
}

/// Favourites file: one `0xDICT<TAB>0xCLIP<TAB>name` per line, `#` comments. Unknown lines are skipped.
pub fn parse_favourites(text: &str) -> Vec<FavKey> {
    let mut v: Vec<FavKey> = vec![];
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.splitn(3, '\t').collect();
        if f.len() < 2 {
            continue;
        }
        let (Some(dict), Some(clip)) = (parse_hash(f[0]), parse_hash(f[1])) else { continue };
        let k = FavKey { dict, clip, name: f.get(2).map_or("", |s| s.trim()).to_string() };
        if !v.contains(&k) {
            v.push(k);
        }
    }
    v
}

pub fn format_favourites(favs: &[FavKey]) -> String {
    let mut s = String::from("# Villain Wear animation favourites: dict hash, clip hash, name (tab separated)\n");
    for k in favs {
        s.push_str(&format!("{:#010x}\t{:#010x}\t{}\n", k.dict, k.clip, k.name));
    }
    s
}

/// Is `e` a favourite: same dict, clip and name; a favourite with no name matches by dict and clip.
pub fn is_favourite(favs: &[FavKey], e: &Entry) -> bool {
    favs.iter().any(|k| k.dict == e.dict && k.clip == e.clip && (k.name.is_empty() || k.name == e.name))
}

/// Adds or removes `e`; true when it is a favourite afterwards.
pub fn toggle_favourite(favs: &mut Vec<FavKey>, e: &Entry) -> bool {
    if is_favourite(favs, e) {
        favs.retain(|k| !(k.dict == e.dict && k.clip == e.clip && (k.name.is_empty() || k.name == e.name)));
        false
    } else {
        favs.push(e.fav_key());
        true
    }
}

/// The categories shown: Dances first, Favourites second, then the list's own order; extra entries only under
/// `extra_category_label()` (last) and only when `extra`. A category with nothing shown is left out (Favourites stays).
pub fn categories(entries: &[Entry], extra: bool) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    for e in entries.iter().filter(|e| !e.adult) {
        if !v.contains(&e.category) {
            v.push(e.category.clone());
        }
    }
    if let Some(i) = v.iter().position(|c| c == FIRST_CATEGORY) {
        let c = v.remove(i);
        v.insert(0, c);
    }
    v.insert(v.len().min(1), FAVOURITES.to_string());
    if extra && entries.iter().any(|e| e.adult) {
        v.push(extra_category_label());
    }
    v
}

/// The entries of a category (indices into `entries`), club-tagged first, otherwise in list order.
pub fn entries_in(entries: &[Entry], cat: &str, extra: bool, favs: &[FavKey]) -> Vec<usize> {
    let shown = |e: &Entry| !e.adult || extra;
    let is_extra_cat = cat == EXTRA_CATEGORY || crate::addon::tab_label().as_deref() == Some(cat);
    let mut v: Vec<usize> = if cat == FAVOURITES {
        (0..entries.len()).filter(|&i| shown(&entries[i]) && is_favourite(favs, &entries[i])).collect()
    } else if is_extra_cat {
        (0..entries.len()).filter(|&i| extra && entries[i].adult).collect()
    } else {
        (0..entries.len()).filter(|&i| !entries[i].adult && entries[i].category == cat).collect()
    };
    v.sort_by_key(|&i| !entries[i].club);
    v
}

// ---- the request / play / stop machine

/// `ScriptedAnimParams.eAnimFlags` (+0x38): loop (Menyoo label TAF_LOOPING).
pub const FLAG_LOOP: u64 = 0x1;
/// Hold the last frame (TAF_HOLD_LAST_FRAME): a one-shot keeps its last pose.
pub const FLAG_HOLD: u64 = 0x2;
/// The dictionary must load within this (streaming), else the request is given up and released.
pub const LOAD_TIMEOUT_MS: u64 = 5_000;
/// REQUEST_ANIM_DICT again while waiting.
pub const REQUEST_EVERY_MS: u64 = 1_000;
/// First IS_ENTITY_PLAYING_ANIM check after play.
pub const CHECK_AFTER_MS: u64 = 300;
/// Not playing by then: the frozen copy may block it (auto: unfreeze in place and play again), else unconfirmed.
pub const CHECK_LIMIT_MS: u64 = 1_500;
/// While playing: IS_ENTITY_PLAYING_ANIM again at most this often (`anim_playing` lines prove one continuous play).
pub const CONFIRM_EVERY_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clip {
    pub dict: u32,
    pub clip: u32,
    pub looped: bool,
    pub upper: bool,
}

impl Clip {
    pub fn flags(&self) -> u64 {
        if self.looped {
            FLAG_LOOP
        } else {
            FLAG_HOLD
        }
    }
}

/// Size of the struct PLAY_ENTITY_SCRIPTED_ANIM (0xB818030E885E113A) takes by pointer.
pub const PARAMS_LEN: usize = 0x90;

/// The 0x90-byte params for PLAY_ENTITY_SCRIPTED_ANIM, Menyoo's layout (menyoo-src hook.rs `PlayAnimParams`, used by
/// its in-game Animation Player): +0x08 dict, +0x0C clip, +0x10 start phase, +0x14 rate, +0x18 weight, +0x1C filter
/// hash (0 = none), +0x20 blend in, +0x24 blend out, +0x28 duration (-1 = whole clip / loop), +0x38 anim flags,
/// +0x40 slot flags (bit 0 = secondary / upper body; VISE s5.2 agrees on +0x40), +0x50 second blend out.
/// The VISE s5.2 table (+0x10/+0x14 blend in/out, +0x18 rate, +0x1C duration, +0x20 phase, +0x24 weight) is NOT used:
/// the copy routine at exe 0x144A4F470.. (read by us) stores params+0x20, +0x24 and +0x50 into three fields 0x20 apart
/// (r14+0xDC/+0xFC/+0x11C: three blend values, Menyoo), keeps params+0x1C only when non-zero (a filter hash, Menyoo) and
/// takes params+0x28 as an int (duration, Menyoo). Under the old VISE fill the game read start phase 8.0, rate -8.0,
/// filter 0xFFFFFFFF, blend in 0, duration 0: a looped clip running backwards at 8x, the "constantly restarting" jitter
/// of run 38 (owner 12-11).
pub fn scripted_anim_params(c: &Clip) -> [u8; PARAMS_LEN] {
    let mut b = [0u8; PARAMS_LEN];
    let mut put = |at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
    put(0x08, &c.dict.to_le_bytes());
    put(0x0C, &c.clip.to_le_bytes());
    put(0x10, &0.0f32.to_le_bytes()); // start phase
    put(0x14, &1.0f32.to_le_bytes()); // rate
    put(0x18, &1.0f32.to_le_bytes()); // weight
    put(0x1C, &0u32.to_le_bytes()); // filter hash: none
    put(0x20, &8.0f32.to_le_bytes()); // blend in (positive)
    put(0x24, &8.0f32.to_le_bytes()); // blend out (positive)
    put(0x28, &(-1i32).to_le_bytes()); // duration
    put(0x38, &c.flags().to_le_bytes());
    put(0x40, &u64::from(c.upper).to_le_bytes());
    put(0x50, &8.0f32.to_le_bytes()); // second blend out
    b
}

/// What the machine asks of the game (the DLL calls natives through VISE; tests record the calls).
pub trait AnimHost {
    /// REQUEST_ANIM_DICT. false: the call was refused or faulted.
    fn request_dict(&mut self, dict: u32) -> bool;
    /// HAS_ANIM_DICT_LOADED. None: refused or faulted.
    fn dict_loaded(&mut self, dict: u32) -> Option<bool>;
    /// REMOVE_ANIM_DICT.
    fn remove_dict(&mut self, dict: u32);
    /// PLAY_ENTITY_SCRIPTED_ANIM on the target. false: refused or faulted.
    fn play(&mut self, c: &Clip) -> bool;
    /// STOP_ENTITY_ANIM on the target.
    fn stop(&mut self, c: &Clip);
    /// IS_ENTITY_PLAYING_ANIM. None: refused or faulted.
    fn is_playing(&mut self, c: &Clip) -> Option<bool>;
    /// GET_ENTITY_ANIM_CURRENT_TIME, for the log only (a continuous play shows it advancing). None: not read.
    fn phase(&mut self, _c: &Clip) -> Option<f32> {
        None
    }
    /// `false`: let the frozen target move for the animation, kept in place (gravity off, position held);
    /// `true`: frozen again where it stood. false when it could not be done.
    fn set_frozen(&mut self, frozen: bool) -> bool;
    /// While unfrozen, every tick: put the target back if it drifted.
    fn hold_place(&mut self);
    fn log(&mut self, ev: &str, detail: String);
}

/// Config `anim_unfreeze`: what to do about the frozen preview copy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unfreeze {
    /// Play frozen; unfreeze in place only if the animation is not seen playing.
    Auto,
    /// Always unfreeze in place while animating.
    Always,
    /// Never unfreeze (default since run 38, owner 12-11: the unfrozen copy, collision off, sank and was snapped back
    /// by the place hold, "trying to fall through the floor"; and the auto path played every clip twice).
    #[default]
    Never,
}

impl Unfreeze {
    pub fn parse(v: &str) -> Unfreeze {
        match v.trim().to_ascii_lowercase().as_str() {
            "always" | "on" | "1" | "yes" | "true" => Unfreeze::Always,
            "auto" => Unfreeze::Auto,
            _ => Unfreeze::Never,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Loading { c: Clip, since: u64, asked: u64 },
    Checking { c: Clip, since: u64, unfrozen: bool },
    /// `checked`: when IS_ENTITY_PLAYING_ANIM was last asked.
    Playing { c: Clip, unfrozen: bool, confirmed: bool, checked: u64 },
    Failed { c: Clip },
}

impl Phase {
    pub fn clip(&self) -> Option<Clip> {
        match *self {
            Phase::Idle => None,
            Phase::Loading { c, .. } | Phase::Checking { c, .. } | Phase::Playing { c, .. } | Phase::Failed { c } => Some(c),
        }
    }
    fn unfrozen(&self) -> bool {
        matches!(*self, Phase::Checking { unfrozen: true, .. } | Phase::Playing { unfrozen: true, .. })
    }
}

/// What the tab shows about the wanted animation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Loading,
    Playing,
    /// Play was called but IS_ENTITY_PLAYING_ANIM never said yes.
    Unconfirmed,
    Failed(String),
}

#[derive(Debug)]
pub struct Machine {
    pub phase: Phase,
    /// Dictionaries we requested and have not removed.
    held: Vec<u32>,
    pub unfreeze: Unfreeze,
    last_error: String,
    /// PLAY_ENTITY_SCRIPTED_ANIM calls for the current clip (1 for a single continuous play).
    plays: u32,
}

fn hx(c: &Clip) -> String {
    format!("dict={:#010x} clip={:#010x} flags={:#x}", c.dict, c.clip, c.flags())
}

impl Default for Machine {
    fn default() -> Self {
        Machine::new(Unfreeze::Never)
    }
}

impl Machine {
    pub const fn new(unfreeze: Unfreeze) -> Machine {
        Machine { phase: Phase::Idle, held: Vec::new(), unfreeze, last_error: String::new(), plays: 0 }
    }

    /// PLAY_ENTITY_SCRIPTED_ANIM calls for the current clip.
    pub fn plays(&self) -> u32 {
        self.plays
    }

    pub fn held(&self) -> &[u32] {
        &self.held
    }

    pub fn status(&self) -> Status {
        match self.phase {
            Phase::Idle => Status::Idle,
            Phase::Loading { .. } | Phase::Checking { .. } => Status::Loading,
            Phase::Playing { confirmed: true, .. } => Status::Playing,
            Phase::Playing { confirmed: false, .. } => Status::Unconfirmed,
            Phase::Failed { .. } => Status::Failed(self.last_error.clone()),
        }
    }

    fn fail(&mut self, c: Clip, why: &str, h: &mut impl AnimHost) {
        h.log("anim_failed", format!("{} why={why}", hx(&c)));
        self.last_error = why.to_string();
        self.phase = Phase::Failed { c };
    }

    /// Stops what plays (the target exists) and refreezes it; phase Idle. Dictionaries stay held.
    fn stop_current(&mut self, h: &mut impl AnimHost) {
        if let Phase::Checking { c, .. } | Phase::Playing { c, .. } = self.phase {
            h.stop(&c);
            h.log("anim_stop", hx(&c));
        }
        if self.phase.unfrozen() {
            let ok = h.set_frozen(true);
            h.log("anim_refrozen", format!("ok={ok}"));
        }
        self.phase = Phase::Idle;
        self.plays = 0;
    }

    fn release_except(&mut self, keep: Option<u32>, h: &mut impl AnimHost) {
        let mut kept = vec![];
        for d in std::mem::take(&mut self.held) {
            if Some(d) == keep {
                kept.push(d);
            } else {
                h.remove_dict(d);
                h.log("anim_release", format!("dict={d:#010x}"));
            }
        }
        self.held = kept;
    }

    fn start(&mut self, c: Clip, now: u64, unfreeze_first: bool, h: &mut impl AnimHost) {
        let unfrozen = unfreeze_first && h.set_frozen(false);
        if !h.play(&c) {
            if unfrozen {
                h.set_frozen(true);
            }
            self.fail(c, "PLAY_ENTITY_SCRIPTED_ANIM refused or faulted", h);
            return;
        }
        self.plays += 1;
        h.log("anim_play", format!("{} unfrozen={unfrozen} play_n={}", hx(&c), self.plays));
        self.phase = Phase::Checking { c, since: now, unfrozen };
    }

    /// One script tick with the target standing. `want`: the animation the tab asks for (None = nothing).
    pub fn tick(&mut self, want: Option<Clip>, now: u64, h: &mut impl AnimHost) {
        if self.phase.clip() != want {
            self.stop_current(h);
            self.release_except(want.map(|c| c.dict), h);
            self.last_error.clear();
        }
        match self.phase {
            Phase::Idle => {
                let Some(c) = want else { return };
                if !h.request_dict(c.dict) {
                    self.fail(c, "REQUEST_ANIM_DICT refused or faulted", h);
                    return;
                }
                if !self.held.contains(&c.dict) {
                    self.held.push(c.dict);
                }
                h.log("anim_request", hx(&c));
                self.phase = Phase::Loading { c, since: now, asked: now };
            }
            Phase::Loading { c, since, asked } => match h.dict_loaded(c.dict) {
                Some(true) => {
                    h.log("anim_loaded", format!("{} after_ms={}", hx(&c), now.saturating_sub(since)));
                    self.start(c, now, self.unfreeze == Unfreeze::Always, h);
                }
                None => self.fail(c, "HAS_ANIM_DICT_LOADED refused or faulted", h),
                Some(false) if now.saturating_sub(since) > LOAD_TIMEOUT_MS => {
                    self.release_except(None, h);
                    self.fail(c, "dictionary did not load in 5 s", h);
                }
                Some(false) => {
                    if now.saturating_sub(asked) >= REQUEST_EVERY_MS {
                        h.request_dict(c.dict);
                        self.phase = Phase::Loading { c, since, asked: now };
                    }
                }
            },
            Phase::Checking { c, since, unfrozen } => {
                if unfrozen {
                    h.hold_place();
                }
                let age = now.saturating_sub(since);
                if age < CHECK_AFTER_MS {
                    return;
                }
                let seen = h.is_playing(&c);
                if seen == Some(true) {
                    h.log("anim_playing", format!("{} frozen={} after_ms={age} play_n={}", hx(&c), !unfrozen, self.plays));
                    self.phase = Phase::Playing { c, unfrozen, confirmed: true, checked: now };
                    return;
                }
                if age < CHECK_LIMIT_MS {
                    return;
                }
                if !unfrozen && self.unfreeze == Unfreeze::Auto {
                    h.log("anim_frozen_blocks", format!("{} is_playing={seen:?}: unfreeze in place and play again", hx(&c)));
                    h.stop(&c);
                    self.start(c, now, true, h);
                    return;
                }
                h.log("anim_unconfirmed", format!("{} is_playing={seen:?} unfrozen={unfrozen}", hx(&c)));
                self.phase = Phase::Playing { c, unfrozen, confirmed: false, checked: now };
            }
            // never played again from here: a looped clip loops in the game, a one-shot holds its last frame
            Phase::Playing { c, unfrozen, confirmed, checked } => {
                if unfrozen {
                    h.hold_place();
                }
                if now.saturating_sub(checked) < CONFIRM_EVERY_MS {
                    return;
                }
                let seen = h.is_playing(&c);
                let phase = h.phase(&c).map_or("-".to_string(), |p| format!("{p:.3}"));
                if seen == Some(true) {
                    h.log("anim_playing", format!("{} frozen={} still=true phase={phase} play_n={}", hx(&c), !unfrozen, self.plays));
                } else if confirmed {
                    h.log("anim_not_playing", format!("{} is_playing={seen:?} phase={phase} play_n={}: not played again", hx(&c), self.plays));
                }
                self.phase = Phase::Playing { c, unfrozen, confirmed: seen == Some(true), checked: now };
            }
            Phase::Failed { .. } => {}
        }
    }

    /// The target goes away. `present`: it still exists (stop and refreeze it); otherwise only the dictionaries are
    /// released.
    pub fn release(&mut self, present: bool, h: &mut impl AnimHost) {
        if present {
            self.stop_current(h);
        }
        self.phase = Phase::Idle;
        self.release_except(None, h);
        self.last_error.clear();
    }
}

// ---- shared between the tab (overlay thread) and the DLL (script thread)

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Host {
    /// Not available: the preview copy is off or VISE is missing.
    #[default]
    Off,
    /// No preview copy stands yet.
    Waiting,
    Ready,
}

#[derive(Debug, Default)]
pub struct Shared {
    pub entries: Arc<Vec<Entry>>,
    /// Why the list is empty (file missing, parse errors), shown in the tab.
    pub list_note: String,
    pub favs: Vec<FavKey>,
    pub fav_path: Option<PathBuf>,
    /// Whether extra animations are unlocked by a loaded add-on.
    pub extra: bool,
    /// The entry the tab wants playing on the preview copy.
    pub want: Option<usize>,
    pub host: Host,
    /// The machine's status for `want`.
    pub status: Status,
}

static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(|| Mutex::new(Shared::default()));

pub fn lock() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn try_lock() -> Option<MutexGuard<'static, Shared>> {
    match SHARED.try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// The DLL: the list, the favourites file (read now) and the extra-animations switch.
pub fn install(entries: Vec<Entry>, list_note: String, fav_path: Option<PathBuf>, extra: bool) {
    let favs = fav_path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse_favourites(&t)).unwrap_or_default();
    let mut s = lock();
    s.entries = Arc::new(entries);
    s.list_note = list_note;
    s.favs = favs;
    s.fav_path = fav_path;
    s.extra = extra;
    s.want = None;
}

/// The tab: play entry `i` on the preview copy (`None` stops).
pub fn ui_want(i: Option<usize>) {
    let mut s = lock();
    if s.want != i {
        s.want = i;
        s.status = if i.is_some() { Status::Loading } else { Status::Idle };
    }
}

/// The tab: favourite on / off, saved to the favourites file at once. Returns the new state.
pub fn ui_toggle_favourite(i: usize) -> bool {
    let mut s = lock();
    let Some(e) = s.entries.get(i).cloned() else { return false };
    let on = toggle_favourite(&mut s.favs, &e);
    if let Some(p) = s.fav_path.clone() {
        let _ = std::fs::write(p, format_favourites(&s.favs));
    }
    on
}

#[cfg(test)]
mod tests {
    use super::*;

    const TSV: &str = "# source: test\ncategory\tname\tdict_hash\tclip_hash\tlooped\tupper_body\tgroup\n\
Smoke & Drink\tSmoke\t0x00000011\t0x00000022\tTrue\tTrue\t\n\
Dances\tTwerk\t0xffd974c1\t0xe58ba1fc\tTrue\tFalse\tadult-tab-candidate\n\
Dances\tRock\t0x00000033\t0xe58ba1fc\tTrue\tFalse\t\n\
Dances\tHip-Hop (Chill)\t0x00000044\t0xe58ba1fc\tTrue\tFalse\tclub\n\
Strip & Pole\tPole A\t0x00000055\t0x00000066\tTrue\tFalse\tadult-tab\n\
Bad\tRow\tnothex\t0x1\tTrue\tFalse\t\n\
Short\trow\n";

    #[test]
    fn parse_skips_header_comments_and_bad_rows() {
        let (e, w) = parse_tsv(TSV);
        assert_eq!(e.len(), 5);
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(e[1].dict, 0xffd974c1);
        assert!(e[1].adult && e[4].adult && !e[0].adult);
        assert!(e[3].club);
        assert!(e[0].upper && !e[2].upper);
    }

    #[test]
    fn categories_dances_first_favourites_second_adult_gated() {
        let (e, _) = parse_tsv(TSV);
        assert_eq!(categories(&e, false), vec!["Dances", FAVOURITES, "Smoke & Drink"]);
        assert_eq!(categories(&e, true), vec!["Dances", FAVOURITES, "Smoke & Drink", EXTRA_CATEGORY]);
        // club first, adult hidden from Dances either way
        assert_eq!(entries_in(&e, "Dances", false, &[]), vec![3, 2]);
        assert_eq!(entries_in(&e, "Dances", true, &[]), vec![3, 2]);
        assert!(entries_in(&e, EXTRA_CATEGORY, false, &[]).is_empty());
        assert_eq!(entries_in(&e, EXTRA_CATEGORY, true, &[]), vec![1, 4]);
        assert!(entries_in(&e, "Strip & Pole", true, &[]).is_empty());
    }

    #[test]
    fn favourites_round_trip_and_toggle() {
        let (e, _) = parse_tsv(TSV);
        let mut f = vec![];
        assert!(toggle_favourite(&mut f, &e[2]));
        assert!(toggle_favourite(&mut f, &e[1]));
        let text = format_favourites(&f);
        let back = parse_favourites(&text);
        assert_eq!(back, f);
        assert_eq!(entries_in(&e, FAVOURITES, false, &back), vec![2], "extra favourite hidden while extra off");
        assert_eq!(entries_in(&e, FAVOURITES, true, &back), vec![1, 2], "list order");
        assert!(!toggle_favourite(&mut f, &e[2]));
        assert!(!is_favourite(&f, &e[2]));
        // a nameless line matches by dict and clip; junk lines are skipped
        let g = parse_favourites("junk\n0x00000033\t0xe58ba1fc\n# c\n");
        assert!(is_favourite(&g, &e[2]));
    }

    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        loaded_after: u32,
        polls: u32,
        playing: bool,
        play_ok: bool,
        /// playing only once unfrozen
        needs_unfreeze: bool,
        frozen: bool,
    }

    impl AnimHost for Fake {
        fn request_dict(&mut self, d: u32) -> bool {
            self.calls.push(format!("request {d:x}"));
            true
        }
        fn dict_loaded(&mut self, _: u32) -> Option<bool> {
            self.polls += 1;
            Some(self.polls > self.loaded_after)
        }
        fn remove_dict(&mut self, d: u32) {
            self.calls.push(format!("remove {d:x}"));
        }
        fn play(&mut self, c: &Clip) -> bool {
            self.calls.push(format!("play {:x} flags {:x}", c.dict, c.flags()));
            self.playing = self.play_ok && (!self.needs_unfreeze || !self.frozen);
            self.play_ok
        }
        fn stop(&mut self, c: &Clip) {
            self.calls.push(format!("stop {:x}", c.dict));
            self.playing = false;
        }
        fn is_playing(&mut self, _: &Clip) -> Option<bool> {
            Some(self.playing)
        }
        fn set_frozen(&mut self, f: bool) -> bool {
            self.calls.push(format!("frozen {f}"));
            self.frozen = f;
            true
        }
        fn hold_place(&mut self) {}
        fn log(&mut self, _: &str, _: String) {}
    }

    fn clip(d: u32, looped: bool) -> Clip {
        Clip { dict: d, clip: 0xe58ba1fc, looped, upper: false }
    }

    #[test]
    fn request_load_play_confirm_then_stop_releases() {
        let mut h = Fake { loaded_after: 2, play_ok: true, frozen: true, ..Fake::default() };
        let mut m = Machine::default();
        let a = clip(0xa, true);
        m.tick(Some(a), 0, &mut h);
        assert!(matches!(m.phase, Phase::Loading { .. }));
        m.tick(Some(a), 16, &mut h);
        m.tick(Some(a), 32, &mut h);
        assert!(matches!(m.phase, Phase::Loading { .. }));
        m.tick(Some(a), 48, &mut h);
        assert!(matches!(m.phase, Phase::Checking { unfrozen: false, .. }));
        m.tick(Some(a), 48 + CHECK_AFTER_MS, &mut h);
        assert_eq!(m.phase, Phase::Playing { c: a, unfrozen: false, confirmed: true, checked: 48 + CHECK_AFTER_MS });
        assert_eq!(m.status(), Status::Playing);
        assert_eq!(m.held(), &[0xa]);
        m.tick(None, 1000, &mut h);
        assert_eq!(m.phase, Phase::Idle);
        assert!(m.held().is_empty());
        assert_eq!(h.calls, vec!["request a", "play a flags 1", "stop a", "remove a"]);
    }

    #[test]
    fn switching_releases_the_old_dictionary_only() {
        let mut h = Fake { play_ok: true, ..Fake::default() };
        let mut m = Machine::default();
        m.tick(Some(clip(0xa, true)), 0, &mut h);
        m.tick(Some(clip(0xa, true)), 10, &mut h);
        h.calls.clear();
        m.tick(Some(clip(0xb, false)), 20, &mut h);
        assert_eq!(h.calls, vec!["stop a", "remove a", "request b"]);
        m.tick(Some(clip(0xb, false)), 30, &mut h);
        assert_eq!(h.calls.last().unwrap(), "play b flags 2", "one-shot holds its last frame");
    }

    #[test]
    fn load_timeout_fails_and_releases() {
        let mut h = Fake { loaded_after: u32::MAX, ..Fake::default() };
        let mut m = Machine::default();
        let a = clip(0xa, true);
        m.tick(Some(a), 0, &mut h);
        m.tick(Some(a), REQUEST_EVERY_MS, &mut h);
        m.tick(Some(a), LOAD_TIMEOUT_MS + 1, &mut h);
        assert!(matches!(m.status(), Status::Failed(_)));
        assert!(m.held().is_empty());
        assert_eq!(h.calls, vec!["request a", "request a", "remove a"]);
        // stays failed (no retry loop) until the tab asks again
        m.tick(Some(a), LOAD_TIMEOUT_MS + 100, &mut h);
        assert_eq!(h.calls.len(), 3);
        m.tick(None, LOAD_TIMEOUT_MS + 200, &mut h);
        assert_eq!(m.status(), Status::Idle);
    }

    #[test]
    fn frozen_block_unfreezes_in_place_and_refreezes_on_stop() {
        let mut h = Fake { play_ok: true, needs_unfreeze: true, frozen: true, ..Fake::default() };
        let mut m = Machine::new(Unfreeze::Auto);
        let a = clip(0xa, true);
        m.tick(Some(a), 0, &mut h);
        m.tick(Some(a), 1, &mut h);
        m.tick(Some(a), 1 + CHECK_AFTER_MS, &mut h);
        assert!(matches!(m.phase, Phase::Checking { unfrozen: false, .. }));
        m.tick(Some(a), 1 + CHECK_LIMIT_MS, &mut h);
        assert!(matches!(m.phase, Phase::Checking { unfrozen: true, .. }));
        m.tick(Some(a), 1 + CHECK_LIMIT_MS + CHECK_AFTER_MS, &mut h);
        assert_eq!(m.phase, Phase::Playing { c: a, unfrozen: true, confirmed: true, checked: 1 + CHECK_LIMIT_MS + CHECK_AFTER_MS });
        m.release(true, &mut h);
        assert!(h.frozen);
        assert_eq!(h.calls, vec!["request a", "play a flags 1", "stop a", "frozen false", "play a flags 1", "stop a", "frozen true", "remove a"]);
    }

    #[test]
    fn never_unfreeze_ends_unconfirmed_and_play_refusal_fails() {
        let mut h = Fake { play_ok: true, needs_unfreeze: true, frozen: true, ..Fake::default() };
        let mut m = Machine::new(Unfreeze::Never);
        let a = clip(0xa, true);
        m.tick(Some(a), 0, &mut h);
        m.tick(Some(a), 1, &mut h);
        m.tick(Some(a), 1 + CHECK_LIMIT_MS, &mut h);
        assert_eq!(m.status(), Status::Unconfirmed);
        assert!(!h.calls.iter().any(|c| c.starts_with("frozen")));
        let mut h = Fake { play_ok: false, ..Fake::default() };
        let mut m = Machine::new(Unfreeze::Always);
        m.tick(Some(a), 0, &mut h);
        m.tick(Some(a), 1, &mut h);
        assert!(matches!(m.status(), Status::Failed(_)));
        assert_eq!(h.calls, vec!["request a", "frozen false", "play a flags 1", "frozen true"]);
    }

    #[test]
    fn params_use_the_menyoo_layout() {
        let b = scripted_anim_params(&Clip { dict: 0x0ed2_0e6a, clip: 0xe58b_a1fc, looped: true, upper: false });
        let f = |at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let u = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        assert_eq!((u(0x08), u(0x0C)), (0x0ed2_0e6a, 0xe58b_a1fc));
        assert_eq!((f(0x10), f(0x14), f(0x18)), (0.0, 1.0, 1.0), "phase 0, rate 1 (forward), weight 1");
        assert_eq!(u(0x1C), 0, "no filter hash");
        assert_eq!((f(0x20), f(0x24), f(0x50)), (8.0, 8.0, 8.0), "positive blends");
        assert_eq!(u(0x28) as i32, -1, "whole clip");
        assert_eq!(u64::from_le_bytes(b[0x38..0x40].try_into().unwrap()), FLAG_LOOP);
        assert_eq!(u64::from_le_bytes(b[0x40..0x48].try_into().unwrap()), 0);
        assert_eq!(u(0x00) | u(0x04), 0);
        let up = scripted_anim_params(&Clip { dict: 1, clip: 2, looped: false, upper: true });
        assert_eq!(u64::from_le_bytes(up[0x38..0x40].try_into().unwrap()), FLAG_HOLD);
        assert_eq!(u64::from_le_bytes(up[0x40..0x48].try_into().unwrap()), 1, "upper body: secondary slot");
    }

    #[test]
    fn default_never_unfreezes_and_plays_once() {
        assert_eq!(Unfreeze::default(), Unfreeze::Never);
        assert_eq!(Unfreeze::parse("auto"), Unfreeze::Auto);
        assert_eq!(Unfreeze::parse("junk"), Unfreeze::Never);
        // run 38: IS_ENTITY_PLAYING_ANIM never says yes; the copy stays frozen, one play, no unfreeze, no replay
        let mut h = Fake { play_ok: true, needs_unfreeze: true, frozen: true, ..Fake::default() };
        let mut m = Machine::default();
        let a = clip(0xa, true);
        let mut t = 0;
        while t <= 30_000 {
            m.tick(Some(a), t, &mut h);
            t += 16;
        }
        assert_eq!(m.status(), Status::Unconfirmed);
        assert_eq!(m.plays(), 1);
        assert_eq!(h.calls, vec!["request a", "play a flags 1"]);
    }

    #[derive(Default)]
    struct Logged {
        f: Fake,
        logs: Vec<(String, u64)>,
        now: u64,
    }
    impl AnimHost for Logged {
        fn request_dict(&mut self, d: u32) -> bool {
            self.f.request_dict(d)
        }
        fn dict_loaded(&mut self, d: u32) -> Option<bool> {
            self.f.dict_loaded(d)
        }
        fn remove_dict(&mut self, d: u32) {
            self.f.remove_dict(d)
        }
        fn play(&mut self, c: &Clip) -> bool {
            self.f.play(c)
        }
        fn stop(&mut self, c: &Clip) {
            self.f.stop(c)
        }
        fn is_playing(&mut self, c: &Clip) -> Option<bool> {
            self.f.is_playing(c)
        }
        fn set_frozen(&mut self, f: bool) -> bool {
            self.f.set_frozen(f)
        }
        fn hold_place(&mut self) {}
        fn log(&mut self, ev: &str, _: String) {
            self.logs.push((ev.to_string(), self.now));
        }
    }

    #[test]
    fn a_continuous_play_logs_one_play_then_confirmations_at_most_every_2s() {
        let mut h = Logged { f: Fake { play_ok: true, frozen: true, ..Fake::default() }, ..Logged::default() };
        let mut m = Machine::default();
        let a = clip(0xa, true);
        let mut t = 0;
        while t <= 20_000 {
            h.now = t;
            m.tick(Some(a), t, &mut h);
            t += 16;
        }
        let plays = h.logs.iter().filter(|(e, _)| e == "anim_play").count();
        assert_eq!(plays, 1);
        let ok: Vec<u64> = h.logs.iter().filter(|(e, _)| e == "anim_playing").map(|(_, t)| *t).collect();
        assert!(ok.len() >= 9, "{ok:?}");
        assert!(ok.windows(2).all(|w| w[1] - w[0] >= CONFIRM_EVERY_MS), "{ok:?}");
        assert_eq!(m.plays(), 1);
        // the game ends it: logged once, not played again
        h.f.playing = false;
        while t <= 30_000 {
            h.now = t;
            m.tick(Some(a), t, &mut h);
            t += 16;
        }
        assert_eq!(h.logs.iter().filter(|(e, _)| e == "anim_not_playing").count(), 1);
        assert_eq!(h.logs.iter().filter(|(e, _)| e == "anim_play").count(), 1);
        assert_eq!(m.status(), Status::Unconfirmed);
    }

    #[test]
    fn release_without_target_only_removes_dictionaries() {
        let mut h = Fake { play_ok: true, ..Fake::default() };
        let mut m = Machine::default();
        m.tick(Some(clip(0xa, true)), 0, &mut h);
        m.tick(Some(clip(0xa, true)), 1, &mut h);
        h.calls.clear();
        m.release(false, &mut h);
        assert_eq!(h.calls, vec!["remove a"]);
        assert_eq!(m.phase, Phase::Idle);
    }

    #[test]
    fn the_research_list_parses_if_present() {
        // local research data (Menyoo, not redistributed): checked only when the file is on this machine
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../findings/CN-anims/menyoo-3.7.0-animations.tsv");
        let Ok(t) = std::fs::read_to_string(p) else { return };
        let (e, w) = parse_tsv(&t);
        assert_eq!((e.len(), w.len()), (141, 0));
        assert_eq!(e.iter().filter(|e| e.adult).count(), 23);
        let cats = categories(&e, false);
        assert_eq!(cats[0], "Dances");
        assert!(!cats.iter().any(|c| c == "Strip & Pole"));
        assert_eq!(entries_in(&e, "Dances", false, &[]).len(), 28 - 9);
    }

    #[test]
    fn the_v2_list_parses_if_present() {
        // local research data (findings/CN-anims/villain-wear-anims-v2.tsv): the 141 v1 rows first, then the resolved scenario rows
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../findings/CN-anims/villain-wear-anims-v2.tsv");
        let Ok(t) = std::fs::read_to_string(p) else { return };
        let (e, w) = parse_tsv(&t);
        assert_eq!(w.len(), 0, "{w:?}");
        assert!(e.len() >= 141 + 1000, "{}", e.len());
        let v1 = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../findings/CN-anims/villain-wear-anims.tsv");
        if let Ok(t1) = std::fs::read_to_string(v1) {
            let (e1, _) = parse_tsv(&t1);
            assert_eq!(&e[..141], &e1[..]);
        }
        assert_eq!(categories(&e, false)[0], "Dances");
        // club dances first in Dances
        let d = entries_in(&e, "Dances", false, &[]);
        assert!(e[d[0]].club);
    }
}
