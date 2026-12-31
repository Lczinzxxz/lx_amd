//! "A lead wears": a lead (Lucia or Jason) stays who they are (model, animations, phone, story
//! state) and is dressed in another character's look. Ported from the Vicky mod's
//! `playermodel.rs` (alpha 3.2), the part the released mod uses, and widened from "Lucia wears
//! cs_vicki" to either lead and any character of `settings::roster`. Game build 1.0.2.1;
//! addresses are offsets from the image's base (RVAs from the preferred base 0x140000000).
//!
//! Wherever a ped of a lead's model is dressed (`+0x2778520` dresses one that exists,
//! `+0xdc3fb0` builds one dressed), the appearance handed over is replaced by the other
//! character's look. The look's files are asked for with `+0x5bafa20`, again in every session.
//! A change of the character, of the look, or of the mod on/off asks the game to dress the
//! player at once through `+0x19e4e60`; that happens on the game's own thread, in the
//! every-frame hook.
//!
//! The wardrobe switch of each lead lets the game's own composed outfits through, but never
//! one with no body in it (the guard in `worn`). Lucia's only, as in the Vicky mod: AUTO (an
//! outfit with her own body is replaced), and the way back when the mod is off (a composed
//! outfit that holds none of her own body is replaced by her own default look). For Jason
//! nothing is done when he wears no character.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::{AcqRel, Acquire, Relaxed, Release}};

use super::hook::{self, Patch, Regs};
use super::mem;
use super::settings::{self, Wardrobe};
use crate::wears_logic::{clothes_after, lucias_body, made_for_body, TitleChange, TitleHair, LUCIA_BODY};

fn say(text: std::fmt::Arguments) {
    // One formatting pass (the prefix included), not a String and then a second copy of it in `super::log`.
    crate::log(&format!("pswap: {text}"));
}

/// Where the game keeps its models: a key-to-number map and the models' records.
const MAP_COUNT: usize = 0x076d_5cd4;
const MAP_BUCKETS: usize = 0x076d_5cd8;
const IN_USE: usize = 0x076d_5cc0;
const RECORDS: usize = 0x076d_5c98;
const STRIDE: usize = 0x076d_5ca0;
const BUCKET: usize = 0x58;
const NO_MODEL: u32 = 0x3f_ffff;

const LOCAL_PLAYER: usize = 0x0ab5_6e38;
/// The make-the-player routine: `push rsi; push rdi; push rbx; sub rsp, 0x1c0`.
const CREATE_PLAYER: usize = 0x0267_38d0;
const CREATE_PLAYER_PROLOGUE: [u8; 10] = [0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0xC0, 0x01, 0x00, 0x00];
const APPLY_OUTFIT: usize = 0x0277_8520;
const APPLY_OUTFIT_PROLOGUE: [u8; 19] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x08, 0x01, 0x00, 0x00];
const BUILD_PED: usize = 0x00dc_3fb0;
const BUILD_PED_PROLOGUE: [u8; 14] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x60];
/// The call of the dress routine in the game's wrapper `+0x19e4e60`.
const WRAPPER_DRESS_SITE: usize = 0x019e_4ec8;
/// The game's every-frame removal of peds: `call +0xc4ce10` at `+0x21f1fe4`.
const EVERY_FRAME_SITE: usize = 0x021f_1fe4;
const EVERY_FRAME_TARGET: usize = 0x00c4_ce10;
const DEFAULT_LOOK: usize = 0x05b5_6080;
const REQUEST_METAPED_ASSET: usize = 0x007a_0e80;
const IS_RESIDENT: usize = 0x019e_4dd0;
const OUTFIT_REQUEST: usize = 0x0279_93d0;
const OWNER_SCRIPT: i32 = 6;
const OUTFIT_RECORD_OF: usize = 0x0277_8940;
const DRESS: usize = 0x019e_4e60;
const DRESS_RETRY_TICKS: usize = 300;
/// Where a model record keeps the hash its outfits are filed under.
const RECORD_WARDROBE: usize = 0x21c;
/// Where a model record keeps its state, and the bit the title asks of a model before it builds a ped from it
/// (`+0x5f30e0`, called at `+0xdc3f71`): seen set on a lead's own loaded model and clear on one never asked for. The
/// build hook is on the routine called next, so a model number the hook puts in is not checked by the title.
const RECORD_STATE: usize = 0x84;
const STATE_LOADED: u8 = 8;
/// A character has at most this many looks, as far as is looked.
const MOST_LOOKS: usize = 128;

/// Vicki, and her base skin: one look more than the game gives her (number 15, after her 0 to
/// 14), made of her last look without its clothes and without her lipstick layer. The Vicky
/// mod's Darner builds had it in the place of look 14 by a rule on her outfit file as it was
/// read (alpha 1 to 3.2); a DLL cannot sit there, and the user wants look 14 left as the game
/// has it. So the look is put together by the game's own composer, as its wardrobe makes one.
/// The four: the bottoms `5981b546` and `54451fcd`, the mesh shrug `11a1bdcf`, the heels
/// `b9871841`. NOT `4ddc4266`: the Darner builds' rule switched it off too ("her lipstick
/// layer", for a pale patch on the upper lip), and test 1 of 2026-12-06 left it out: the
/// skin detail colour layer was gone with it (the user; look 14 with the
/// piece, on the same CNF 1.2.0, has the colour and clean lips). It is the colour layer of
/// those places as well as of the lips, as the first reading of 2026-12-02 had it ("the
/// chest's surface"), and the version the user chose then (test E) kept it.
const VICKI_KEY: u64 = 0x6307_3d1e_e4a0_783a;
const BASE_SKIN_OFF: [u32; 4] = [0x5981_b546, 0x5445_1fcd, 0x11a1_bdcf, 0xb987_1841];

const LUCIA_KEY: u64 = 0x6b13_b6b4_3f95_9856;
const JASON_KEY: u64 = 0xfbf1_dae4_1545_b75d;

static BASE: AtomicUsize = AtomicUsize::new(0);
static UNLOADING: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicU32 = AtomicU32::new(0);
static EVERY_FRAME_HOOKED: AtomicBool = AtomicBool::new(false);
static PATCHES: Mutex<Vec<Patch>> = Mutex::new(Vec::new());
/// Our link in the host's detour chain on the dress routine; None when it is hooked with a jump of our own.
static DRESS_LINK: Mutex<Option<u64>> = Mutex::new(None);
/// What the link goes on to: the next detour of the chain, or the title's routine.
static DRESS_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static WEARS_SAID: AtomicU64 = AtomicU64::new(0);

struct BusyGuard;

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, AcqRel);
    }
}

/// Whether Protagonist Swap's own every-frame hook (`EVERY_FRAME_SITE`) is installed and active.
pub(crate) fn has_every_frame_hook() -> bool {
    EVERY_FRAME_HOOKED.load(Acquire)
}

/// When each lead's character was last retried after "no looks of its own" (ms since the first call).
static NO_LOOKS_RETRY: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// This thread has a game thread block, so game code may run on it (`crate::platform::on_game_thread`).
fn on_game_thread() -> bool {
    crate::platform::on_game_thread()
}

fn retry_due(lead: usize) -> bool {
    static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let now = T0.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1;
    let last = NO_LOOKS_RETRY[lead.min(1)].load(Relaxed);
    if last != 0 && now.saturating_sub(last) < 2000 {
        return false;
    }
    NO_LOOKS_RETRY[lead.min(1)].store(now, Relaxed);
    true
}
static WEARS_LAST: Mutex<Option<((u64, [u8; 12], u8, u32), std::time::Instant)>> = Mutex::new(None);
static WEARS_SKIPPED: AtomicU64 = AtomicU64::new(0);
const WEARS_RUN: std::time::Duration = std::time::Duration::from_millis(1000);
/// The game insisting on an outfit of its own (`Lead::insists`): for each lead, the outfits
/// (by filed hash) replaced lately, each with when it was last asked for and how many times in
/// a row.
static INSIST: Mutex<[Vec<(u32, std::time::Instant, u32)>; 2]> = Mutex::new([Vec::new(), Vec::new()]);
/// Asked for again within this long, a replaced outfit counts as asked for in a row.
const INSIST_GAP: std::time::Duration = std::time::Duration::from_millis(5000);
/// This many times in a row and the game is taken to insist. Our own games asked for the same
/// outfit three times in a row at most (logs of 2026-12-06 and 07); the reported one never stopped.
const INSIST_TIMES: u32 = 6;
/// Whether an insisted request is answered "done" without the call (test 2). Off: see
/// `dress_called`.
const INSIST_DONE: bool = false;
/// A look's pieces: {component, wardrobe} pairs.
type Pieces = Vec<(u32, u32)>;
/// The pieces of the looks read this session, by look id and filed hash. Emptied when a
/// session starts.
static PIECES_SEEN: std::sync::LazyLock<Mutex<std::collections::HashMap<(u32, u32), Option<Pieces>>>> = std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
/// The game's outfits the guard has replaced this session (id, filed), each said once.
static GUARDED: std::sync::LazyLock<Mutex<std::collections::HashSet<(u32, u32)>>> = std::sync::LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));
/// Set while our own code runs on the game's thread in the every-frame hook.
static IN_TICK: AtomicBool = AtomicBool::new(false);
static TICKS: AtomicU64 = AtomicU64::new(0);

/// How it stands with the character a lead is to wear, for the menu.
pub const NOT_YET: usize = 0;
pub const READY: usize = 1;
pub const NO_LOOKS: usize = 2;
pub const NOT_FOUND: usize = 3;

/// One of the two leads, and what is known of the character they wear.
pub struct Lead {
    index: usize,
    name: &'static str,
    key: u64,
    /// The lead's own model: its record and number, and its own default look (16 bytes of
    /// ours); 0 until the game's model map has it.
    record: AtomicUsize,
    number: AtomicUsize,
    own_look: AtomicUsize,
    /// The 16 bytes of ours that hold the other character's look, handed to the game.
    look: AtomicUsize,
    /// The character those bytes are of (its model key; 0: none taken yet), the hash its looks
    /// are filed under, how many looks it has, and how it stands ([`READY`], ...).
    other: AtomicU64,
    /// That character's own model (number and record), for "swap places": peds of it are
    /// dressed as the lead. `NO_MODEL` and 0 while no character is taken.
    other_number: AtomicUsize,
    other_record: AtomicUsize,
    /// Cleared when a session starts: the lead's own look's files are then asked for again
    /// for the character's model.
    stand_in_asked: AtomicBool,
    /// Cleared when a session starts: "body: theirs" then asks for the look's files again.
    body_asked: AtomicBool,
    /// "Body: theirs": set when a ped of this lead kept the lead's own model because the character's was not loaded
    /// (`body_in`); cleared when a session starts.
    body_kept: AtomicBool,
    filed: AtomicUsize,
    looks: AtomicUsize,
    status: AtomicUsize,
    busy: AtomicBool,
    /// Cleared when a session starts: the look's files are then asked for again.
    loaded: AtomicBool,
    /// The pieces of the look the lead wears now (the other character's body and clothes), for
    /// the guard against outfits with no body. Empty: not known.
    wearing_pieces: Mutex<Pieces>,
    /// The base skin (see [`BASE_SKIN_OFF`]): the composer's state the look lives in (0: none
    /// yet), the 16 bytes of ours that hold the character's last look (its files are the base
    /// skin's), whether the base skin is what the lead wears now, whether it has been made in
    /// this session, whether the state is of a session before, and whether the player is still
    /// to be dressed in it.
    skin_state: AtomicUsize,
    skin_files: AtomicUsize,
    skin_worn: AtomicBool,
    skin_made: AtomicBool,
    skin_stale: AtomicBool,
    /// Remaining ticks to retry dressing the player after `put_on()` or `take_off()`.
    dress_retry: AtomicUsize,
    /// True once `is_resident` has been observed during the active retry cycle (so the first resident tick dresses immediately).
    retry_seen_res: AtomicBool,
    /// True when the pending retry is for the lead's own default look (`take_off`), false for the swapped look (`put_on`).
    retry_own: AtomicBool,
    /// What the every-frame hook last acted on: the character's key, the look, whether off.
    seen: Mutex<Option<(u64, usize, bool)>>,
}

impl Lead {
    const fn new(index: usize, name: &'static str, key: u64) -> Lead {
        Lead {
            index,
            name,
            key,
            record: AtomicUsize::new(0),
            number: AtomicUsize::new(NO_MODEL as usize),
            own_look: AtomicUsize::new(0),
            look: AtomicUsize::new(0),
            other: AtomicU64::new(0),
            other_number: AtomicUsize::new(NO_MODEL as usize),
            other_record: AtomicUsize::new(0),
            stand_in_asked: AtomicBool::new(false),
            body_asked: AtomicBool::new(false),
            body_kept: AtomicBool::new(false),
            filed: AtomicUsize::new(0),
            looks: AtomicUsize::new(0),
            status: AtomicUsize::new(NOT_YET),
            busy: AtomicBool::new(false),
            loaded: AtomicBool::new(true),
            wearing_pieces: Mutex::new(Vec::new()),
            skin_state: AtomicUsize::new(0),
            skin_files: AtomicUsize::new(0),
            skin_worn: AtomicBool::new(false),
            skin_made: AtomicBool::new(false),
            skin_stale: AtomicBool::new(false),
            dress_retry: AtomicUsize::new(0),
            retry_seen_res: AtomicBool::new(false),
            retry_own: AtomicBool::new(false),
            seen: Mutex::new(None),
        }
    }
}

static LEADS: [Lead; settings::LEADS] = [Lead::new(0, "Lucia", LUCIA_KEY), Lead::new(1, "Jason", JASON_KEY)];

/// Villain Wear 12-13: put lead `index`'s chosen look on again at the next tick, even with its number unchanged (an
/// Outfits card of the look already chosen, worn over a custom combination).
static REDRESS: [AtomicBool; settings::LEADS] = [const { AtomicBool::new(false) }; settings::LEADS];
/// Story-cast model key queued by the Models browser preview so `tick()` pre-streams its look files before Apply.
static PREFETCH_KEY: [AtomicU64; settings::LEADS] = [const { AtomicU64::new(0) }; settings::LEADS];

/// A lead's character, look or mod-off setting has changed and the tick has not dressed it yet, or a dress is still
/// being retried. Villain Wear's preview waits while this holds before it reads the player's new outfit; a pick of
/// what is already worn changes nothing, so it does not wait.
pub fn dress_pending() -> bool {
    LEADS.iter().any(|lead| {
        lead.dress_retry.load(Relaxed) > 0
            || lead.seen.try_lock().map_or(true, |seen| seen.is_some_and(|before| before != wanted(lead)))
    })
}

/// What the tick dresses lead `lead` for: (character key, look, as the game has them).
fn wanted(lead: &Lead) -> (u64, usize, bool) {
    let key = settings::character(lead.index).key;
    (key, settings::look(lead.index), settings::restore() || key == 0)
}

pub fn prefetch_story(lead: usize, key: u64) {
    if let Some(slot) = PREFETCH_KEY.get(lead) {
        slot.store(key, Relaxed);
    }
}

pub fn redress(index: usize) {
    if let Some(r) = REDRESS.get(index) {
        r.store(true, Relaxed);
    }
}

/// Whether lead `index` (0 Lucia, 1 Jason) wears another character's look through Protagonist Swap now.
pub fn lead_wears_other(index: usize) -> bool {
    LEADS.get(index).is_some_and(Lead::wearing)
}

/// How many looks the mod adds to those of the character a lead is to wear: Vicki's base skin.
pub fn extra_looks(lead: usize) -> usize {
    usize::from(settings::character(lead).key == VICKI_KEY && crate::addon_host::is_loaded())
}

fn at(rva: usize) -> usize {
    BASE.load(Relaxed) + rva
}

#[derive(Clone, Copy)]
struct Model {
    number: u32,
    record: usize,
}

fn record_of(number: u32) -> Option<usize> {
    if number == NO_MODEL {
        return None;
    }
    let in_use = mem::u64(at(IN_USE))? as usize;
    if mem::u8(in_use + (number >> 3) as usize)? >> (number & 7) & 1 == 0 {
        return None;
    }
    let records = mem::u64(at(RECORDS))? as usize;
    let stride = mem::u32(at(STRIDE))? as usize;
    if records == 0 {
        return None;
    }
    let record = mem::u64(records + number as usize * stride)? as usize;
    (record != 0).then_some(record)
}

/// The model's looks: the hash they are filed under, and how many there are, numbers from 0 for as long as the
/// look is filed under the model's own hash and is not the first one again.
fn own_looks(m: &Model) -> (u32, usize) {
    let filed = mem::u32(m.record + RECORD_WARDROBE).unwrap_or(0);
    let mut count = 0;
    let mut first = 0u32;
    while filed != 0 && count < MOST_LOOKS {
        let (look, under) = look_of(m.number, count);
        let id = u32::from_le_bytes([look[0], look[1], look[2], look[3]]);
        if under != filed || (count > 0 && id == first) {
            break;
        }
        if count == 0 {
            first = id;
        }
        count += 1;
    }
    (filed, count)
}

/// Whether a lead could wear the model of `key` this way: (model number, filed hash, looks). None: not a model.
/// Read only, on the game's thread.
pub fn looks_of(key: u64) -> Option<(u32, u32, usize)> {
    let m = lookup(key)?;
    let (filed, count) = own_looks(&m);
    Some((m.number, filed, count))
}

/// The model of `key`, the way the game's own lookup goes through its map.
fn lookup(key: u64) -> Option<Model> {
    let buckets = u64::from(mem::u32(at(MAP_COUNT))?);
    if key == 0 || buckets == 0 {
        return None;
    }
    let bucket = at(MAP_BUCKETS) + (key % buckets) as usize * BUCKET;
    let entries = (mem::u32(bucket + 4)? as usize).min(1 << 20);
    let (keys, numbers) = (mem::u64(bucket + 8)? as usize, mem::u64(bucket + 0x18)? as usize);
    let i = (0..entries).find(|&i| mem::u64(keys + i * 8) == Some(key))?;
    let number = mem::u32(numbers + i * 4)? & NO_MODEL;
    Some(Model { number, record: record_of(number)? })
}

fn local_player() -> u64 {
    mem::u64(at(LOCAL_PLAYER)).unwrap_or(0)
}

type DefaultLook = unsafe extern "win64" fn(*mut u8, u32, u32);
type OutfitRecordOf = unsafe extern "win64" fn(*const u8) -> u64;
type Dress = unsafe extern "win64" fn(u64, *const u8, u8, u64, *const u8, *const u8) -> u8;

/// The game's routines this calls, on its own threads, with the arguments its own code gives them.
fn default_look() -> DefaultLook {
    unsafe { std::mem::transmute(at(DEFAULT_LOOK)) }
}

/// A model's look of that number, as the game's routine fills it (12 bytes of the 16), and the
/// hash it is filed under.
fn look_of(number: u32, index: usize) -> ([u8; 16], u32) {
    let mut look = [0u8; 16];
    // SAFETY: the game's routine that fills a model's default appearance, 16 bytes of ours.
    unsafe { default_look()(look.as_mut_ptr(), number, index as u32) };
    (look, u32::from_le_bytes([look[4], look[5], look[6], look[7]]))
}

/// Non-blocking outfit file request (`OUTFIT_REQUEST`, `+0x27993d0`). Safe inside the `APPLY_OUTFIT` hook:
/// unlike `LOAD_LOOK` (`+0x5bafa20`), it never calls blocking `0x59634c0(0x1f)` which trips `int3` at `+0x9d9c1f`
/// when the global streaming scratch buffer lock `[+0x764b400]+0xc` is already held (e.g. item-wheel mask removal).
fn request_look_async(state: u32) {
    type OutfitRequest = unsafe extern "win64" fn(u32, i32, *const u64, *const u64) -> bool;
    let (done, failed) = ([0u64; 4], [0u64; 4]);
    unsafe {
        let f: OutfitRequest = std::mem::transmute(at(OUTFIT_REQUEST));
        let _ = crate::guard::guarded(|| f(state, OWNER_SCRIPT, done.as_ptr(), failed.as_ptr()));
    }
}

#[repr(C, align(16))]
struct Align16<const N: usize>([u8; N]);

/// Non-blocking, fault-guarded look asset request (`RequestMetaPedAsset`, `+0x007a_0e80`).
/// Replaces blocking `LOAD_LOOK` (`+0x05ba_fa20`), which trips `int3` (`0x80000003`) when the streaming scratch buffer
/// lock is held.
fn ask_files(_number: u32, look: usize) {
    if look < 0x1_0000 || BASE.load(Relaxed) == 0 {
        return;
    }
    let mut key = Align16([0u8; 16]);
    if !mem::bytes(look, &mut key.0[..12]) {
        return;
    }
    let mut out = Align16([0u8; 32]);
    let pos = Align16([0u8; 16]);
    let (done, failed) = (Align16([0u8; 32]), Align16([0u8; 32]));
    type RequestMetaPedAsset = unsafe extern "win64" fn(*mut u8, *const u8, u32, *const u8, *const u8, *const u8);
    // SAFETY: RequestMetaPedAsset with aligned local key, zeroed position and delegate blocks; fault-guarded.
    let f: RequestMetaPedAsset = unsafe { std::mem::transmute(at(REQUEST_METAPED_ASSET)) };
    let _ = crate::guard::guarded(|| unsafe {
        f(out.0.as_mut_ptr(), key.0.as_ptr(), 0, pos.0.as_ptr(), done.0.as_ptr(), failed.0.as_ptr());
    });
}

/// Asks the game to dress the ped at `player` in the whole look at `look` (DirectEquipItem mode 2 with the look's
/// outfit-record token, as the game's own wrapper `+0x19e4e60` passes them). True when the game took it.
fn dress_in(player: u64, look: usize, what: &str) -> bool {
    // SAFETY: two of the game's routines with the arguments its own code gives them.
    let (record_of, dress): (OutfitRecordOf, Dress) = unsafe { (std::mem::transmute(at(OUTFIT_RECORD_OF)), std::mem::transmute(at(DRESS))) };
    // SAFETY: as above, on the game's own thread, fault-guarded.
    let Ok(record) = crate::guard::guarded(|| unsafe { record_of(look as *const u8) } as usize) else {
        say(format_args!("  outfit record lookup of {what} faulted: will retry"));
        return false;
    };
    let Some(token) = mem::u64(record + 0x3d8).filter(|_| record >= 0x1_0000) else {
        say(format_args!("  the outfit record of {what} was not found: it shows when the game next dresses them"));
        return false;
    };
    let (b0, b1) = (Align16([0u8; 32]), Align16([0u8; 32]));
    // SAFETY: as above; the blocks are ours, 16-byte aligned and empty, fault-guarded.
    let Ok(done) = crate::guard::guarded(|| unsafe { dress(player, look as *const u8, 2, token, b0.0.as_ptr(), b1.0.as_ptr()) }) else {
        say(format_args!("  dressing the ped at {player:#x} in {what} faulted: will retry"));
        return false;
    };
    say(format_args!("  the game was asked to dress the ped at {player:#x} in {what}: {}", if done != 0 { "taken" } else { "refused" }));
    let is_base_ped = crate::preview_copy::BASE_SRC.load(Acquire) == crate::preview_copy::BASE_PED_PTR
        && player as usize == crate::preview_copy::BASE_PED.load(Acquire);
    if done != 0 && (player == local_player() || is_base_ped) && crate::preview_copy::WANT.load(Relaxed) {
        crate::coll_dress::mark_player_pairs_stale();
        crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::Rebase);
    }
    done != 0
}

/// Whether the look's files are currently resident (`IsResident`, `+0x019e_4dd0`), fault-guarded.
fn is_resident(look: usize) -> bool {
    if look < 0x1_0000 || BASE.load(Relaxed) == 0 {
        return false;
    }
    let mut key = Align16([0u8; 16]);
    if !mem::bytes(look, &mut key.0[..12]) {
        return false;
    }
    type IsResident = unsafe extern "win64" fn(*const u8) -> u8;
    // SAFETY: IsResident reading our aligned copy of the 12-byte look key; fault-guarded.
    let f: IsResident = unsafe { std::mem::transmute(at(IS_RESIDENT)) };
    crate::guard::guarded(|| unsafe { f(key.0.as_ptr()) }).is_ok_and(|r| r != 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetryAction {
    Wait,
    ReAsk,
    Dress,
    Done,
}

/// Decides what the every-frame dress retry does given remaining ticks `left`, residency of the target look,
/// and whether residency had already been seen on an earlier retry tick.
/// The first tick a look becomes resident always dresses immediately; subsequent retries throttle to every 5 ticks.
fn retry_action(left: usize, resident: bool, first_resident: bool) -> RetryAction {
    if left == 0 {
        RetryAction::Done
    } else if resident {
        if first_resident || left == DRESS_RETRY_TICKS - 1 || left % 5 == 0 {
            RetryAction::Dress
        } else {
            RetryAction::Wait
        }
    } else if left % 30 == 0 {
        RetryAction::ReAsk
    } else if left % 10 == 0 {
        RetryAction::Dress
    } else {
        RetryAction::Wait
    }
}

impl Lead {
    /// The lead's own model, once the game's model map has it: its record, its number, and
    /// its own default look.
    fn known(&self) -> bool {
        if self.record.load(Relaxed) != 0 {
            return true;
        }
        let Some(own) = lookup(self.key) else {
            return false;
        };
        if self.busy.swap(true, Relaxed) {
            return false;
        }
        if self.record.load(Relaxed) == 0 {
            let look: &'static mut [u8; 16] = Box::leak(Box::new(look_of(own.number, 0).0));
            self.own_look.store(look.as_ptr() as usize, Relaxed);
            self.number.store(own.number as usize, Relaxed);
            self.record.store(own.record, Relaxed);
        }
        self.busy.store(false, Relaxed);
        true
    }

    /// Whether the lead is to wear another character now, and that character's look is taken.
    fn wearing(&self) -> bool {
        let key = settings::character(self.index).key;
        // owner 12-13 crash (Apply Vicki; the 2 s retry): `known` and `take` call game code, which needs the game's
        // thread block (GS base); other threads only read the last answer
        if !on_game_thread() {
            return key != 0 && !settings::restore() && self.record.load(Relaxed) != 0 && self.other.load(Relaxed) == key && self.status.load(Relaxed) == READY;
        }
        if key == 0 || settings::restore() || !self.known() {
            return false;
        }
        if self.other.load(Relaxed) == key {
            // owner 12-13 (spawned as Lucia, not Mandy): a character whose looks were not loaded yet when first taken
            // ("has no looks of its own") is taken again every 2 s instead of being given up for the session
            if self.status.load(Relaxed) != NO_LOOKS || !retry_due(self.index) {
                return self.status.load(Relaxed) == READY;
            }
        }
        if self.busy.swap(true, Relaxed) {
            return false;
        }
        let taken = self.take(key);
        self.busy.store(false, Relaxed);
        taken
    }

    /// Takes the character of `key`: counts its looks, takes the one asked for into our 16
    /// bytes, and has the game load that look's files for the lead's model.
    fn take(&self, key: u64) -> bool {
        let who = settings::character(self.index).name;
        self.other_number.store(NO_MODEL as usize, Relaxed);
        self.other_record.store(0, Relaxed);
        let Some(other) = lookup(key) else {
            self.looks.store(0, Relaxed);
            self.status.store(NOT_FOUND, Relaxed);
            self.other.store(key, Relaxed);
            say(format_args!("{} wears: {who} (key {key:#018x}) is not among the game's models: left as the game has them", self.name));
            return false;
        };
        let (filed, count) = own_looks(&other);
        if count == 0 {
            let again = self.other.load(Relaxed) == key && self.status.load(Relaxed) == NO_LOOKS;
            self.looks.store(0, Relaxed);
            self.status.store(NO_LOOKS, Relaxed);
            self.other.store(key, Relaxed);
            if !again { say(format_args!(
                "{} wears: {who} (model {}) has no looks of its own (filed under {filed:#010x}): cannot be worn, left as the game has them (tried again every 2 s)",
                self.name, other.number
            )); }
            return false;
        }
        // The look asked for: one of the character's own, or the one the mod adds after them
        // (Vicki's base skin); if that cannot be made, her last look.
        let asked = settings::look(self.index).min(count - 1 + extra_looks(self.index));
        let skin = if asked == count { self.base_skin(other.number, count, filed) } else { None };
        let index = if skin.is_some() { count } else { asked.min(count - 1) };
        let new = skin.unwrap_or_else(|| look_of(other.number, index).0);
        let look = match self.look.load(Relaxed) {
            0 => {
                let fresh: &'static mut [u8; 16] = Box::leak(Box::new([0u8; 16]));
                self.look.store(fresh.as_ptr() as usize, Relaxed);
                fresh.as_ptr() as usize
            }
            there => there,
        };
        // SAFETY: the 16 bytes of ours for this lead's look, written on the game's own thread.
        unsafe { std::ptr::copy_nonoverlapping(new.as_ptr(), look as *mut u8, 12) };
        self.skin_worn.store(skin.is_some(), Relaxed);
        if skin.is_none() {
            ask_files(self.number.load(Relaxed) as u32, look);
            self.note_pieces(look, who);
        }
        self.filed.store(filed as usize, Relaxed);
        self.looks.store(count, Relaxed);
        // `loaded` is left as it is: the files are asked for again when the lead's ped is
        // built this session, as the built-in mod and alpha 4.0 did.
        self.other_number.store(other.number as usize, Relaxed);
        self.other_record.store(other.record, Relaxed);
        self.stand_in_asked.store(false, Relaxed);
        self.status.store(READY, Relaxed);
        self.other.store(key, Relaxed);
        say(format_args!(
            "{} wears: peds of {}'s model {} (record {:#x}) are dressed as {who} in {:02x?} (model {}, look {index} of {count}); its files were asked for",
            self.name,
            self.name,
            self.number.load(Relaxed),
            self.record.load(Relaxed),
            &new[..12],
            other.number
        ));
        true
    }

    /// Whether `ped` has this lead's model record (or the swapped character's when `body_theirs` is on).
    fn matches_ped_model(&self, ped: usize) -> bool {
        if ped < 0x1_0000 {
            return false;
        }
        let model = mem::u64(ped + 0x20);
        let rec = self.record.load(Relaxed) as u64;
        if rec != 0 && model == Some(rec) {
            return true;
        }
        self.body_theirs() && {
            let other = self.other_record.load(Relaxed) as u64;
            other != 0 && model == Some(other)
        }
    }

    /// Finds the other protagonist's live real ped (`BASE_PED` while editing Partner, else the world ped pool,
    /// never `local_player()` and never our standing preview copy).
    fn partner_world_ped(&self, player: u64) -> Option<u64> {
        if crate::preview_copy::BASE_SRC.load(Acquire) == crate::preview_copy::BASE_PED_PTR {
            let base_ped = crate::preview_copy::BASE_PED.load(Acquire);
            if base_ped as u64 != player && !crate::preview_copy::is_lead_copy(base_ped) && self.matches_ped_model(base_ped) {
                return Some(base_ped as u64);
            }
        }
        let base = BASE.load(Relaxed);
        if base == 0 {
            return None;
        }
        crate::preview_copy::peds_of_model(base, self.key)
            .into_iter()
            .find(|&p| p as u64 != player && !crate::preview_copy::is_lead_copy(p) && self.matches_ped_model(p))
            .map(|p| p as u64)
    }

    /// Asks the game to dress the player (or the live partner ped when editing the other lead) in `look` at once.
    fn dress_player(&self, look: usize, what: &str) -> bool {
        if look < 0x1_0000 {
            return false;
        }
        let player = local_player();
        if player != 0 && self.matches_ped_model(player as usize) {
            return dress_in(player, look, what);
        }
        if let Some(partner) = self.partner_world_ped(player) {
            return dress_in(partner, look, what);
        }
        if crate::model_swap::busy() || crate::model_swap::playing_other() {
            return false;
        }
        say(format_args!("  the player is not {} now: it shows when the game next dresses them", self.name));
        true
    }

    /// After a change of the character or of the look, or the mod turned on: the look asked
    /// for is taken into the same 16 bytes, its files asked for, and the player dressed in it.
    fn put_on(&self) {
        if !self.wearing() {
            return;
        }
        let Some(other) = lookup(self.other.load(Relaxed)) else {
            return;
        };
        let count = self.looks.load(Relaxed).max(1);
        let asked = settings::look(self.index).min(count - 1 + extra_looks(self.index));
        let skin = if asked == count { self.base_skin(other.number, count, self.filed.load(Relaxed) as u32) } else { None };
        let index = if skin.is_some() { count } else { asked.min(count - 1) };
        let new = match skin {
            Some(made) => made,
            None => {
                let (new, under) = look_of(other.number, index);
                if under as usize != self.filed.load(Relaxed) {
                    say(format_args!("{} wears: {} has no look {index}: the look stays as it is", self.name, settings::character(self.index).name));
                    return;
                }
                new
            }
        };
        let look = self.look.load(Relaxed);
        // SAFETY: the 16 bytes of ours for this lead's look, written on the game's own thread.
        unsafe { std::ptr::copy_nonoverlapping(new.as_ptr(), look as *mut u8, 12) };
        self.skin_worn.store(skin.is_some(), Relaxed);
        if skin.is_none() {
            ask_files(self.number.load(Relaxed) as u32, look);
            self.note_pieces(look, settings::character(self.index).name);
        }
        say(format_args!(
            "{} wears: the look is now {:02x?} ({}, look {index}{})",
            self.name,
            &new[..12],
            settings::character(self.index).name,
            if skin.is_some() { ", the base skin" } else { "" }
        ));
        // Assets are requested asynchronously, so retry in `tick()` until resident and taken.
        let what = if skin.is_some() { "the base skin" } else { "the other look" };
        let dressed = is_resident(look) && self.dress_player(look, what);
        self.retry_own.store(false, Relaxed);
        self.retry_seen_res.store(false, Relaxed);
        self.dress_retry.store(if dressed { 0 } else { DRESS_RETRY_TICKS }, Relaxed);
    }

    /// The look whose files the worn look needs: itself, or for the base skin the character's
    /// last look (the base skin is that look with pieces left out).
    fn files_look(&self) -> usize {
        if self.skin_worn.load(Relaxed) { self.skin_files.load(Relaxed) } else { self.look.load(Relaxed) }
    }

    /// Vicki's base skin (see [`BASE_SKIN_OFF`]): her last look's pieces without the five, put
    /// together by the game's composer in a state of ours, which the look lives in until it is
    /// made again. `None`: it could not be made now.
    fn base_skin(&self, number: u32, count: usize, filed: u32) -> Option<[u8; 16]> {
        let who = settings::character(self.index).name;
        let (last, _) = look_of(number, count - 1);
        let files = match self.skin_files.load(Relaxed) {
            0 => {
                let fresh: &'static mut [u8; 16] = Box::leak(Box::new([0u8; 16]));
                self.skin_files.store(fresh.as_ptr() as usize, Relaxed);
                fresh.as_ptr() as usize
            }
            there => there,
        };
        // SAFETY: 16 bytes of ours, written on the game's own thread.
        unsafe { std::ptr::copy_nonoverlapping(last.as_ptr(), files as *mut u8, 12) };
        ask_files(self.number.load(Relaxed) as u32, files);
        let Some(whole) = look_pieces(files as u64).filter(|p| !p.is_empty()) else {
            say(format_args!("{} wears: {who}'s base skin: the pieces of look {} could not be read: not made", self.name, count - 1));
            return None;
        };
        let pieces: Pieces = whole.iter().filter(|p| !BASE_SKIN_OFF.contains(&p.0)).copied().collect();
        let c = composer();
        let mut out = Sixteen([0; 16]);
        let (place, blocks) = (Sixteen([0; 16]), [[0u8; 32]; 2]);
        let stale = self.skin_stale.swap(false, Relaxed);
        let mut made = false;
        // SAFETY: on the game's own thread, under the game's lock for its composer, with a state
        // that is ours; every call including lock/unlock is fault-guarded.
        if crate::guard::guarded(|| unsafe { (c.lock)(c.the_lock) }).is_ok() {
            let _ = crate::guard::guarded(|| unsafe {
                let mut state = self.skin_state.load(Relaxed) as u32;
                if state != 0 && stale {
                    // The state of the session before is given back first.
                    (c.clear)(state);
                    (c.release)(state);
                    state = 0;
                    self.skin_state.store(0, Relaxed);
                }
                if state == 0 {
                    let (mut fresh, mut reused) = (0u32, 0u8);
                    (c.alloc)(&mut fresh, &mut reused, 1);
                    if fresh != 0 && fresh != u32::MAX {
                        state = fresh;
                    }
                    self.skin_state.store(state as usize, Relaxed);
                }
                if state != 0 {
                    (c.clear)(state);
                    for piece in &pieces {
                        let pair = [piece.0, piece.1];
                        (c.add)(pair.as_ptr(), state, 0, 0);
                    }
                    let entry = (c.entry_of)(state) as usize;
                    if entry >= 0x1_0000 && mem::u32(entry + 4).is_some() {
                        if mem::u32(entry + 4) == Some(0) {
                            ((entry + 4) as *mut u32).write_unaligned(filed ^ 0x5a5a_0015);
                        }
                        (c.recompute)(entry as u64);
                        (c.make)(out.0.as_mut_ptr(), entry as u64, 1, place.0.as_ptr(), blocks[0].as_ptr(), blocks[1].as_ptr());
                        made = out.0[..8] != [0u8; 8];
                    }
                }
            });
            let _ = crate::guard::guarded(|| unsafe { (c.unlock)(c.the_lock) });
        }
        say(format_args!(
            "{} wears: {who}'s base skin: look {} has {} pieces, {} left out, {} put together: {}",
            self.name,
            count - 1,
            whole.len(),
            whole.len() - pieces.len(),
            pieces.len(),
            if made { format!("the look made is {:02x?}", &out.0[..12]) } else { "no look came of it".to_string() }
        ));
        if !made {
            return None;
        }
        if let Ok(mut held) = self.wearing_pieces.try_lock() {
            *held = pieces;
        }
        self.skin_made.store(true, Relaxed);
        Some(out.0)
    }

    /// In a new session the base skin's look is gone with the session before: made again at
    /// the first request to dress or build a ped, into the same 16 bytes.
    fn skin_again(&self) {
        if !self.skin_worn.load(Relaxed) || self.skin_made.load(Relaxed) {
            return;
        }
        let key = settings::character(self.index).key;
        if key == 0 || settings::restore() || self.other.load(Relaxed) != key || self.status.load(Relaxed) != READY {
            return;
        }
        let (Some(other), look) = (lookup(key), self.look.load(Relaxed)) else {
            return;
        };
        // Tried once a session: if it cannot be made, the look of the session before stays in
        // the 16 bytes and the guard decides.
        self.skin_made.store(true, Relaxed);
        if let Some(made) = self.base_skin(other.number, self.looks.load(Relaxed).max(1), self.filed.load(Relaxed) as u32) {
            // SAFETY: the 16 bytes of ours for this lead's look, written on the game's own thread.
            unsafe { std::ptr::copy_nonoverlapping(made.as_ptr(), look as *mut u8, 12) };
        }
    }

    /// The lead as the game has them again, at once: dressed in their own default look.
    fn take_off(&self) {
        let own = self.own_look.load(Relaxed);
        if !self.known() || own == 0 {
            return;
        }
        ask_files(self.number.load(Relaxed) as u32, own);
        let dressed = is_resident(own) && self.dress_player(own, "their own default look");
        self.retry_own.store(true, Relaxed);
        self.retry_seen_res.store(false, Relaxed);
        self.dress_retry.store(if dressed { 0 } else { DRESS_RETRY_TICKS }, Relaxed);
    }

    /// Has the game load the look's files for the lead's model if this session has not yet.
    fn files_this_session(&self, look: u64) {
        if self.loaded.swap(true, Relaxed) || look == 0 {
            return;
        }
        let files = if look as usize == self.look.load(Relaxed) { self.files_look() } else { look as usize };
        ask_files(self.number.load(Relaxed) as u32, files);
        say(format_args!("{} wears: a new session: the look's files were asked for again", self.name));
    }

    /// The look to put on in place of `appearance`, if any.
    fn worn(&self, appearance: u64) -> Option<u64> {
        self.worn_under(appearance, settings::wardrobe(self.index))
    }

    /// `look` for a ped nothing dresses a second time (a scene's double, one being built): the worn look while the
    /// files of a made one are not in. They are asked for, so the next dress has them.
    fn in_time(&self, look: u64) -> u64 {
        match self.look.load(Relaxed) as u64 {
            worn if worn != 0 && is_wardrobe_made(look) && !is_resident(look as usize) => worn,
            _ => look,
        }
    }

    /// How many times in a row the game has now asked for the outfit at `appearance`, which is
    /// about to be replaced because the wardrobe is OFF; 0 for a request that does not count.
    /// From `INSIST_TIMES` on the game is taken to insist (`dress_called` then answers "done").
    ///
    /// Reported 2026-12-07 (alpha 1.4 on another build of the runtime, Lucia as Vicki, wardrobe
    /// OFF, some way into the story): the game asked to dress the lead in an outfit it had put
    /// together itself about twice a second without end, 2,802 times in half an hour, one outfit
    /// every 460 ms or two in turn. Each was answered with the look picked in F5, so the lead was
    /// dressed anew twice a second: a constant flicker. With the wardrobe ON the same outfit was
    /// left alone and the game stopped asking after a few more. So the game asks again for as
    /// long as the lead does not wear what it asked for; why it does so there and not in our own
    /// games is not known.
    ///
    /// Only an outfit the wardrobe ON would leave alone counts: one with a body to show that is
    /// not Lucia's own. Such an outfit asked for `INSIST_TIMES` times, each within `INSIST_GAP`
    /// of the time before and each replaced, is the game insisting.
    ///
    /// Test 1 (2026-12-07) switched the wardrobe ON at that point: the flicker stopped 9 times of
    /// 9, and the lead then wore the game's outfit, which was the look picked in F5 with one to
    /// three pieces exchanged, one of them the same every time (c3a087dc:69b66474, "back to
    /// orange bikini"): the game puts one clothing piece onto whatever the lead wears and asks
    /// until the lead wears it.
    fn insisted(&self, appearance: u64) -> u32 {
        if !self.wearing() || settings::wardrobe(self.index) != Wardrobe::Off || !mem::u8(appearance as usize + 8).is_some_and(|k| k & 0xf == 3) {
            return 0;
        }
        let Some(filed) = mem::u32(appearance as usize + 4) else {
            return 0;
        };
        // What the menu's ON is for this lead.
        let on = if self.index == 0 { Wardrobe::Auto } else { Wardrobe::On };
        if self.worn_under(appearance, on).is_some() {
            return 0;
        }
        let now = std::time::Instant::now();
        let Ok(mut all) = INSIST.try_lock() else {
            return 0;
        };
        let seen = &mut all[self.index];
        seen.retain(|(_, when, _)| now.duration_since(*when) < INSIST_GAP);
        match seen.iter_mut().find(|(f, _, _)| *f == filed) {
            Some(entry) => {
                entry.1 = now;
                entry.2 = entry.2.saturating_add(1);
                entry.2
            }
            None => {
                if seen.len() < 16 {
                    seen.push((filed, now, 1));
                }
                1
            }
        }
    }

    /// What the outfit at `appearance` has that the worn look has not, and the other way round:
    /// for the log, when the game insists on it.
    fn against_worn(&self, appearance: u64) -> String {
        let text = |list: Vec<&(u32, u32)>| list.iter().map(|(c, w)| format!("{c:08x}:{w:08x}")).collect::<Vec<_>>().join(" ");
        match (look_pieces(appearance), look_pieces(self.look.load(Relaxed) as u64)) {
            (Some(theirs), Some(ours)) => format!(
                "it has, and the outfit picked in F5 has not: [{}]; the outfit picked in F5 has, and it has not: [{}]",
                text(theirs.iter().filter(|p| !ours.contains(p)).collect()),
                text(ours.iter().filter(|p| !theirs.contains(p)).collect())
            ),
            _ => "its pieces could not be read".to_string(),
        }
    }

    /// `worn` with the wardrobe as `mode`.
    fn worn_under(&self, appearance: u64, mode: Wardrobe) -> Option<u64> {
        if appearance < 0x1_0000 {
            return None;
        }
        let filed = mem::u32(appearance as usize + 4)?;
        let kind = mem::u8(appearance as usize + 8);
        let composed = kind.is_some_and(|k| k & 0xf == 3);
        if !self.wearing() {
            // what the title has on them, for a look picked later
            if composed {
                if let Some(p) = look_pieces(appearance).filter(|p| made_on(p) == Some(self.index)) {
                    see_title_hair(self.index, &p);
                }
            }
            // The way back. Lucia's: a composed outfit that holds none of her own body (made
            // while she wore another character) is replaced by her own default look.
            //
            // Only once the lead has played as someone else (`settings::swapped`). Until then
            // nothing is read and nothing replaced: the game also makes outfits of Lucia's own
            // with only her head in them (20 of the 39 pieces of the whole one in the report of
            // 2026-12-06), and those hold none of the body parts either. And never one whose
            // pieces are all part of an outfit of hers seen this session with her body in it.
            //
            // Jason's (since alpha 1.4): he had none, and a save made while he played as Raul,
            // loaded with Jason as himself, showed him invisible (2026-12-06: the outfit on
            // record no longer fits him). There is no list of his body parts, so the outfit is
            // weighed against his own default look.
            let own = self.own_look.load(Relaxed) as u64;
            if !composed || own == 0 || !settings::swapped(self.index) {
                return None;
            }
            let pieces = look_pieces(appearance)?;
            // Restore Original / the owner's saved outfit (scotty 12-19): the player's own clothes, put back, hold their
            // body and are not the default look: never swapped for it
            if owners_outfit(self.index, &pieces) {
                return None;
            }
            if self.index == 0 {
                if lucias_body(&pieces) || part_of_hers(&pieces) {
                    return None;
                }
                return Some(own);
            }
            // Seen 2026-12-06 on the save itself: the outfit the game puts together for Jason
            // as himself after he played as Raul holds 13 pieces, 7 of the 37 of his own default
            // look: his hair and clothes with no body under them. The same guard as for a worn
            // look: under two thirds of his own look's pieces, and his own default look is put
            // on in its place.
            if pieces.iter().any(|(c, _)| crate::appearance_logic::JASON_BODY.contains(c)) {
                return None;
            }
            let whole = look_pieces(own)?;
            let held = whole.iter().filter(|p| pieces.contains(p)).count();
            let bodiless = !whole.is_empty() && held * 3 < whole.len() * 2;
            let id = mem::u32(appearance as usize).unwrap_or(0);
            if let Ok(mut said) = GUARDED.try_lock() {
                if said.len() < 4096 && said.insert((id, filed)) {
                    say(format_args!(
                        "{} wears: the game's outfit id {id:#010x} filed {filed:#010x} ({} pieces) holds {held} of his own default look's {}: {}",
                        self.name,
                        pieces.len(),
                        whole.len(),
                        if bodiless { "no body in it, his own default look is put on in its place" } else { "left as it is" }
                    ));
                }
            }
            return bodiless.then_some(own);
        }
        // The worn look itself, asked for again (the game copies a ped's look to another ped,
        // and the base skin is a composed look of our own): never replaced.
        let ours = self.look.load(Relaxed);
        if ours != 0 && mem::u64(appearance as usize).is_some_and(|a| Some(a) == mem::u64(ours)) {
            return None;
        }
        // a wardrobe outfit already put onto the worn character (`title_look`), asked for again
        if is_wardrobe_made(appearance) {
            return None;
        }
        // Test 12: an outfit of the game's with exactly the pieces of the look the lead wears is
        // that look, put together by the game itself (a state finished with only its base):
        // left as it is, also with the wardrobe OFF.
        // Test 16: "exactly" was one piece too strict. For looks 13 and 14 the game's own
        // outfit held every piece of the worn look and one more, 18cd978d, which the game adds
        // by itself (it goes with the heels b9871841: their neighbour in the outfit's records)
        // and which the look as the wardrobe file lists it does not name. So: every piece of
        // the worn look, and at most four more.
        //
        // Test 17: back to "exactly". The one more piece was Lucia's own tank top (18cd978d,
        // tanktops/garment in our table of her wardrobe): the game covers a bare chest by
        // itself, and with "at most four more" allowed, looks 13, 14 and the base skin came out
        // dressed. Such pieces are now kept out of the state as it is put together
        // (`piece_added`, `KEPT_STATE`), so the game's outfit is the worn look to the piece.
        if composed && mode == Wardrobe::Off {
            if let Some(pieces) = look_pieces(appearance) {
                let (held, of) = self.of_worn(&pieces);
                if of > 0 && held == of && pieces.len() == of {
                    return None;
                }
            }
        }
        if composed {
            if mode != Wardrobe::Off {
                let pieces = look_pieces(appearance);
                // Lucia's own body in it: put together from nothing for Lucia herself.
                let hers = self.index == 0 && pieces.as_ref().is_some_and(|p| lucias_body(p));
                // The guard: an outfit of the game's that holds neither Lucia's own body nor
                // at least half of the pieces of the look the lead wears has no body to show
                // (seen 2026-12-05: 20 to 23 pieces, drawn as floating clothes). It is not let
                // through; the worn look is put on in its place.
                let (held, of) = pieces.as_ref().map_or((0, 0), |p| self.of_worn(p));
                // Two thirds since alpha 1.1 (0.6.2 had three quarters, 0.5.1 a half). Every
                // outfit seen without a body held 60% of the worn look's pieces or fewer (21 of
                // Vicki's 35, 15 of Raul's 26), every whole one 77% or more (27 of 35, with the
                // save's clothes in place of some of hers): two thirds leaves room both ways.
                // With the files asked for early (`ready_early`) the game should no longer
                // hand such an outfit over at a load at all; this stays for what is left.
                // Villain Wear (owner 12-12 r19b): the owner's own saved outfit over the look (Villain Wear's
                // villain-wear-appearance.txt) is whole even below two thirds of the look: let through, so it goes on
                // as the game dresses the lead and no default look shows first.
                let owners = pieces.as_ref().is_some_and(|p| owners_outfit(self.index, p));
                // a mission, wardrobe, trunk or shop outfit made on the lead's own base while they play as someone
                // else: what it changes goes onto the worn character (Bandaid 0.0.3 handoff); the worn look when
                // that fails, and when the title only puts the clothes from before the pick on again
                if let Some(p) = pieces.as_deref().filter(|p| !owners && made_on(p) == Some(self.index)) {
                    see_title_hair(self.index, p);
                    let change = title_change(self.index);
                    if change != TitleChange::Nothing && !self.body_theirs() && mode == settings::wardrobe(self.index) {
                        let worn = self.wearing_pieces.try_lock().ok()?.clone();
                        if let Some(look) = title_look(self.index, &worn, crate::player_wear::picked_hairstyle(self.key), false, change, appearance, p) {
                            return Some(look);
                        }
                    }
                }
                // The count includes the worn look's clothes, so an outfit of quite other clothes falls short of it with
                // the whole body in it: a torso and legs settle it.
                let bodiless = of > 0 && !hers && !owners && held * 3 < of * 2 && pieces.as_ref().is_some_and(|p| {
                    let items: Vec<u32> = p.iter().map(|p| p.0).collect();
                    !crate::story_body_logic::shows_body(&items, &|i| cat_of(BASE.load(Relaxed), i))
                });
                // Lucia's own body never takes the place of the character picked, with the wardrobe on ON either
                if owners || (!hers && !bodiless) {
                    return None;
                }
                if bodiless {
                    let id = mem::u32(appearance as usize).unwrap_or(0);
                    if let Ok(mut said) = GUARDED.try_lock() {
                        if said.len() < 4096 && said.insert((id, filed)) {
                            say(format_args!(
                                "{} wears: the game's outfit id {id:#010x} filed {filed:#010x} holds no body ({held} of the worn look's {of} pieces): the worn look is put on in its place",
                                self.name
                            ));
                        }
                    }
                }
            }
        }
        // A look of kind 1 is one piece the game adds on top of what the ped wears, not an
        // outfit: its id and filed hash are the piece's component and variant (read on
        // 2026-12-06: c23382aa:79928467 and ee2e4ae4:79928467 while a stash bag was carried,
        // asked for some ten times a second; b991af9e:44e21c90 after a grenade, 2026-12-02).
        // It is left to the game. Every version up to alpha 1.1 put the whole worn look in its
        // place: the bag's straps did not show, and a lead in an outfit of the game's wardrobe
        // was back in the character's plain look and hair ("picking up a bag or using
        // parachute/body armour causes the clothes to change back", reported 2026-12-06).
        if kind.is_some_and(|k| k & 0xf == 1) {
            let id = mem::u32(appearance as usize).unwrap_or(0);
            if let Ok(mut said) = GUARDED.try_lock() {
                if said.len() < 4096 && said.insert((id, filed)) {
                    say(format_args!("{} wears: a piece the game adds by itself ({id:08x}:{filed:08x}, a look of kind 1) is left to the game", self.name));
                }
            }
            return None;
        }
        (filed as usize != self.filed.load(Relaxed)).then(|| self.look.load(Relaxed) as u64)
    }

    /// EXPERIMENTAL (alpha 1.5), "body: theirs": whether this lead is to be built from the
    /// character's own model, skeleton and all, where otherwise the lead keeps their own model
    /// and wears the character's look. Asked for the other kind (a man for Lucia, a woman for
    /// Jason): on the lead's own skeleton such a look has stretched hands (2026-12-07). What it
    /// costs is not known yet; expected: the game's wardrobe does not fit (every outfit it
    /// puts together is replaced by the look picked), and what the game does by the lead's
    /// model may not happen. Takes effect when the ped is next built (a load). No side effects.
    fn body_theirs(&self) -> bool {
        let key = settings::character(self.index).key;
        settings::body_theirs(self.index)
            && key != 0
            // Never the other lead's model: a ped of it is that lead's.
            && !settings::LEAD_KEYS.contains(&key)
            && !settings::restore()
            && self.other.load(Relaxed) == key
            && self.status.load(Relaxed) == READY
            && self.other_number.load(Relaxed) != NO_MODEL as usize
    }

    /// "Body: theirs": the look to put on a ped of the character's model in place of
    /// `appearance`: the look picked, unless what is asked for is that look, one of the
    /// character's own ordinary looks (the game's own ped of that character keeps its looks),
    /// or a single piece the game adds.
    fn body_worn(&self, appearance: u64) -> Option<u64> {
        let look = self.look.load(Relaxed) as u64;
        if look == 0 || appearance < 0x1_0000 {
            return None;
        }
        if mem::u64(appearance as usize) == mem::u64(look as usize) {
            return None;
        }
        let kind = mem::u8(appearance as usize + 8)? & 0xf;
        let filed = mem::u32(appearance as usize + 4)?;
        if kind == 1 || (kind == 4 && filed as usize == self.filed.load(Relaxed)) {
            return None;
        }
        // Test 26 (2026-12-09): a story script that re-dresses the lead over and over (the pendant
        // loop) made the lead flicker with Body: Theirs, with the wardrobe on or off: this path
        // replaced every outfit. Now as on the lead's own body: with the wardrobe on, the game's
        // composed outfits go on; with it off, an outfit the game composed that already is the
        // picked look piece for piece (what test 18's fit at the merge makes of it) is left alone.
        // Test 29: the wardrobe setting is not followed here any more: the game's own wardrobe
        // outfits are made of the lead's clothing, which does not fit another model (the user saw
        // Jason on Raul's body invisible with the wardrobe on, 2026-12-09). On a character's own
        // body the lead always wears the character's outfits; only the no-flicker rule stays.
        // Owner 12-23: a mission's or wardrobe's outfit goes on here too when it is made for this body (mr1, fr1): its
        // clothes over the character's own body, head and hair, never the lead's outfit as it is.
        if is_wardrobe_made(appearance) {
            return None;
        }
        if kind == 3 {
            if let Some(pieces) = look_pieces(appearance) {
                if made_on(&pieces) == Some(self.index) && settings::wardrobe(self.index) != Wardrobe::Off {
                    see_title_hair(self.index, &pieces);
                    self.pieces_again();
                    let worn = self.wearing_pieces.try_lock().ok()?.clone();
                    let pick = crate::player_wear::picked_hairstyle(self.key);
                    let code = crate::overlay::body_of_key(settings::character(self.index).key).map_or(0, body_code);
                    let change = match title_change(self.index) {
                        // no script puts the picked hair back on another model: it goes on here
                        TitleChange::Nothing if pick.is_some_and(|p| !worn.contains(&p)) => TitleChange::Hair,
                        TitleChange::Outfit | TitleChange::Headwear if !made_for_body(self.index, code) => TitleChange::Nothing,
                        c => c,
                    };
                    if change != TitleChange::Nothing {
                        if let Some(made) = title_look(self.index, &worn, pick, true, change, appearance, &pieces) {
                            return Some(made);
                        }
                    }
                }
                let (held, of) = self.of_worn(&pieces);
                if of > 0 && held == of && pieces.len() == of {
                    return None;
                }
            }
        }
        Some(look)
    }

    /// "Body: theirs": has the game load the look's files for the character's own model, once
    /// a session.
    fn body_files(&self) {
        if self.body_asked.swap(true, Relaxed) {
            return;
        }
        ask_files(self.other_number.load(Relaxed) as u32, self.files_look());
        say(format_args!(
            "{} wears: body: theirs (experimental): the look's files were asked for, for {}'s own model {}",
            self.name,
            settings::character(self.index).name,
            self.other_number.load(Relaxed)
        ));
    }

    /// "Body: theirs": asks the title for the character's own model and holds it until the next
    /// load. Only when a session starts, never inside the build or the dress hook: the title
    /// builds the lead's ped about a second later, and it does not check that a model the build
    /// hook puts in is loaded.
    fn body_model(&self) {
        let who = settings::character(self.index).name;
        let number = self.other_number.load(Relaxed);
        match crate::pack_hold::hold_body(self.index, self.other.load(Relaxed)) {
            Ok(word) => say(format_args!(
                "{} wears: body: theirs: {who}'s own model {number} was asked for and is held until the next load (request {word:#06x})",
                self.name
            )),
            Err(why) => say(format_args!(
                "{} wears: body: theirs: {who}'s own model {number} could not be asked for: {why}",
                self.name
            )),
        }
    }

    /// "Body: theirs": whether a ped of this lead can be built from the character's model now:
    /// only while that model is loaded. If it is not, the ped keeps the lead's own model and
    /// wears the look on it, and so do this lead's later peds of the session, so that they
    /// match the first. Never waits: this runs inside the title's build of the ped.
    fn body_in(&self) -> bool {
        if self.body_kept.load(Relaxed) {
            return false;
        }
        let number = self.other_number.load(Relaxed);
        let state = record_of(number as u32).and_then(|record| mem::u8(record + RECORD_STATE));
        if state.is_some_and(|state| state & STATE_LOADED != 0) {
            return true;
        }
        self.body_kept.store(true, Relaxed);
        let what = state.map_or("no record".to_string(), |state| format!("state {state:#04x}"));
        say(format_args!(
            "{} wears: body: theirs: {}'s own model {number} is not loaded ({what}): {} keeps their own model in the look picked until the next load",
            self.name,
            settings::character(self.index).name,
            self.name
        ));
        false
    }
    /// "Swap places" (alpha 1.3): whether peds of the character this lead plays as are to be
    /// shown as the lead. No side effects: the character is taken elsewhere. Seen working on
    /// 2026-12-06 for Vicki (chapter 2) and Mandy (chapter 1), also while Jason was played:
    /// the game built and dressed the character's ped in one of its ordinary looks, and with
    /// the lead's own default look in its place the ped showed as Lucia.
    fn played(&self) -> bool {
        let key = settings::character(self.index).key;
        settings::swap_places() && !settings::body_theirs(self.index) && key != 0 && !settings::restore() && self.other.load(Relaxed) == key && self.status.load(Relaxed) == READY
    }

    /// "Swap places": the look to put on a ped of the character this lead plays as, in place of
    /// `appearance`: the lead's own default look. Only one of a model's ordinary looks (kind 4)
    /// is replaced, and never the lead's own look again; an outfit the game composed (kind 3)
    /// and a single piece it adds (kind 1) are left as they are.
    fn stand_in(&self, appearance: u64) -> Option<u64> {
        let own = self.own_look.load(Relaxed) as u64;
        if own == 0 || appearance < 0x1_0000 {
            return None;
        }
        if mem::u8(appearance as usize + 8)? & 0xf != 4 || mem::u32(appearance as usize + 4)? == mem::u32(own as usize + 4)? {
            return None;
        }
        Some(own)
    }

    /// "Swap places": has the game load the lead's own look's files for the character's model,
    /// once a session.
    fn stand_in_files(&self) {
        let (number, own) = (self.other_number.load(Relaxed), self.own_look.load(Relaxed));
        if number == NO_MODEL as usize || own == 0 || self.stand_in_asked.swap(true, Relaxed) {
            return;
        }
        ask_files(number as u32, own);
        say(format_args!(
            "swap places: {}'s own look's files were asked for, for {}'s model {number}",
            self.name,
            settings::character(self.index).name
        ));
    }

    /// How many pieces of the look the lead wears `pieces` holds, and how many that look has.
    fn of_worn(&self, pieces: &[(u32, u32)]) -> (usize, usize) {
        self.pieces_again();
        match self.wearing_pieces.try_lock() {
            Ok(worn) => (worn.iter().filter(|p| pieces.contains(p)).count(), worn.len()),
            Err(_) => (0, 0),
        }
    }

    /// A look taken before its files are in reads as no pieces (the start of every session): read again when needed, or
    /// the guard lets outfits without a body through until the next pick.
    fn pieces_again(&self) {
        let look = self.look.load(Relaxed);
        if look != 0 && self.wearing_pieces.try_lock().is_ok_and(|p| p.is_empty()) {
            self.note_pieces(look, "");
        }
    }

    /// Reads the pieces of the look the lead now wears, for the guard, and writes them down.
    fn note_pieces(&self, look: usize, _who: &str) {
        let pieces = look_pieces(look as u64).unwrap_or_default();
        if let Ok(mut held) = self.wearing_pieces.try_lock() {
            *held = pieces;
        }
    }
}
/// The lead whose model record is `record`, if the game's map has that lead yet.
fn lead_of_record(record: u64) -> Option<&'static Lead> {
    LEADS.iter().find(|l| l.known() && l.record.load(Relaxed) as u64 == record)
}

static PLACES_SAID: AtomicU64 = AtomicU64::new(0);

/// "Swap places": a ped of the character a lead plays as is dressed (`ped` its address) or built
/// (`ped` 0): the appearance in `rdx` is replaced by the lead's own default look where
/// [`Lead::stand_in`] says so. Every request is written down, the first 3000 of a run.
fn swap_in(lead: &Lead, regs: &mut Regs, what: &str, ped: u64) {
    let appearance = regs.rdx;
    let stand_in = lead.stand_in(appearance);
    if stand_in.is_some() {
        lead.stand_in_files();
    }
    if PLACES_SAID.fetch_add(1, Relaxed) < 3000 {
        let who = settings::character(lead.index).name;
        if appearance < 0x1_0000 {
            say(format_args!("swap places: a ped of {who}'s model is {what} with no look given: left as it is (ped {ped:#x})"));
        } else {
            say(format_args!(
                "swap places: a ped of {who}'s model is {what} {} (look id {:#010x} filed {:#010x} kind {:#010x}; ped {ped:#x}; asked from game+{:#x})",
                if stand_in.is_some() { format!("as {}, in {}'s own default look", lead.name, lead.name) } else { "in a look left as it is".to_string() },
                mem::u32(appearance as usize).unwrap_or(0),
                mem::u32(appearance as usize + 4).unwrap_or(0),
                mem::u32(appearance as usize + 8).unwrap_or(0),
                regs.ret.wrapping_sub(BASE.load(Relaxed) as u64)
            ));
        }
    }
    if let Some(own) = stand_in {
        regs.rdx = own;
    }
}

/// Whether every one of `pieces` is in an outfit read this session that holds Lucia's own body:
/// a part of her own outfit (her head alone, for one), not an outfit made as someone else.
fn part_of_hers(pieces: &[(u32, u32)]) -> bool {
    let Ok(seen) = PIECES_SEEN.try_lock() else {
        return false;
    };
    seen.values().any(|whole| whole.as_ref().is_some_and(|w| lucias_body(w) && pieces.iter().all(|p| w.contains(p))))
}

/// A look's pieces as text for the log: `component:wardrobe` in hex.
fn shown(pieces: &[(u32, u32)]) -> String {
    pieces.iter().map(|(c, w)| format!("{c:08x}:{w:08x}")).collect::<Vec<_>>().join(" ")
}

/// Whether the game's image is located (every routine below is at an offset from it).
pub(crate) fn ready() -> bool {
    BASE.load(Relaxed) != 0
}

/// The game's image for the look calls below, without any hook (Villain Wear's Outfits reader with the built-in swap
/// off or its hooks refused: `install` alone sets it otherwise). Only the hooks use BASE besides these calls, and they
/// run only once placed.
pub(crate) fn locate(base: usize) {
    if base != 0 {
        let _ = BASE.compare_exchange(0, base, Relaxed, Relaxed);
    }
}

/// [`look_of`], fault-guarded: the 16 bytes of a model's look `index` (Villain Wear's Outfits reader).
pub(crate) fn look_key(number: u32, index: usize) -> Result<[u8; 16], String> {
    if !ready() {
        return Err("the game is not located yet".into());
    }
    crate::guard::guarded(|| look_of(number, index).0).map_err(|f| format!("DEFAULT_LOOK code {:#010x} at {:#x}", f.code, f.address))
}

/// The pieces of the 16-byte look at `asked`, through the game's composer under its lock (a state of our own,
/// emptied, the look added, its entry read: the count at `+0x4c`, the pairs behind `+0x50`; emptied and given back).
/// Each call is fault-guarded and the lock is always left once taken (Villain Wear 12-13: the one copy of these calls,
/// for this mod's dressing and Villain Wear's Outfits reader alike). Ok(None): no state free or no entry; Err: a call
/// faulted.
pub(crate) fn compose(asked: *const u8) -> Result<Option<Pieces>, String> {
    if !ready() {
        return Err("the game is not located yet".into());
    }
    type Alloc = unsafe extern "win64" fn(*mut u32, *mut u8, u8);
    type OnState = unsafe extern "win64" fn(u32);
    type AddLook = unsafe extern "win64" fn(u32, *const u8, u8, u32) -> u8;
    type Get = unsafe extern "win64" fn(u32) -> u64;
    type Lock = unsafe extern "win64" fn(usize);
    // SAFETY: the game's routines (see playermodel.rs), with the arguments read for them.
    let (alloc, release, clear, add_look, get, lock, unlock): (Alloc, OnState, OnState, AddLook, Get, Lock, Lock) = unsafe {
        (
            std::mem::transmute(at(0x01ad_8d40)),
            std::mem::transmute(at(0x01ad_8a70)),
            std::mem::transmute(at(0x0277_50b0)),
            std::mem::transmute(at(0x0277_5560)),
            std::mem::transmute(at(0x0277_2490)),
            std::mem::transmute(at(0x0000_4b40)),
            std::mem::transmute(at(0x04d9_dab0)),
        )
    };
    let the_lock = at(0x0789_5ab8);
    let text = |what: &str, f: crate::guard::Fault| format!("{what} code {:#010x} at {:#x}", f.code, f.address);
    // SAFETY (every call): the lock is taken and left as the game's composing routine does, the state is ours until
    // given back; each call guarded on its own.
    crate::guard::guarded(|| unsafe { lock(the_lock) }).map_err(|f| text("lock", f))?;
    let (mut state, mut reused) = (0u32, 0u8);
    let (sp, rp) = (&mut state as *mut u32, &mut reused as *mut u8);
    let mut out: Result<Option<Pieces>, String> = Ok(None);
    match crate::guard::guarded(|| unsafe { alloc(sp, rp, 1) }) {
        Err(f) => out = Err(text("alloc", f)),
        Ok(()) if state != 0 && state != u32::MAX => {
            let entry = crate::guard::guarded(|| unsafe { clear(state) })
                .and_then(|_| crate::guard::guarded(|| unsafe { add_look(state, asked, 0, 0) }))
                .and_then(|_| crate::guard::guarded(|| unsafe { get(state) } as usize));
            // the state goes back even after a composer fault (a slot never given back is lost for the session)
            match entry {
                Err(f) => out = Err(text("composer", f)),
                Ok(e) if e >= 0x1_0000 => {
                    if let (Some(count), Some(pairs)) = (mem::u32(e + 0x4c).filter(|n| *n <= 128), mem::u64(e + 0x50)) {
                        out = Ok((0..count as usize).map(|i| Some((mem::u32(pairs as usize + i * 8)?, mem::u32(pairs as usize + i * 8 + 4)?))).collect());
                    }
                }
                Ok(_) => {}
            }
            let back = crate::guard::guarded(|| unsafe { clear(state) }).and_then(|_| crate::guard::guarded(|| unsafe { release(state) }));
            if let (Err(f), true) = (back, out.is_ok()) {
                out = Err(text("release", f));
            }
        }
        Ok(()) => {} // no state free: unreadable now
    }
    let _ = crate::guard::guarded(|| unsafe { unlock(the_lock) });
    out
}

/// What `look_pieces` read of the look at `asked` before.
fn seen_pieces(asked: usize) -> Option<Pieces> {
    let key = (mem::u32(asked)?, mem::u32(asked + 4)?);
    PIECES_SEEN.try_lock().ok()?.get(&key).cloned().flatten()
}

/// The pieces of the look at `asked` ({component, wardrobe} pairs), opened with the game's own
/// composer under its lock: a state of our own, emptied, the look added, its entry read (the
/// count at `+0x4c`, the pairs behind `+0x50`), the state emptied and given back. Kept for the
/// session by look id and filed hash, and written to the log the first time. `None`: the look
/// could not be read.
fn look_pieces(asked: u64) -> Option<Pieces> {
    if let Some(pieces) = seen_pieces(asked as usize) {
        return Some(pieces);
    }
    // One read for both words.
    let mut head = [0u8; 8];
    if !mem::bytes(asked as usize, &mut head) {
        return None;
    }
    let id = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let filed = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    let pieces = match compose(asked as *const u8) {
        Ok(p) => p,
        Err(why) => {
            say(format_args!("pieces of look id {id:#010x} filed {filed:#010x}: a game call faulted ({why})"));
            None
        }
    };
    say(format_args!(
        "pieces of look id {id:#010x} filed {filed:#010x} kind {:#010x}: {}",
        mem::u32(asked as usize + 8).unwrap_or(0),
        match &pieces {
            Some(p) => format!("{} (Lucia's own body among them: {}): {}", p.len(), lucias_body(p), shown(p)),
            None => "could not be read".to_string(),
        }
    ));
    if should_cache_pieces(&pieces) {
        if let Ok(mut seen) = PIECES_SEEN.try_lock() {
            if seen.len() < 4096 {
                seen.insert((id, filed), pieces.clone());
            }
        }
    }
    pieces
}

fn should_cache_pieces(pieces: &Option<Pieces>) -> bool {
    pieces.as_ref().is_some_and(|p| !p.is_empty())
}
/// The game's composer, as the base skin calls it (addresses read on 2026-12-02 and 03; the
/// test builds 0.5.3 to 0.5.6 made looks with it): a state is given (`alloc`) and given back
/// (`release`), emptied (`clear`), has one piece added (`add`); its entry (`entry_of`: the
/// look's 12 bytes at `+0`, the count of pieces at `+0x4c`, the pairs behind `+0x50`) is
/// recomputed (`recompute`) and made into a look (`make`). All under the game's lock for it.
struct Composer {
    alloc: unsafe extern "win64" fn(*mut u32, *mut u8, u8),
    release: unsafe extern "win64" fn(u32),
    clear: unsafe extern "win64" fn(u32),
    add: unsafe extern "win64" fn(*const u32, u32, u8, u8) -> u8,
    entry_of: unsafe extern "win64" fn(u32) -> u64,
    recompute: unsafe extern "win64" fn(u64),
    make: unsafe extern "win64" fn(*mut u8, u64, u8, *const u8, *const u8, *const u8),
    lock: unsafe extern "win64" fn(usize),
    unlock: unsafe extern "win64" fn(usize),
    the_lock: usize,
}

fn composer() -> Composer {
    // SAFETY: the game's routines named above, each with the signature read for it.
    unsafe {
        Composer {
            alloc: std::mem::transmute(at(0x01ad_8d40)),
            release: std::mem::transmute(at(0x01ad_8a70)),
            clear: std::mem::transmute(at(0x0277_50b0)),
            add: std::mem::transmute(at(0x01d8_e120)),
            entry_of: std::mem::transmute(at(0x0277_2490)),
            recompute: std::mem::transmute(at(0x0277_43b0)),
            make: std::mem::transmute(at(0x007a_0e80)),
            lock: std::mem::transmute(at(0x0000_4b40)),
            unlock: std::mem::transmute(at(0x04d9_dab0)),
            the_lock: at(0x0789_5ab8),
        }
    }
}

#[repr(C, align(16))]
struct Sixteen([u8; 16]);

fn wears_said(lead: &Lead, what: &str, appearance: u64, ped: u64, asker: u64) {
    let n = WEARS_SAID.fetch_add(1, Relaxed);
    if n >= 20_000 {
        return;
    }
    say(format_args!(
        "{} wears: {what} (look id {:#010x} filed {:#010x} kind {:#010x}; ped {ped:#x}; asked from game+{:#x}; time {})",
        lead.name,
        mem::u32(appearance as usize).unwrap_or(0),
        mem::u32(appearance as usize + 4).unwrap_or(0),
        mem::u32(appearance as usize + 8).unwrap_or(0),
        asker.wrapping_sub(BASE.load(Relaxed) as u64),
        n + 1
    ));
}

static READY_EARLY_AT: AtomicU64 = AtomicU64::new(0);

/// The characters the leads wear are taken, and their looks' files asked for, at the first
/// request to dress or build ANY ped, not only one of a lead's own model. The built-in mod and
/// alpha 4.0 did so (their `wears_ready` ran before the ped was looked at); 0.5.0 to alpha 1.0
/// took a character when the lead's own ped was first built, and the game then put the save's
/// outfit together half a second later from a look not loaded yet: 13, then 20 of Vicki's 35
/// pieces, no body, the wardrobe's things lost (own tests of 2026-12-05: the same save gave 37
/// pieces under the built-in mod and alpha 4.0, 22 under alpha 1.0).
fn ready_early() {
    if settings::restore() {
        return;
    }
    let now = crate::preview_copy::now_ms().saturating_add(1);
    let last = READY_EARLY_AT.load(Relaxed);
    if last != 0 && now.saturating_sub(last) < 500 {
        return;
    }
    READY_EARLY_AT.store(now, Relaxed);
    for lead in &LEADS {
        let key = settings::character(lead.index).key;
        // Only once both models are in the game's map: `take` gives a character up for good
        // when it is not found.
        if key != 0 && lead.other.load(Relaxed) != key && lead.known() && lookup(key).is_some() {
            let _ = lead.wearing();
        }
        lead.skin_again();
    }
}

/// Any active or parked Villain Wear preview/parlor copy (`preview_copy::is_any_copy`): a clone of the lead, so it
/// has the lead's model, but Wear dresses it item by item; swapping those dresses for the played character's whole look
/// took every picked item off again (owner 12-13: every capture card failed item_not_worn).
fn is_preview_copy(ped: u64) -> bool {
    crate::preview_copy::is_any_copy(ped as usize)
}

/// Entry of the routine that dresses a ped that exists: `rcx` the ped, `rdx` the appearance.
unsafe extern "win64" fn outfit_entered(regs: *mut Regs) {
    if UNLOADING.load(Acquire) {
        unsafe { (*regs).rax = 0 };
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        unsafe { (*regs).rax = 0 };
        return;
    }
    // the title is about to dress a ped: an experimental small size on it goes back to the floor first, and a ped that
    // cannot be put back is not dressed: the routine returns 0, its own refusal (as for a full queue; size_guard)
    if crate::size_guard::refuse_title_dress(unsafe { &mut *regs }) {
        return;
    }
    if crate::vise_link::save_loading(BASE.load(Relaxed)) {
        return;
    }
    let regs = unsafe { &mut *regs };
    if regs.rcx < 0x1_0000 {
        return;
    }
    ready_early();
    if is_preview_copy(regs.rcx) {
        return;
    }
    if regs.rcx == local_player() {
        crate::body_shape::player_dressed();
    }
    face_wait_over(regs);
    let record = mem::u64(regs.rcx as usize + 0x20);
    let Some(lead) = record.and_then(lead_of_record) else {
        // "Body: theirs": a ped of the character's own model, which the lead is built from.
        if let Some(lead) = record.and_then(|r| LEADS.iter().find(|l| l.body_theirs() && r != 0 && l.other_record.load(Relaxed) as u64 == r)) {
            let look = lead.body_worn(regs.rdx);
            note_handed(regs, look);
            if let Some(look) = look {
                lead.body_files();
                wears_said(lead, "body: theirs: dressed in the look picked", regs.rdx, regs.rcx, regs.ret);
                regs.rdx = look;
            }
            return;
        }
        // the person the player became by a model change (`model_swap`)
        if regs.rcx == local_player() && crate::model_swap::playing_other() && !crate::model_swap::busy() && !crate::player_wear::busy() {
            let look = record.and_then(|r| swapped_worn(regs.rdx, r));
            note_handed(regs, look);
            if let Some(look) = look {
                regs.rdx = look;
            }
            return;
        }
        // "Swap places": a ped of the character a lead plays as.
        if let Some(lead) = record.and_then(|r| LEADS.iter().find(|l| l.played() && r != 0 && l.other_record.load(Relaxed) as u64 == r)) {
            let ped = regs.rcx;
            swap_in(lead, regs, "dressed", ped);
        }
        return;
    };
    if regs.rcx != local_player() {
        crate::body_shape::other_lead_dressed();
    }
    let kept = KEPT_STATE.load(Acquire);
    if kept != 0 && ((kept >> 32) as usize).saturating_sub(1) == lead.index {
        KEPT_STATE.store(0, Release);
    }
    let wearing = lead.wearing();
    if !crate::player_wear::busy_on(lead.index) {
        let look = lead.worn(regs.rdx);
        note_handed(regs, look);
        match look {
            Some(look) => {
                let look = if regs.rcx == local_player() { look } else { lead.in_time(look) };
                lead.files_this_session(look);
                wears_said(lead, if wearing { "dressed in the other look" } else { "dressed in their own default look" }, regs.rdx, regs.rcx, regs.ret);
                regs.rdx = look;
            }
            None if wearing => wears_said(lead, "dressed in a look left as it is", regs.rdx, regs.rcx, regs.ret),
            None => {}
        }
    } else if wearing {
        wears_said(lead, "dressed by Wear (left as it is)", regs.rdx, regs.rcx, regs.ret);
    }
    if crate::player_wear::busy() {
        // the outfit a Wear puts on is newer than one that still waits for its files
        note_handed(regs, None);
    }
    let own_dress = HANDING.load(Relaxed);
    if !wearing && !own_dress && !crate::player_wear::busy_on(lead.index) {
        dress_gate(regs);
    }
    // Cutscene eyes (owner 12-13) + Lead-scope player eyes: swap the vanilla eye item for the private eye child
    // on cutscene clones of the player's model AND on the local player whenever Protagonist Swap is dressing them
    // or Lead-scope eye colour is active. Preview copy is already skipped above; partner lead is never dyed.
    let lp = local_player();
    let lead_eye_active = !crate::eye_colour::is_global_scope() && crate::add_items::EYE_ON.load(Relaxed);
    // The cheap tests first; the read of the player's record only when they pass.
    let eye_eligible = lp >= 0x1_0000
        && (regs.rcx != lp || wearing || lead_eye_active)
        && mem::u64(lp as usize + 0x20) == record;
    // the pause page's lead and the partner: the title's outfit does not know the hair, beard and make-up chosen in the
    // menu. The played one gets them from `player_wear`; a cutscene's peds stay as the title dresses them.
    let head = (lp >= 0x1_0000 && regs.rcx != lp && !wearing && !own_dress && !gate_addon_at(regs.rdx) && !crate::vise_link::cutscene_playing())
        .then(|| crate::player_wear::chosen_head(lead.key))
        .flatten();
    if let Some(look) = face_look(lead, regs.rdx, eye_eligible, head) {
        let hand = hand_over(title_takes(regs, look as usize), own_dress);
        if EYE_LOOK_SAID.fetch_add(1, Relaxed) < 40 {
            say(format_args!("face: ped {:#x} of {}'s model is dressed in look {:#010x} filed {:#010x} with the right face in it (instead of look {:#010x}): {}", regs.rcx, lead.name, mem::u32(look as usize).unwrap_or(0), mem::u32(look as usize + 4).unwrap_or(0), mem::u32(regs.rdx as usize).unwrap_or(0), match hand {
                HandOver::Now => "now",
                HandOver::Later => "the title's own outfit goes on first, this one once its files are in",
                HandOver::Never => "not now, its files are not in: the title's own outfit goes on",
            }));
        }
        match hand {
            HandOver::Now => {
                regs.rdx = look;
                note_handed(regs, None);
            }
            HandOver::Later if regs.rcx != lp => {
                if let Ok(mut w) = FACE_WAIT.try_lock() {
                    if w.len() >= 8 {
                        w.remove(0);
                    }
                    w.push((regs.rcx, look as usize, HANDED_WAIT_TICKS, lead.key));
                    FACE_WAIT_NONEMPTY.store(true, Release);
                }
            }
            HandOver::Later => {
                if let Ok(mut h) = HANDED.try_lock() {
                    *h = Some((regs.rcx, look as usize, HANDED_WAIT_TICKS));
                    HANDED_ACTIVE.store(true, Release);
                }
            }
            HandOver::Never => {}
        }
    }
}

/// Dress gate (`dress_gate.rs`): the title dresses the played character in an outfit of its own (a shop's preview or
/// purchase, the wardrobe, a bed, a cutscene, a mission) while the look Villain Wear put on through the menu is on. The
/// outfit that goes on is the set with the title's new clothes laid over it, as `dress_gate_logic` works it out (port
/// of Modmee 0.41.1 dressgate.inc), made once per outfit like the wardrobe's looks. Anything not sure leaves `regs.rdx`
/// as it is: the title's outfit goes on and the polling repair puts the look right as before.
fn dress_gate(regs: &mut Regs) {
    if !crate::dress_gate::on()
        || !on_game_thread()
        || regs.rcx != local_player()
        || is_wardrobe_made(regs.rdx)
        || crate::story_body::busy()
    {
        return;
    }
    let Some(lead) = lead_of_player().filter(|&l| l < crate::dress_gate::LEADS) else {
        return; // fail closed when played lead is unknown
    };
    let generation = crate::dress_gate::generation_for(lead);
    if generation == 0 {
        if let Ok(mut set) = GATE_SET[lead].try_lock() {
            *set = None;
        }
        if let Ok(mut w) = GATE_WORN[lead].try_lock() {
            *w = None;
        }
        GATE_WORN_HASH[lead].store(0, Release);
        GATE_SEEN[lead].store(0, Relaxed);
        return;
    }
    let mut look = [0u8; 16];
    if regs.rdx < 0x1_0000 || !mem::bytes(regs.rdx as usize, &mut look[..12]) {
        return;
    }
    // one piece the title adds on top (a bag, armour, a parachute): left to it (dressgate.inc gt_cb)
    if gate_addon(&look) {
        return;
    }
    // a whole outfit of the title's own (ours are wardrobe-made and left above): a repair waiting from before is out of date
    let seen = GATE_DRESSES.fetch_add(1, Relaxed) + 1;
    // If the title switched this lead into a different story/mission outfit, leave the mission outfit alone
    // unless the user enabled "Keep Wear look".
    let lock_wear = crate::dress_gate::keep_wear_look();
    if !lock_wear {
        if let Ok(set) = GATE_SET[lead].try_lock() {
            if let Some((_, set_story)) = set.as_ref() {
                if !crate::dress_gate_logic::story_allows(*set_story, story_now(lead)) {
                    return;
                }
            }
        }
    }
    let worn_hash = GATE_WORN_HASH[lead].load(Acquire);
    let key = (
        u32::from_le_bytes([look[0], look[1], look[2], look[3]]),
        u32::from_le_bytes([look[4], look[5], look[6], look[7]]),
        (lead as u32) | (u32::from(lock_wear) << 8),
        generation,
        worn_hash,
    );
    // In the hook only a look that was made before is handed over (Modmee: no composer, no natives here). An outfit not
    // seen yet is queued for the script tick (`gate_make_pending`) and goes on as the title made it this once.
    let made = GATE_MADE.try_lock().ok().and_then(|m| m.iter().find(|e| e.0 == key).map(|e| (e.1, e.2.clone())));
    match made {
        Some((0, clothes)) => {
            if !clothes.is_empty() {
                GATE_WORN_HASH[lead].store(worn_hash_of(&clothes), Release);
                if let Ok(mut w) = GATE_WORN[lead].try_lock() {
                    *w = Some(clothes);
                }
            }
        }
        Some((ptr, clothes)) => {
            if title_takes(regs, ptr) {
                regs.rdx = ptr as u64;
                GATE_WORN_HASH[lead].store(worn_hash_of(&clothes), Release);
                if let Ok(mut w) = GATE_WORN[lead].try_lock() {
                    *w = Some(clothes);
                }
            }
        }
        None => {
            if let Ok(mut q) = GATE_PENDING.try_lock() {
                if q.len() < 8 && !q.iter().any(|e| e.0 == key) {
                    q.push((key, Sixteen(look), seen));
                    GATE_PENDING_NONEMPTY.store(true, Release);
                } else if let Some(e) = q.iter_mut().find(|e| e.0 == key) {
                    e.2 = seen;
                    GATE_PENDING_NONEMPTY.store(true, Release);
                }
            }
        }
    }
}

/// Low nibble of the look's byte 8 is 1: a single add-on piece (Modmee dressgate.inc gt_cb).
fn gate_addon(look: &[u8]) -> bool {
    look.get(8).is_some_and(|b| b & 0xf == 1)
}

fn gate_addon_at(look: u64) -> bool {
    mem::u8(look as usize + 8).is_some_and(|k| k & 0xf == 1)
}

/// The fit verdict of the dress routine's first checks: the record's kind byte (`+0x39`) passes the mask check for the
/// look's byte 10, and the record's token (`+0x3d8`) is the one the caller passed (Modmee `gt_fits_raw`).
fn fit_verdict(mask_ok: bool, record_token: u64, stack_token: Option<u64>) -> bool {
    mask_ok && stack_token == Some(record_token)
}

/// The dress routine's own first checks on a look of ours, so it does not refuse it and lose the title's change: the
/// title asks for a dress once the files of its own outfit are in, and does not ask again after a refusal.
fn title_takes(regs: &Regs, look: usize) -> bool {
    is_resident(look) && gate_fits(look, mem::u64(std::ptr::addr_of!(regs.ret) as usize + 0x28))
}

/// When a look of ours goes on in place of the title's outfit with the same pieces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandOver {
    /// In this dress.
    Now,
    /// The title's outfit goes on now, ours once its files are in (`handed_tick`).
    Later,
    /// The title's outfit goes on.
    Never,
}

/// `takes`: the title's dress routine takes the look now; `own_dress`: this dress is `handed_tick`'s, which is not
/// followed by another one.
fn hand_over(takes: bool, own_dress: bool) -> HandOver {
    match (takes, !own_dress) {
        (true, _) => HandOver::Now,
        (false, true) => HandOver::Later,
        (false, false) => HandOver::Never,
    }
}

/// `gt_fits_raw` on our made look at `ptr` against the token the title passed.
fn gate_fits(ptr: usize, stack_token: Option<u64>) -> bool {
    const S_MASK_OK: usize = 0x055b_1fc0;
    // the first 16 bytes of Modmee's `S_MASK_OK` site, checked before the call
    const MASK_OK_BYTES: [u8; 16] = [0x89, 0xc8, 0xf6, 0xc2, 0x08, 0x75, 0x1b, 0xf6, 0xc2, 0x04, 0x75, 0x08, 0xf6, 0xc2, 0x02, 0x75];
    let mut live = [0u8; 16];
    if !mem::bytes(at(S_MASK_OK), &mut live) || live != MASK_OK_BYTES {
        return false;
    }
    let mut key = Align16([0u8; 16]);
    if !mem::bytes(ptr, &mut key.0[..12]) {
        return false;
    }
    type RecordOf = unsafe extern "win64" fn(*const u8) -> usize;
    type MaskOk = unsafe extern "win64" fn(u8, u8) -> u8;
    // SAFETY: the game's two routines with the arguments Modmee gives them; our aligned copy of the look; guarded.
    let (record_of, mask_ok): (RecordOf, MaskOk) = unsafe { (std::mem::transmute(at(OUTFIT_RECORD_OF)), std::mem::transmute(at(S_MASK_OK))) };
    let Ok(rec) = crate::guard::guarded(|| unsafe { record_of(key.0.as_ptr()) }) else { return false };
    let (Some(b39), Some(tok)) = (mem::u8(rec + 0x39).filter(|_| rec >= 0x1_0000), mem::u64(rec + 0x3d8)) else { return false };
    let Ok(m) = crate::guard::guarded(|| unsafe { mask_ok(b39, key.0[10]) }) else { return false };
    fit_verdict(m & 1 != 0, tok, stack_token)
}

/// Script / frame tick: the outfits the hook saw and queued are put together here, where the composer and its lock are
/// safe to use: the game's pieces read, the gate applied, the look made and its files asked for. The result waits in
/// `GATE_MADE` for the title's next dress of that outfit. A refused piece leaves the title's outfit as it is.
pub(crate) fn gate_make_pending() {
    use crate::dress_gate_logic as gl;
    if !GATE_PENDING_NONEMPTY.load(Acquire) {
        return;
    }
    let base = BASE.load(Relaxed);
    if base == 0 || crate::vise_link::save_loading(base) || !on_game_thread() {
        return;
    }
    let Some(played) = lead_of_player().filter(|&l| l < crate::dress_gate::LEADS) else {
        return;
    };
    let Ok(mut set_guard) = GATE_SET[played].try_lock() else { return };
    // Drain only after preconditions and lock acquisition succeed so nothing queued is dropped on contention.
    let queued: Vec<_> = match GATE_PENDING.try_lock() {
        Ok(mut q) if !q.is_empty() => {
            GATE_PENDING_NONEMPTY.store(false, Release);
            std::mem::take(&mut *q)
        }
        Ok(_) => {
            GATE_PENDING_NONEMPTY.store(false, Release);
            return;
        }
        Err(_) => return,
    };
    // Classify each piece: core anatomy (`Person`), salon/barber/mirror/makeup/nails/tattoos (`Grooming`),
    // or clothes/accessories (`Clothing`). Never default unknown items to Person.
    let piece = |item: u32, pack: u32| -> gl::Piece {
        let cat = cat_of(base, item);
        let kind = cat.unwrap_or(item);
        let anatomy = LUCIA_BODY.contains(&item)
            || crate::appearance_logic::JASON_BODY.contains(&item)
            || crate::body_split::is_body(item)
            || crate::story_body_logic::is_anatomy(item)
            || cat.is_some_and(|c| crate::appearance_logic::is_person(c) && !crate::appearance_logic::is_grooming(c));
        let grooming = !anatomy
            && (cat.is_some_and(crate::appearance_logic::is_grooming)
                || crate::catalog_category(item).is_some_and(|c| crate::probe_logic::is_tattoo_category(&c)));
        let role = if anatomy {
            gl::Role::Person
        } else if grooming {
            gl::Role::Grooming
        } else {
            gl::Role::Clothing
        };
        gl::Piece { item, pack, kind, role }
    };
    let lock_wear = crate::dress_gate::keep_wear_look();
    let mut generation = crate::dress_gate::generation_for(played);
    if generation == 0 {
        *set_guard = None;
        *GATE_WORN[played].lock().unwrap_or_else(|e| e.into_inner()) = None;
        GATE_WORN_HASH[played].store(0, Release);
        GATE_SEEN[played].store(0, Relaxed);
        return;
    }
    if generation != GATE_SEEN[played].load(Relaxed) {
        let Some((g, pairs, before, story)) = crate::dress_gate::take_if_new(played, GATE_SEEN[played].load(Relaxed)) else {
            // Contended PUBLISHED lock: put queued outfits back rather than silently dropping them.
            if let Ok(mut q) = GATE_PENDING.try_lock() {
                for item in queued {
                    if q.len() < 8 && !q.iter().any(|e| e.0 == item.0) {
                        q.push(item);
                    }
                }
                if !q.is_empty() {
                    GATE_PENDING_NONEMPTY.store(true, Release);
                }
            }
            return;
        };
        let mut st = gl::SetState::default();
        st.set(pairs.iter().map(|&(i, p)| piece(i, p)).collect(), before.iter().map(|&(i, p)| piece(i, p)).collect());
        *set_guard = Some((st, story));
        *GATE_WORN[played].lock().unwrap_or_else(|e| e.into_inner()) = None;
        GATE_WORN_HASH[played].store(0, Release);
        GATE_SEEN[played].store(g, Relaxed);
        generation = g;
    }
    let Some((set, set_story)) = set_guard.as_mut() else { return };
    let set_story = *set_story;
    if !lock_wear && !gl::story_allows(set_story, story_now(played)) {
        return;
    }
    let policy = gl::GatePolicy { lock_wear };
    for (key, asked, seen) in queued {
        if (key.2 & 0xff) != played as u32 || key.3 != generation {
            continue; // another lead or superseded set: ignored
        }
        let (id, filed) = (key.0, key.1);
        let record = |ptr: usize, clothes: Vec<gl::Piece>| {
            if let Ok(mut m) = GATE_MADE.try_lock() {
                if m.len() >= 64 {
                    m.remove(0);
                }
                m.push((key, ptr, clothes));
            }
        };
        let Some(game) = look_pieces(asked.0.as_ptr() as u64).filter(|p| !p.is_empty()) else {
            record(0, Vec::new());
            continue;
        };
        let game: Vec<gl::Piece> = game.iter().map(|&(i, p)| piece(i, p)).collect();
        let clothes = |l: &[gl::Piece]| l.iter().copied().filter(|p| p.role == gl::Role::Clothing).collect::<Vec<_>>();
        let worn = GATE_WORN[played].lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| set.worn()).clone();
        // the wheel's take-off: the worn clothes minus some, nothing added. In default mode the player's choice
        // sticks and releases those pieces from the set; with "Keep Wear look" on, the Wear look stays locked.
        if !lock_wear {
            let off = gl::removed(&worn, &game);
            let released = set.released_by(&off, &game);
            if !released.is_empty() {
                if GATE_SAID.fetch_add(1, Relaxed) < 40 {
                    say(format_args!("dress gate: the title's outfit {id:#010x} filed {filed:#010x} ({} pieces) takes {} worn pieces off: the worn look gives up {} pieces and the title's outfit goes on", game.len(), off.len(), released.len()));
                }
                let game_clothes = clothes(&game);
                set.release_items(&released);
                GATE_WORN_HASH[played].store(worn_hash_of(&game_clothes), Release);
                *GATE_WORN[played].lock().unwrap_or_else(|e| e.into_inner()) = Some(game_clothes.clone());
                record(0, game_clothes);
                if let Some(new_gen) = crate::dress_gate::release(played, &released) {
                    GATE_SEEN[played].store(new_gen, Relaxed);
                    generation = new_gen;
                }
                continue;
            }
        }
        let gl::Verdict::Replace(list) = set.gate_with_policy(&game, &worn, policy, &|g: &gl::Piece| g.role != gl::Role::Person) else {
            let game_clothes = clothes(&game);
            GATE_WORN_HASH[played].store(worn_hash_of(&game_clothes), Release);
            *GATE_WORN[played].lock().unwrap_or_else(|e| e.into_inner()) = Some(game_clothes.clone());
            record(0, game_clothes);
            continue;
        };
        // the made look depends on the outfit asked and on what goes on with it
        let salt = list.iter().fold(0x811c_9dc5u32, |h, &(i, p)| (h ^ i ^ p.rotate_left(13)).wrapping_mul(0x0100_0193)) ^ filed ^ 0x5a5a_0021;
        let wkey = (id, salt);
        let evicted = WARDROBE_LOOKS.try_lock().ok().and_then(|mut m| if m.iter().filter(|e| e.1 != 0).count() >= WARDROBE_LOOKS_MAX { m.iter().position(|e| e.1 != 0).map(|i| m.remove(i)) } else { None });
        if let Some((_, _, ev_ptr)) = evicted {
            prune_gate_made(ev_ptr);
        }
        let made = make_look(&list, salt, evicted.map(|e| e.1), true);
        // what the character wears from here on: the made look, or the title's outfit when none came of it
        let next_clothes = if made.is_some() { clothes(&list.iter().map(|&(i, p)| piece(i, p)).collect::<Vec<_>>()) } else { clothes(&game) };
        GATE_WORN_HASH[played].store(worn_hash_of(&next_clothes), Release);
        *GATE_WORN[played].lock().unwrap_or_else(|e| e.into_inner()) = Some(next_clothes.clone());
        if GATE_SAID.fetch_add(1, Relaxed) < 40 {
            say(format_args!("dress gate: the title's outfit {id:#010x} filed {filed:#010x} ({} pieces) goes on as the worn look with its new pieces ({} pieces): {}", game.len(), list.len(), if made.is_some() { "made" } else { "no look came of it (or a piece was refused), the title's outfit goes on" }));
        }
        let Ok(stored) = store_wardrobe_look(wkey, made) else {
            continue;
        };
        let (state, ptr) = stored.unwrap_or((0, 0));
        if state != 0 {
            request_look_async(state);
            // the title's own outfit went on this once (the miss): ours goes on as soon as its files are in, unless the
            // title dresses the character again first (Modmee 0.41.1 dressgate.inc gt_missed_me)
            if let Ok(mut r) = GATE_REPAIR.try_lock() {
                *r = Some(GateRepair { look: ptr, lead: played, set_story, generation, seen, ticks_left: GATE_REPAIR_TICKS });
                GATE_REPAIR_ACTIVE.store(true, Release);
            }
        }
        record(ptr, next_clothes);
    }
}

/// Drops any cached `GATE_MADE` entry whose composer state was just evicted from `WARDROBE_LOOKS`.
fn prune_gate_made(evicted_ptr: usize) {
    if evicted_ptr == 0 {
        return;
    }
    if let Ok(mut m) = GATE_MADE.try_lock() {
        m.retain(|e| e.1 != evicted_ptr);
    }
}

/// A miss the gate puts right: the made look, the lead/story/generation and dress count when the miss happened,
/// and the frames left to wait for its files.
struct GateRepair {
    look: usize,
    lead: usize,
    set_story: u32,
    generation: u32,
    seen: u32,
    ticks_left: u32,
}
static GATE_REPAIR: Mutex<Option<GateRepair>> = Mutex::new(None);
static GATE_REPAIR_ACTIVE: AtomicBool = AtomicBool::new(false);
/// The title's own dresses of the played character the gate has seen (its own made looks not counted).
static GATE_DRESSES: AtomicU32 = AtomicU32::new(0);
/// Frames a repair waits for its look's files (about five seconds).
const GATE_REPAIR_TICKS: u32 = 300;

/// Frame tick, after `gate_make_pending`: dresses the played character once in the look made for a missed dress
/// (its files in, no newer dress of the title's since, the set unchanged, no cutscene, no Wear running).
fn gate_repair_tick() {
    if !GATE_REPAIR_ACTIVE.load(Acquire) {
        return;
    }
    let Ok(mut g) = GATE_REPAIR.try_lock() else { return };
    let Some(r) = g.as_mut() else {
        GATE_REPAIR_ACTIVE.store(false, Release);
        return;
    };
    let lock_wear = crate::dress_gate::keep_wear_look();
    let stale = !crate::dress_gate::on()
        || r.generation != crate::dress_gate::generation_for(r.lead)
        || r.seen != GATE_DRESSES.load(Relaxed)
        || lead_of_player() != Some(r.lead)
        || (!lock_wear && !crate::dress_gate_logic::story_allows(r.set_story, story_now(r.lead)));
    if stale || r.ticks_left == 0 {
        if !stale && GATE_SAID.fetch_add(1, Relaxed) < 40 {
            say(format_args!("dress gate: the worn look's files did not come in: the title's outfit stays until it dresses the character again"));
        }
        *g = None;
        GATE_REPAIR_ACTIVE.store(false, Release);
        return;
    }
    // Pause tick countdown while a cutscene or Wear/story_body dress holds the player.
    if crate::vise_link::cutscene_playing() || crate::player_wear::busy() || crate::story_body::busy() {
        return;
    }
    r.ticks_left -= 1;
    if !is_resident(r.look) {
        return;
    }
    let look = r.look;
    *g = None;
    GATE_REPAIR_ACTIVE.store(false, Release);
    drop(g);
    let player = local_player();
    if player == 0 {
        return;
    }
    if GATE_SAID.fetch_add(1, Relaxed) < 40 {
        say(format_args!("dress gate: the title dressed the character before the worn look was made: it goes back on now"));
    }
    dress_in(player, look, "the worn look with the title's new pieces");
}

/// Order-independent non-zero fingerprint of the currently worn clothing set (keyed into `GATE_MADE` so quick-wheel
/// take-offs after changing outfits never hit a stale `Replace` entry from an earlier worn set).
fn worn_hash_of(clothes: &[crate::dress_gate_logic::Piece]) -> u32 {
    let mut ids: Vec<u32> = clothes.iter().map(|p| p.item).collect();
    ids.sort_unstable();
    ids.dedup();
    let h = ids.iter().fold(0x811c_9dc5u32, |acc, &id| (acc ^ id).wrapping_mul(0x0100_0193));
    if h == 0 { 1 } else { h }
}

/// Outfits the hook saw that are not made yet: ((asked id, filed, lead, generation, worn_hash), look bytes, dress count).
static GATE_PENDING: Mutex<Vec<((u32, u32, u32, u32, u32), Sixteen, u32)>> = Mutex::new(Vec::new());
static GATE_PENDING_NONEMPTY: AtomicBool = AtomicBool::new(false);
/// Made looks by (asked id, filed, lead, generation, worn_hash) -> (made look ptr or 0, resulting clothes).
static GATE_MADE: Mutex<Vec<((u32, u32, u32, u32, u32), usize, Vec<crate::dress_gate_logic::Piece>)>> = Mutex::new(Vec::new());

/// Per-lead dress gate set (`dress_gate::publish`, classified) with its active story outfit and seen generation.
static GATE_SET: [Mutex<Option<(crate::dress_gate_logic::SetState, u32)>>; crate::dress_gate::LEADS] = [Mutex::new(None), Mutex::new(None)];
static GATE_SEEN: [AtomicU32; crate::dress_gate::LEADS] = [AtomicU32::new(0), AtomicU32::new(0)];
/// Per-lead clothes the played character wears as the gate last left them (None: those of the set when it went on).
static GATE_WORN: [Mutex<Option<Vec<crate::dress_gate_logic::Piece>>>; crate::dress_gate::LEADS] = [Mutex::new(None), Mutex::new(None)];
static GATE_WORN_HASH: [AtomicU32; crate::dress_gate::LEADS] = [AtomicU32::new(0), AtomicU32::new(0)];
static GATE_SAID: AtomicU64 = AtomicU64::new(0);

/// Looks made for the cutscene eye: the asked look's (id, filed), the state of ours the made look lives in (0: the look
/// holds no eye item, nothing was made) and the 16 bytes of the made look.
static EYE_LOOKS: Mutex<Vec<((u32, u32), u32, usize)>> = Mutex::new(Vec::new());
/// As `EYE_LOOKS`, for peds that never wear the player's eye colour.
static FACE_LOOKS: Mutex<Vec<((u32, u32), u32, usize)>> = Mutex::new(Vec::new());
static EYE_LOOK_SAID: AtomicU64 = AtomicU64::new(0);
/// States of ours kept for made looks at most; the oldest is given back first.
const EYE_LOOKS_MAX: usize = 6;

/// Releases every composer state held in `EYE_LOOKS`, `FACE_LOOKS` and `LEADS[*].skin_state` under the game's composer lock
/// (fault-guarded), zeros `dress_retry`, and clears per-session hook trackers before save-load teardown.
pub fn on_save_load() {
    crate::dress_gate::clear();
    reset_title_hair();
    for lead in 0..crate::dress_gate::LEADS {
        GATE_SEEN[lead].store(0, Relaxed);
        GATE_WORN_HASH[lead].store(0, Release);
        *GATE_SET[lead].lock().unwrap_or_else(|e| e.into_inner()) = None;
        *GATE_WORN[lead].lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    GATE_PENDING.lock().unwrap_or_else(|e| e.into_inner()).clear();
    GATE_PENDING_NONEMPTY.store(false, Release);
    *GATE_REPAIR.lock().unwrap_or_else(|e| e.into_inner()) = None;
    GATE_REPAIR_ACTIVE.store(false, Release);
    GATE_MADE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    KEPT_STATE.store(0, Release);
    READY_EARLY_AT.store(0, Relaxed);
    FACE_WAIT.lock().unwrap_or_else(|e| e.into_inner()).clear();
    FACE_WAIT_NONEMPTY.store(false, Release);
    let mut states: Vec<u32> = Vec::new();
    for looks in [&EYE_LOOKS, &FACE_LOOKS, &WARDROBE_LOOKS] {
        let mut made = looks.lock().unwrap_or_else(|e| e.into_inner());
        states.extend(made.iter().filter_map(|&(_, st, _)| (st != 0).then_some(st)));
        made.clear();
    }
    for lead in &LEADS {
        lead.dress_retry.store(0, Relaxed);
        lead.skin_made.store(false, Relaxed);
        lead.skin_stale.store(true, Relaxed);
        let st = lead.skin_state.swap(0, Relaxed) as u32;
        if st != 0 {
            states.push(st);
        }
    }
    release_states(&states);
}

/// Drops cached `EYE_LOOKS` misses (`state == 0`) so looks checked before `EYE_SWAP` was populated are retried.
pub fn clear_eye_look_misses() {
    EYE_LOOKS.lock().unwrap_or_else(|e| e.into_inner()).retain(|e| e.1 != 0);
}

pub(crate) fn item_is_eye(base: usize, item: u32) -> bool {
    if crate::add_items_logic::is_eye_child(item) || matches!(item, 0x9b09_8d4e | 0x9035_5d25) {
        return true;
    }
    if base == 0 {
        return false;
    }
    match crate::probe_logic::metaped_lookup(
        &crate::live::ProcMem,
        base,
        crate::add_items_logic::ITEM_TYPE,
        item,
    ) {
        Ok(crate::probe_logic::Lookup::Found(r)) => {
            mem::u32(r + 0x18) == Some(crate::add_items_logic::EYE_CATEGORY)
        }
        _ => false,
    }
}

pub(crate) fn item_is_brow(base: usize, item: u32) -> bool {
    if crate::probe_logic::BASE_BROW_KITS.contains(&item) {
        return true;
    }
    if base == 0 || crate::probe_logic::is_non_brow_gel(item) {
        return false;
    }
    cat_of(base, item) == Some(0x7C50_AD43)
}

/// Normalizes eye items in `whole` for a lead's look: swaps the played lead's eyes to their synthetic eye child when
/// `eye_on`, swaps lingering synthetic eye children back to their stock parent when `!eyes` (partner / non-played ped
/// must never carry the active player's shared private eye texture), and unconditionally restores `raw_eye` when a
/// whole outfit (`>= 15` pieces) has zero eye items (save dropped synthetic eye child). Returns `(pieces, restored_eye)`.
fn normalize_face_eyes(
    whole: &[(u32, u32)],
    eyes: bool,
    eye_on: bool,
    raw_eye: u32,
    is_eye: &dyn Fn(u32) -> bool,
    swap_eye: &dyn Fn(u32) -> Option<u32>,
    eye_parent: &dyn Fn(u32) -> Option<u32>,
) -> (Vec<(u32, u32)>, Option<u32>) {
    let mut pieces: Vec<(u32, u32)> = if eye_on {
        whole.iter().map(|p| (swap_eye(p.0).unwrap_or(p.0), p.1)).collect()
    } else if !eyes {
        whole
            .iter()
            .map(|p| {
                let id = if crate::add_items_logic::is_eye_child(p.0) {
                    eye_parent(p.0).unwrap_or(raw_eye)
                } else {
                    p.0
                };
                (id, p.1)
            })
            .collect()
    } else {
        whole.to_vec()
    };
    let mut restored = None;
    if whole.len() >= 15 && !pieces.iter().any(|&(id, _)| is_eye(id)) {
        let eff_eye = if eye_on { swap_eye(raw_eye).unwrap_or(raw_eye) } else { raw_eye };
        pieces.push((eff_eye, crate::add_items_logic::DEFAULT_VAR));
        restored = Some(eff_eye);
    }
    (pieces, restored)
}

fn fallback_eye_for(lead: &Lead, base: usize) -> u32 {
    if lead.wearing() {
        if let Ok(wp) = lead.wearing_pieces.try_lock() {
            if let Some(&(id, _)) = wp.iter().find(|&&(id, _)| item_is_eye(base, id)) {
                return id;
            }
        }
        let lp = lead.look.load(Relaxed);
        if lp >= 0x1_0000 {
            if let Some(pieces) = look_pieces(lp as u64) {
                if let Some(&(id, _)) = pieces.iter().find(|&&(id, _)| item_is_eye(base, id)) {
                    return id;
                }
            }
        }
    }
    if lead.index == 1 { 0x9035_5d25 } else { 0x9b09_8d4e }
}

/// Whose choices and first look go on lead `index`: the character they wear, or their own.
fn face_key(index: usize) -> u64 {
    match settings::character(index).key {
        key if key != 0 && !settings::restore() => key,
        _ => LEADS[index].key,
    }
}

/// The items of every whole look read this session with `item` in it (`skin_match_logic`: whose head this is): the looks of
/// the characters picked for the leads first, since an outfit the title put together can hold two people's pieces. None:
/// the looks are in use, ask again.
pub(crate) fn looks_with(item: u32) -> Option<Vec<Vec<u32>>> {
    let seen = PIECES_SEEN.try_lock().ok()?;
    let own: Vec<(u32, u32)> = LEADS
        .iter()
        .flat_map(|l| [&l.look, &l.own_look])
        .map(|l| l.load(Relaxed))
        .filter(|&l| l != 0)
        .filter_map(|l| Some((mem::u32(l)?, mem::u32(l + 4)?)))
        .collect();
    let mut found: Vec<_> = seen.iter().filter_map(|(k, p)| Some((!own.contains(k), *k, p.as_ref()?))).filter(|(_, _, p)| p.iter().any(|x| x.0 == item)).collect();
    found.sort_unstable_by_key(|f| (f.0, f.1));
    Some(found.into_iter().map(|(_, _, p)| p.iter().map(|x| x.0).collect()).collect())
}

/// [`crate::story_body_logic::right_face`] for lead `index`, from what is known of the heads the leads wear.
pub(crate) fn right_face(pieces: &mut Vec<(u32, u32)>, index: usize) -> bool {
    let base = crate::preview_copy::base();
    if base == 0 || !pieces.iter().any(|p| crate::story_body_logic::lucias_brows_or_lashes(p.0)) {
        return false;
    }
    let key = face_key(index);
    let mut looks = vec![crate::player_wear::first_look(key)];
    for lead in &LEADS {
        looks.extend([&lead.look, &lead.own_look].map(|l| l.load(Relaxed)).into_iter().filter(|&l| l != 0).filter_map(|l| {
            // the menu asks from its own thread, where the title's composer is not ours to use: what was read before
            if on_game_thread() { look_pieces(l as u64) } else { seen_pieces(l) }
        }));
    }
    crate::story_body_logic::right_face(pieces, &crate::player_wear::chosen_face(key), &looks, &|i| cat_of(base, i))
}

/// The look with the face put right: the head's own brows and lashes for Lucia's, and with `eyes` the player's eye colour
/// (or the eye item a saved look is missing because a previous save dropped a runtime-only `0xfffb00c0+` eye child).
/// `head`: what the player chose besides clothes (`player_wear::chosen_head`), put on too.
/// Made in a state of ours as the base skin is (the game's own states are never changed). Kept per look; None when
/// nothing is to change.
fn face_look(lead: &Lead, asked: u64, eyes: bool, head: Option<(Pieces, Option<(u32, u32)>)>) -> Option<u64> {
    let looks = if eyes { &EYE_LOOKS } else { &FACE_LOOKS };
    let base = BASE.load(Relaxed);
    if crate::vise_link::save_loading(base) {
        return None;
    }
    if asked < 0x1_0000 {
        return None;
    }
    let eye_on = eyes && crate::add_items::EYE_ON.load(Relaxed);
    // other brows, or another head, chosen: made anew
    let brows = crate::player_wear::chosen_face(face_key(lead.index));
    let chosen = brows.iter().chain(head.iter().flat_map(|(kept, hair)| kept.iter().chain(hair))).fold(0u32, |h, p| (h ^ p.0 ^ p.1.rotate_left(7)).wrapping_mul(0x0100_0193));
    let key = (mem::u32(asked as usize)?, mem::u32(asked as usize + 4)? ^ chosen);
    {
        let Ok(made) = looks.try_lock() else {
            return None;
        };
        if let Some(&(_, state, look)) = made.iter().find(|m| m.0 == key) {
            drop(made);
            if state != 0 && !is_resident(look) {
                request_look_async(state);
            }
            return (state != 0).then_some(look as u64);
        }
    }
    let whole = look_pieces(asked).filter(|p| !p.is_empty())?;
    let raw_eye = fallback_eye_for(lead, base);
    let (mut pieces, restored_eye) = normalize_face_eyes(
        &whole,
        eyes,
        eye_on,
        raw_eye,
        &|id| item_is_eye(base, id),
        &crate::add_items::eye_swap,
        &crate::add_items_logic::parent_of_added_child,
    );
    if let Some((kept, hair)) = head {
        let with = crate::player_wear::with_chosen_head(&pieces, &kept, hair);
        if with != pieces {
            let new: Pieces = with.iter().copied().filter(|p| !pieces.contains(p)).collect();
            say(format_args!("{}: look {:08x} gets the hair and face chosen in the menu: {} of {} pieces go, on go: {}", lead.name, key.0, pieces.iter().filter(|p| !with.contains(p)).count(), pieces.len(), shown(&new)));
            pieces = with;
        }
    }
    if right_face(&mut pieces, lead.index) {
        let new: Pieces = pieces.iter().copied().filter(|p| !whole.contains(p)).collect();
        say(format_args!("{}: look {:08x} holds Lucia's brows or lashes on another head, the right ones go on: {}", lead.name, key.0, shown(&new)));
    }
    if let Some(eff_eye) = restored_eye {
        say(format_args!(
            "{}: restored missing eye 0x{:08x} onto look {:08x} (save dropped synthetic eye child)",
            lead.name, eff_eye, key.0
        ));
    }
    let item_ids: Vec<u32> = pieces.iter().map(|p| p.0).collect();
    if let Some(brow) = crate::probe_logic::missing_lead_brows(&item_ids, &|id| item_is_brow(base, id)) {
        pieces.push((brow, crate::add_items_logic::DEFAULT_VAR));
        say(format_args!(
            "{}: restored missing base brows 0x{:08x} onto look {:08x}",
            lead.name, brow, key.0
        ));
    }
    if pieces == whole {
        // the look of another head may only be readable later
        if !whole.iter().any(|p| crate::story_body_logic::lucias_brows_or_lashes(p.0)) {
            if let Ok(mut made) = looks.try_lock() {
                made.push((key, 0, 0));
            }
        }
        return None;
    }
    // the oldest made look gives its state back when the kept ones are as many as allowed
    let evicted = looks.try_lock().ok().and_then(|mut m| if m.iter().filter(|e| e.1 != 0).count() >= EYE_LOOKS_MAX { m.iter().position(|e| e.1 != 0).map(|i| m.remove(i)) } else { None });
    let made = make_look(&pieces, key.1 ^ if eyes { 0x5a5a_0016 } else { 0x5a5a_0018 }, evicted.map(|e| e.1), false);
    let (made_ok, state_used, out) = match made {
        Some((st, bytes)) => (true, st, Sixteen(bytes)),
        None => (false, 0, Sixteen([0; 16])),
    };
    say(format_args!("face: look {:#010x} filed {:#010x}: {} pieces, face put right: {}", key.0, key.1, pieces.len(), if made_ok { format!("made {:02x?}", &out.0[..12]) } else { "no look came of it".to_string() }));
    let ptr = if made_ok {
        Box::leak(Box::new(Sixteen(out.0))).0.as_ptr() as usize
    } else {
        0
    };
    if let Ok(mut made) = looks.try_lock() {
        // a failed make is not tried again for this look
        made.push((key, if made_ok { state_used } else { 0 }, ptr));
    }
    if !made_ok {
        return None;
    }
    request_look_async(state_used);
    Some(ptr as u64)
}

/// Puts `pieces` together into a new look of ours under the game's composer lock: a fresh state, every piece added,
/// `filed` written when the entry has none, the look made. Some((state, the made look's 16 bytes)); None when no
/// state was free or no look came of it (its state then given back). `evict`: a state of ours released first.
/// Shared by the cutscene eye (`eye_look`) and the home wardrobe on a swapped lead (`title_look`).
fn make_look(pieces: &[(u32, u32)], filed: u32, evict: Option<u32>, strict: bool) -> Option<(u32, [u8; 16])> {
    let c = composer();
    let mut out = Sixteen([0; 16]);
    let (place, blocks) = (Sixteen([0; 16]), [[0u8; 32]; 2]);
    let mut made_ok = false;
    let mut state_used = 0u32;
    // SAFETY: as `base_skin`: the game's thread, the composer's lock, a state of ours; every call including
    // lock/unlock is fault-guarded.
    if crate::guard::guarded(|| unsafe { (c.lock)(c.the_lock) }).is_ok() {
        let _ = crate::guard::guarded(|| unsafe {
            if let Some(st) = evict.filter(|st| *st != 0) {
                (c.clear)(st);
                (c.release)(st);
            }
            let (mut fresh, mut reused) = (0u32, 0u8);
            (c.alloc)(&mut fresh, &mut reused, 1);
            if fresh != 0 && fresh != u32::MAX {
                state_used = fresh;
                (c.clear)(fresh);
                let mut refused = false;
                for piece in pieces {
                    let pair = [piece.0, piece.1];
                    // `strict` (the dress gate, Modmee dressgate.inc:276-286): a piece the composer refuses drops the
                    // whole compose, so the title's own outfit goes on unchanged
                    refused |= (c.add)(pair.as_ptr(), fresh, 0, 0) == 0 && strict;
                    if refused {
                        break;
                    }
                }
                let entry = if refused { 0 } else { (c.entry_of)(fresh) as usize };
                if entry >= 0x1_0000 && mem::u32(entry + 4).is_some() {
                    if mem::u32(entry + 4) == Some(0) {
                        ((entry + 4) as *mut u32).write_unaligned(filed);
                    }
                    (c.recompute)(entry as u64);
                    (c.make)(out.0.as_mut_ptr(), entry as u64, 1, place.0.as_ptr(), blocks[0].as_ptr(), blocks[1].as_ptr());
                    made_ok = out.0[..8] != [0u8; 8];
                }
                if !made_ok {
                    (c.clear)(fresh);
                    (c.release)(fresh);
                    state_used = 0;
                }
            }
        });
        let _ = crate::guard::guarded(|| unsafe { (c.unlock)(c.the_lock) });
    }
    made_ok.then_some((state_used, out.0))
}

/// Looks made for a home wardrobe or car trunk outfit on a swapped lead: the asked look's (id, filed), the state of
/// ours the made look lives in (0: nothing made) and the 16 bytes of the made look.
static WARDROBE_LOOKS: Mutex<Vec<((u32, u32), u32, usize)>> = Mutex::new(Vec::new());
const WARDROBE_LOOKS_MAX: usize = 12;

/// Records a composed look in `WARDROBE_LOOKS`; releases its composer state if `WARDROBE_LOOKS` is contended.
fn store_wardrobe_look(key: (u32, u32), made: Option<(u32, [u8; 16])>) -> Result<Option<(u32, usize)>, ()> {
    match made {
        Some((st, bytes)) => {
            if let Ok(mut m) = WARDROBE_LOOKS.try_lock() {
                let ptr = Box::leak(Box::new(Sixteen(bytes))).0.as_ptr() as usize;
                m.push((key, st, ptr));
                Ok(Some((st, ptr)))
            } else {
                release_states(&[st]);
                Err(())
            }
        }
        None => {
            if let Ok(mut m) = WARDROBE_LOOKS.try_lock() {
                m.push((key, 0, 0));
            }
            Ok(None)
        }
    }
}

/// The metaped category of `item` (+0x18 of its record); None when the table does not have it.
fn cat_of(base: usize, item: u32) -> Option<u32> {
    match crate::probe_logic::metaped_lookup(&crate::live::ProcMem, base, crate::add_items_logic::ITEM_TYPE, item) {
        Ok(crate::probe_logic::Lookup::Found(r)) => mem::u32(r + 0x18),
        _ => None,
    }
}

static TITLE_HAIR: [Mutex<TitleHair>; settings::LEADS] = [const { Mutex::new(TitleHair::new()) }; settings::LEADS];
/// A save load or a new player: the title's outfits are seen anew. Hair chosen until then stays the pick; an empty record
/// is no barber left without buying.
pub(crate) fn reset_title_hair() {
    crate::player_wear::keep_title_pick();
    for hair in &TITLE_HAIR {
        *hair.lock().unwrap_or_else(|e| e.into_inner()) = TitleHair::default();
    }
    *SWAPPED_LOOK.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *HANDED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    TITLE_ON.store(false, Relaxed);
}

/// The lead whose own body is in an outfit of the title's: 0 Lucia, 1 Jason.
fn made_on(pieces: &[(u32, u32)]) -> Option<usize> {
    if lucias_body(pieces) {
        Some(0)
    } else {
        pieces.iter().any(|(c, _)| crate::appearance_logic::JASON_BODY.contains(c)).then_some(1)
    }
}

/// The `PLAYER_BODY` code of a body.
fn body_code(g: cac_core::Gender) -> u8 {
    match g {
        cac_core::Gender::Male => 1,
        cac_core::Gender::Female => 2,
        cac_core::Gender::Any => 0,
    }
}

fn is_headwear(item: u32) -> bool {
    crate::catalog_category(item).is_some_and(|c| crate::probe_logic::is_headwear_cat(&c))
}

/// `GET_PERSCHAR_OUTFIT`'s own read: `ecx` the character, the story outfit the title holds for them in `eax`.
const STORY_OUTFIT: usize = 0x04be_9410;
const STORY_OUTFIT_BYTES: [u8; 16] = [0x48, 0x83, 0xec, 0x28, 0xe8, 0xa7, 0x3d, 0x3e, 0x00, 0x48, 0x85, 0xc0, 0x74, 0x08, 0x8b, 0x40];

/// The story outfit the title names for lead `index` now (a mission's, the prologue's); 0: none.
fn story_now(index: usize) -> u32 {
    let mut live = [0u8; 16];
    if BASE.load(Relaxed) == 0 || !mem::bytes(at(STORY_OUTFIT), &mut live) || live != STORY_OUTFIT_BYTES {
        return 0;
    }
    // SAFETY: a table lookup of the title's (bytes checked) with one u32 argument, which writes nothing; guarded.
    let f: unsafe extern "win64" fn(u32) -> u32 = unsafe { std::mem::transmute(at(STORY_OUTFIT)) };
    crate::guard::guarded(|| unsafe { f(LEAD_IDENTITY[index]) }).unwrap_or(0)
}

/// What the outfit shown to `see_title_hair` last changes on lead `index`'s picked look.
fn title_change(index: usize) -> TitleChange {
    // Lucia's ON: the title's clothes always win
    if index == 0 && settings::wardrobe(index) == Wardrobe::On {
        return TitleChange::Outfit;
    }
    TITLE_HAIR[index].try_lock().map_or(TitleChange::Nothing, |t| t.change())
}

/// The person the player became by a model change: their model record and the look picked for them.
static SWAPPED_LOOK: Mutex<Option<(u64, Pieces)>> = Mutex::new(None);
/// That person wears an outfit change of the title's now, not the look picked.
static TITLE_ON: AtomicBool = AtomicBool::new(false);
/// A made look given to the title for the player's ped before its files were there: (ped, look, frames left).
static HANDED: Mutex<Option<(u64, usize, usize)>> = Mutex::new(None);
static HANDED_ACTIVE: AtomicBool = AtomicBool::new(false);
/// `handed_tick` is dressing the player's ped.
static HANDING: AtomicBool = AtomicBool::new(false);
/// Frames `HANDED` waits for its files: at a load every piece of the save's outfit streams in.
const HANDED_WAIT_TICKS: usize = 1800;

/// Script thread, once per change of the player's look: `pairs` as worn now.
pub(crate) fn note_swapped_look(pairs: &[(u32, u32)]) {
    if !crate::model_swap::playing_other() || crate::model_swap::busy() || TITLE_ON.load(Relaxed) {
        return;
    }
    if let (Some(record), Ok(mut s)) = (mem::u64(local_player() as usize + 0x20), SWAPPED_LOOK.lock()) {
        *s = Some((record, pairs.to_vec()));
    }
}

/// The look for the person the player became when the title dresses them in an outfit made on a lead: its clothes go onto
/// their own body, head and hair when it is made for their body (mr1, fr1), else the look picked stays. None: left as is.
fn swapped_worn(appearance: u64, record: u64) -> Option<u64> {
    if appearance < 0x1_0000 || mem::u8(appearance as usize + 8)? & 0xf != 3 || is_wardrobe_made(appearance) {
        return None;
    }
    let native = look_pieces(appearance)?;
    let index = made_on(&native)?;
    see_title_hair(index, &native);
    let worn = SWAPPED_LOOK.try_lock().ok()?.as_ref().filter(|s| s.0 == record)?.1.clone();
    let code = crate::overlay::body_of_key(crate::coll_dress::PLAYER_MODEL.load(Relaxed)).map_or_else(|| crate::probe_logic::PLAYER_BODY.load(Relaxed), body_code);
    let change = match title_change(index) {
        _ if settings::wardrobe(index) == Wardrobe::Off => TitleChange::Nothing,
        TitleChange::Outfit | TitleChange::Headwear if !made_for_body(index, code) => TitleChange::Nothing,
        c => c,
    };
    let made = title_look(index, &worn, None, true, change, appearance, &native);
    let on = made.is_some() && change != TitleChange::Nothing;
    TITLE_ON.store(on, Relaxed);
    made.or_else(|| title_look(index, &worn, None, true, TitleChange::Nothing, appearance, &native))
}

/// The player's ped is dressed: a made `look` whose files are not there yet, or which the title's own request does not
/// fit, is put on by us once its files are there (`handed_tick`); any other whole outfit calls that off.
fn note_handed(regs: &Regs, look: Option<u64>) {
    if regs.rcx != local_player() || mem::u8(regs.rdx as usize + 8).is_none_or(|k| k & 0xf == 1) {
        return;
    }
    let wait = look.filter(|&l| is_wardrobe_made(l)).filter(|&l| {
        let (resident, fits) = (is_resident(l as usize), gate_fits(l as usize, mem::u64(std::ptr::addr_of!(regs.ret) as usize + 0x28)));
        static SAID: AtomicU64 = AtomicU64::new(0);
        let id = mem::u64(l as usize).unwrap_or(0) ^ (u64::from(resident) << 1) ^ u64::from(fits);
        if SAID.swap(id, Relaxed) != id {
            say(format_args!("  the made look: files there: {resident}, taken as the title asked: {fits}"));
        }
        !resident || !fits
    });
    if let Ok(mut h) = HANDED.try_lock() {
        *h = wait.map(|l| (regs.rcx, l as usize, HANDED_WAIT_TICKS));
        HANDED_ACTIVE.store(h.is_some(), Release);
    }
}

/// Other peds of the leads' models (the pause page's, the partner) the title dressed while the files of their outfit
/// with the right face were not in: (ped, that look, frames left, model). Such a ped may never be dressed again, so the
/// look goes on as soon as it can.
static FACE_WAIT: Mutex<Vec<(u64, usize, usize, u64)>> = Mutex::new(Vec::new());
static FACE_WAIT_NONEMPTY: AtomicBool = AtomicBool::new(false);

/// The title dresses this ped in a whole outfit: what it waited for before is out of date.
fn face_wait_over(regs: &Regs) {
    if !FACE_WAIT_NONEMPTY.load(Acquire) {
        return;
    }
    if mem::u8(regs.rdx as usize + 8).is_some_and(|k| k & 0xf != 1) {
        if let Ok(mut w) = FACE_WAIT.try_lock() {
            w.retain(|e| e.0 != regs.rcx);
            if w.is_empty() {
                FACE_WAIT_NONEMPTY.store(false, Release);
            }
        }
    }
}

/// Every frame while the title is paused, from the frame hook: `tick` may stand still then, and the lead on the pause
/// page waits for their right face.
pub(crate) fn paused_tick() {
    let base = BASE.load(Relaxed);
    if UNLOADING.load(Acquire) || base == 0 || !on_game_thread() || crate::vise_link::save_loading(base) || IN_TICK.swap(true, AcqRel) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    struct InTick;
    impl Drop for InTick {
        fn drop(&mut self) {
            IN_TICK.store(false, Release);
        }
    }
    let _in_tick = InTick;
    if !UNLOADING.load(Acquire) {
        face_wait_tick();
    }
}

/// Every frame outside cutscenes: the peds of `FACE_WAIT` whose files are in, when they still exist.
fn face_wait_tick() {
    if !FACE_WAIT_NONEMPTY.load(Acquire) {
        return;
    }
    let ready: Vec<(u64, usize)> = {
        let Ok(mut w) = FACE_WAIT.try_lock() else { return };
        if w.is_empty() {
            FACE_WAIT_NONEMPTY.store(false, Release);
            return;
        }
        if crate::player_wear::busy() || crate::model_swap::busy() {
            return;
        }
        let mut ready = Vec::new();
        w.retain_mut(|(ped, look, left, model)| {
            *left = left.saturating_sub(1);
            let made = is_eye_made(*look);
            if made && *left != 0 && !is_resident(*look) {
                return true;
            }
            let why = if !made {
                "that outfit was given up"
            } else if *left == 0 {
                "its files did not come in"
            } else if !crate::preview_copy::ped_there(crate::preview_copy::base(), *ped as usize, *model) {
                "the ped is gone"
            } else {
                ready.push((*ped, *look));
                return false;
            };
            say(format_args!("face: ped {ped:#x} does not get their outfit with the right face in it: {why}"));
            false
        });
        if w.is_empty() {
            FACE_WAIT_NONEMPTY.store(false, Release);
        }
        ready
    };
    for (ped, look) in ready {
        HANDING.store(true, Relaxed);
        dress_in(ped, look, "their outfit with the right face in it");
        HANDING.store(false, Relaxed);
    }
}

/// Every frame outside cutscenes: puts the look `note_handed` waits for on once its files are there.
fn handed_tick() {
    if !HANDED_ACTIVE.load(Acquire) {
        return;
    }
    let ready = {
        let Ok(mut h) = HANDED.try_lock() else { return };
        let Some((ped, look, left)) = *h else {
            HANDED_ACTIVE.store(false, Release);
            return;
        };
        if !is_wardrobe_made(look as u64) && !is_eye_made(look) {
            *h = None; // its state went to another look
            HANDED_ACTIVE.store(false, Release);
            return;
        }
        if crate::player_wear::busy() || crate::model_swap::busy() {
            return;
        }
        let resident = is_resident(look);
        if !resident && left <= 1 {
            say(format_args!("  the files of look {:#010x} did not come in: what the title put on stays", mem::u32(look).unwrap_or(0)));
        }
        *h = (!resident && left > 1 && ped == local_player()).then_some((ped, look, left.saturating_sub(1)));
        HANDED_ACTIVE.store(h.is_some(), Release);
        (resident && ped == local_player()).then_some((ped, look))
    };
    if let Some((ped, look)) = ready {
        HANDING.store(true, Relaxed);
        dress_in(ped, look, if is_eye_made(look) { "their outfit with the right face in it" } else { "the title's outfit on the character played" });
        HANDING.store(false, Relaxed);
    }
}

/// The lead the player is or plays another person as.
fn lead_of_player() -> Option<usize> {
    if crate::model_swap::playing_other() {
        return crate::model_swap::original_lead().map(|g| usize::from(g == cac_core::Gender::Male));
    }
    let record = mem::u64(local_player() as usize + 0x20)?;
    LEADS.iter().position(|l| l.known() && (l.record.load(Relaxed) as u64 == record || (l.body_theirs() && l.other_record.load(Relaxed) as u64 == record)))
}

/// The lead's key when `model` is the character's own model a lead is built from.
pub(crate) fn lead_built_from(model: u64) -> Option<u64> {
    LEADS.iter().find(|l| l.body_theirs() && settings::character(l.index).key == model).map(|l| l.key)
}

/// A look was picked in the menu for lead `index` (None: the played one): the title's clothes of now are no change to it.
pub(crate) fn look_picked(index: Option<usize>) {
    if let Some(t) = index.or_else(lead_of_player).and_then(|i| Some((TITLE_HAIR.get(i)?, i))) {
        t.0.lock().unwrap_or_else(|e| e.into_inner()).picked(story_now(t.1));
    }
    *HANDED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    TITLE_ON.store(false, Relaxed);
    crate::body_split::read_again();
}

/// Shows `TITLE_HAIR` one outfit of the title made on the lead.
fn see_title_hair(index: usize, native: &[(u32, u32)]) {
    let base = BASE.load(Relaxed);
    let (story, kept) = (story_now(index), crate::player_wear::kept_story(LEADS[index].key));
    let Ok(mut t) = TITLE_HAIR[index].try_lock() else { return };
    let (mut hair, mut clothes, mut headwear) = (Vec::new(), Vec::new(), Vec::new());
    for &(item, var) in native {
        match cat_of(base, item) {
            Some(c) if crate::appearance_logic::is_hair(c) => hair.push((c, item, var)),
            Some(c) if crate::appearance_logic::is_person(c) => {}
            _ if is_headwear(item) => headwear.push(item),
            _ => clothes.push(item),
        }
    }
    t.story(story, kept);
    t.see(hair, clothes, headwear);
}

/// The hairstyle chosen at a barber or mirror for the character lead `index` plays as.
pub fn title_hairstyle(index: usize, is_hairstyle: impl Fn(u32) -> bool) -> Option<(u32, u32)> {
    TITLE_HAIR.get(index)?.try_lock().ok()?.chosen.iter().filter_map(|c| c.1).find(|p| is_hairstyle(p.0))
}

/// Another character, or hair picked in the menu: the barber's choice no longer counts.
pub fn forget_title_hair(index: usize) {
    if let Some(t) = TITLE_HAIR.get(index) {
        t.lock().unwrap_or_else(|e| e.into_inner()).forget();
    }
    crate::player_wear::keep_title_pick();
}

/// Bandaid 0.0.3 handoff, iteration 3: Lucia playing as another character picks an outfit at a home wardrobe or the
/// car trunk. The game puts it together on Lucia's own base (her body in it), so the guard put the worn look back
/// and the outfit was lost. Here what it changes goes onto the worn character instead (missions and shops too): the
/// person and hair pieces of `worn` (body, head, skin, hair), then the clothes `clothes_after` says, without the lead's
/// body, person or hair pieces. The hairstyle `pick`ed in the menu, or hair chosen at a barber or mirror
/// (`TITLE_HAIR`), goes on instead of the worn look's. `foreign`: on the character's own model, which shows no body
/// unless its own is known. Made once per outfit and result (`WARDROBE_LOOKS`); None when nothing could be made.
fn title_look(index: usize, worn: &[(u32, u32)], pick: Option<(u32, u32)>, foreign: bool, change: TitleChange, appearance: u64, native: &[(u32, u32)]) -> Option<u64> {
    let base = BASE.load(Relaxed);
    if base == 0 || worn.is_empty() || crate::vise_link::save_loading(base) {
        return None;
    }
    let mut hair: Vec<(u32, Option<(u32, u32)>)> = Vec::new();
    if change != TitleChange::Nothing {
        hair = TITLE_HAIR[index].try_lock().ok()?.chosen.clone();
        if let Some(p) = pick {
            if let Some(c) = cat_of(base, p.0).filter(|c| !hair.iter().any(|h| h.0 == *c)) {
                hair.push((c, Some(p)));
            }
        }
    }
    // the tables decide first; the body split the title showed us (its appearance copy) adds the cast's own pieces
    let identity = |item: u32| {
        cat_of(base, item).is_some_and(|c| crate::appearance_logic::is_person(c) || crate::appearance_logic::is_hair(c))
            || crate::body_split::is_body(item)
    };
    if foreign && change != TitleChange::Nothing && !worn.iter().any(|p| crate::body_split::is_body(p.0)) {
        return None;
    }
    let (mut pieces, worn_clothes): (Pieces, Pieces) = worn.iter().copied().partition(|p| identity(p.0));
    pieces.retain(|p| !cat_of(base, p.0).is_some_and(|c| hair.iter().any(|h| h.0 == c)));
    pieces.extend(hair.iter().filter_map(|h| h.1));
    let kept = pieces.len();
    let theirs: Pieces = native.iter().copied().filter(|p| !LUCIA_BODY.contains(&p.0) && !crate::appearance_logic::JASON_BODY.contains(&p.0) && !identity(p.0)).collect();
    for p in clothes_after(change, &worn_clothes, &theirs, is_headwear) {
        if !pieces.iter().any(|q| q.0 == p.0) {
            pieces.push(p);
        }
    }
    let clothes = pieces.len() - kept;
    // the hair's variant for the hat or mask in the outfit
    if change != TitleChange::Nothing {
        let items: Vec<u32> = pieces.iter().map(|p| p.0).collect();
        let (_, tucked, _) = cac_core::styles::headwear_hair(&items, &mut |i| crate::catalog_category(i), &crate::headwear_hair_var);
        for p in &mut pieces {
            if let Some(t) = tucked.iter().find(|t| t.0 == p.0) {
                p.1 = t.1;
            }
        }
    }
    let result = pieces.iter().fold(0u32, |k, p| (k.rotate_left(5) ^ p.0).wrapping_mul(0x0100_0193) ^ p.1);
    let key = (mem::u32(appearance as usize)?, mem::u32(appearance as usize + 4)? ^ result);
    {
        let mut made = WARDROBE_LOOKS.try_lock().ok()?;
        if let Some(at) = made.iter().position(|m| m.0 == key) {
            // used last: the last to give its state back
            let m = made.remove(at);
            made.push(m);
            if m.1 != 0 && !is_resident(m.2) {
                request_look_async(m.1);
            }
            return (m.1 != 0).then_some(m.2 as u64);
        }
    }
    let made = if kept == 0 || (clothes == 0 && change == TitleChange::Outfit) {
        None
    } else {
        // the oldest made look gives its state back when the kept ones are as many as allowed
        let evicted = WARDROBE_LOOKS.try_lock().ok().and_then(|mut m| if m.iter().filter(|e| e.1 != 0).count() >= WARDROBE_LOOKS_MAX { m.iter().position(|e| e.1 != 0).map(|i| m.remove(i)) } else { None });
        if let Some((_, _, ev_ptr)) = evicted {
            prune_gate_made(ev_ptr);
        }
        make_look(&pieces, key.1 ^ 0x5a5a_0017, evicted.map(|e| e.1), false)
    };
    say(format_args!(
        "{} plays someone else{}: the game's outfit {:#010x} filed {:#010x} (story outfit {:#010x}) changes {change:?}: {clothes} clothing pieces go onto their {kept} person and hair pieces: {}",
        LEADS[index].name,
        if foreign { " on that person's own model" } else { "" },
        key.0,
        key.1,
        story_now(index),
        if made.is_some() { "made" } else { "no look came of it, the picked look stays" }
    ));
    let Ok(Some((state, ptr))) = store_wardrobe_look(key, made) else {
        return None;
    };
    request_look_async(state);
    Some(ptr as u64)
}

/// Whether `appearance` is one of the looks `title_look` made (its first 8 bytes, the look's id and filed hash).
fn is_wardrobe_made(appearance: u64) -> bool {
    let Some(a) = mem::u64(appearance as usize) else { return false };
    WARDROBE_LOOKS.try_lock().is_ok_and(|m| m.iter().any(|e| e.1 != 0 && mem::u64(e.2) == Some(a)))
}

/// Whether the look at `look` is one of ours with the eye child in it (`eye_look`).
fn is_eye_made(look: usize) -> bool {
    [&EYE_LOOKS, &FACE_LOOKS].iter().any(|looks| looks.try_lock().is_ok_and(|m| m.iter().any(|e| e.1 != 0 && e.2 == look)))
}

/// Gives our own composer states back under the game's composer lock, fault-guarded.
fn release_states(states: &[u32]) {
    let states: Vec<u32> = states.iter().copied().filter(|s| *s != 0).collect();
    if states.is_empty() || BASE.load(Relaxed) == 0 {
        return;
    }
    let c = composer();
    // SAFETY: releases our own composer states under the game's composer lock, fault-guarded.
    if crate::guard::guarded(|| unsafe { (c.lock)(c.the_lock) }).is_ok() {
        for st in states {
            let _ = crate::guard::guarded(|| unsafe {
                (c.clear)(st);
                (c.release)(st);
            });
        }
        let _ = crate::guard::guarded(|| unsafe { (c.unlock)(c.the_lock) });
    }
}

/// The composer's "add a piece" (`rcx` -> {component, variant}, `edx` the state's handle).
const ADD_PIECE: usize = 0x01d8_e120;
const ADD_PIECE_PROLOGUE: [u8; 16] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28];
/// Test 17: the state the game is putting together for a lead whose outfit the mod has just
/// set to the look picked in F5 (`states_merged`): the handle in the low half, the lead's index
/// plus one above it; 0 for none. While a piece is added to that state that the worn look
/// does not hold (the game's own cover for a bare chest, a piece linked to another), the add
/// is given `NEUTRAL` in its place: a piece the look does hold, which changes nothing.
static KEPT_STATE: AtomicU64 = AtomicU64::new(0);
static NEUTRAL: [std::sync::atomic::AtomicU32; 2] = [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];
static KEPT_OUT_SAID: AtomicU64 = AtomicU64::new(0);

unsafe extern "win64" fn piece_added(regs: *mut Regs) {
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    if crate::vise_link::save_loading(BASE.load(Relaxed)) {
        return;
    }
    let regs = unsafe { &mut *regs };
    // Test 17: a piece for the guarded state that the worn look does not hold is kept out.
    // Nothing is read from the title for any other add (this runs for every piece of every outfit).
    let guarded = KEPT_STATE.load(Acquire);
    if guarded != 0 && regs.rdx as u32 == guarded as u32 && NEUTRAL[0].load(Relaxed) != 0 {
        let from = regs.ret.wrapping_sub(BASE.load(Relaxed) as u64);
        let piece = (mem::u32(regs.rcx as usize).unwrap_or(0), mem::u32(regs.rcx as usize + 4).unwrap_or(0));
        let lead = &LEADS[((guarded >> 32) as usize).saturating_sub(1).min(LEADS.len() - 1)];
        let held = lead.wearing_pieces.try_lock().map(|worn| worn.contains(&piece)).unwrap_or(true);
        if !held {
            if KEPT_OUT_SAID.fetch_add(1, Relaxed) < 60 {
                say(format_args!(
                    "{} wears: the game adds {:08x}:{:08x} by itself to the outfit it is putting together (state {:#x}, from game+{from:#x}); the look picked in F5 does not hold it and the wardrobe is OFF: kept out",
                    lead.name, piece.0, piece.1, regs.rdx as u32
                ));
            }
            regs.rcx = NEUTRAL.as_ptr() as u64;
            return;
        }
    }
}

/// TEST 12 (2026-12-07 night): the game's "finish a state" (`game+0x2773c10`: `ecx` the state's
/// handle, `rdx` a list of 32-bit ids, `r8` a list of 12-byte records, both with the count at
/// `+4` and the pointer at `+8`). Read from the code the same evening: a script makes a state,
/// adds its few items, FINISHES it (this routine adds the base pieces and composes; after it
/// the state cannot be changed: `CLEAR_STATE` only empties a state whose `+0x7c` is still 0),
/// then dresses the ped from it (`game+0x27782f0`). The 12-byte records are taken to be looks
/// (id, filed, kind): the base the items are laid over.
///
/// And the fix tried here: for a lead who plays as a character with the wardrobe OFF, a state
/// whose base is the look that lead wears (the very look picked in F5, or one with the same
/// pieces) has the script's items taken out before it is finished. The game then composes
/// and puts on its own state, which is the look picked in F5: nothing is refused and nothing
/// answered falsely. `Lead::worn` leaves such an outfit alone (same pieces as the worn look).
const FINISH_STATE: usize = 0x0277_3c10;
const FINISH_STATE_PROLOGUE: [u8; 19] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xA8, 0x00, 0x00, 0x00];

/// The items a state holds now: the pairs behind `+0x50` of its entry, `+0x4c` of them.
fn state_items(entry: usize) -> Pieces {
    let (Some(count), Some(pairs)) = (mem::u32(entry + 0x4c).filter(|n| *n <= 255), mem::u64(entry + 0x50)) else {
        return Vec::new();
    };
    (0..count as usize).filter_map(|i| Some((mem::u32(pairs as usize + i * 8)?, mem::u32(pairs as usize + i * 8 + 4)?))).collect()
}

unsafe extern "win64" fn state_finished(regs: *mut Regs) {
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    if crate::vise_link::save_loading(BASE.load(Relaxed)) {
        return;
    }
    let regs = unsafe { &*regs };
    let handle = regs.rcx as u32;
    let list = |at: u64| (mem::u32(at as usize + 4).unwrap_or(0).min(8) as usize, mem::u64(at as usize + 8).unwrap_or(0) as usize);
    let (ids, ids_at) = list(regs.rdx);
    // Test 18: with look 14 loaded, the reported save's script dresses the lead through this
    // routine as well as through the merge (the ids are states: seen [0x150046, 0x70047]), and
    // Lucia's tank top came in here. The listed states get the same treatment as there.
    let listed: Vec<u32> = (0..ids).filter_map(|i| mem::u32(ids_at + i * 4)).collect();
    fit_states(handle, regs.ret, &listed, "finish");
}

/// TEST 13 (2026-12-07 night). Test 12 showed the fight in the reported save does not go
/// through "finish a state" at all: every 0.4 s a script makes an item state holding ONE piece
/// (Lucia's pendant, c3a087dc:69b66474), has `game+0x27a4e60` put a new state together from
/// a list of states (`rdx`: the count at `+4`, the handles behind `+8`), and dresses Lucia
/// from the new one. Read from the code: `0x27a50f0` empties the new state and copies every
/// listed state's pieces into it, the first one as it is (the base: what the ped has on), the
/// others as items laid over it.
///
/// Here, before the game does so: if the base state holds exactly the pieces of the look a
/// lead wears as a character with the wardrobe OFF, the other listed states are emptied
/// (`CLEAR_STATE`, which the game allows on a state not yet composed). The new state then
/// comes out as the look picked in F5, and the game puts on its own state. Written down, 300
/// times a session at most.
const MERGE_STATES: usize = 0x027a_4e60;
static MERGES_SAID: AtomicU64 = AtomicU64::new(0);

unsafe extern "win64" fn states_merged(regs: *mut Regs) {
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    if crate::vise_link::save_loading(BASE.load(Relaxed)) {
        return;
    }
    let regs = unsafe { &*regs };
    let count = mem::u32(regs.rdx as usize + 4).unwrap_or(0).min(8) as usize;
    let at = mem::u64(regs.rdx as usize + 8).unwrap_or(0) as usize;
    let ids: Vec<u32> = (0..count).filter_map(|i| mem::u32(at + i * 4)).collect();
    fit_states(regs.rcx as u32, regs.ret, &ids, "merge");
}
/// The states the game is about to put the state `new` together from (`ids`: the first is the
/// base, the others are laid over it), made to give the look a lead wears with the wardrobe
/// OFF; see `states_merged`. `what` names the routine in the log, `ret` its caller.
fn fit_states(new: u32, ret: u64, ids: &[u32], what: &str) {
    if ids.is_empty() {
        return;
    }
    KEPT_STATE.store(0, Release);
    let c = composer();
    struct ComposerLock<'a>(&'a Composer);
    impl Drop for ComposerLock<'_> {
        fn drop(&mut self) {
            let _ = crate::guard::guarded(|| unsafe { (self.0.unlock)(self.0.the_lock) });
        }
    }
    let items_of = |id: u32| -> Pieces {
        // SAFETY: the title's own getter for a state's entry, under the title's composer lock (both guarded).
        if crate::guard::guarded(|| unsafe { (c.lock)(c.the_lock) }).is_err() {
            return Vec::new();
        }
        let _lock = ComposerLock(&c);
        let entry = crate::guard::guarded(|| unsafe { (c.entry_of)(id) as usize }).unwrap_or(0);
        drop(_lock);
        if entry < 0x1_0000 { Vec::new() } else { state_items(entry) }
    };
    let base = items_of(ids[0]);
    let said = MERGES_SAID.fetch_add(1, Relaxed) < 300;
    if said {
        let others: Vec<String> = ids[1..].iter().map(|id| format!("{id:#x} [{}]", shown(&items_of(*id)))).collect();
        say(format_args!(
            "{what}: state {new:#x} is put together (asked from game+{:#x}) from the base {:#x} ({} pieces) and {} more: {}",
            ret.wrapping_sub(BASE.load(Relaxed) as u64),
            ids[0],
            base.len(),
            ids.len() - 1,
            others.join(", ")
        ));
    }
    if settings::restore() || base.is_empty() {
        return;
    }
    // Where the worn look's pieces go that the base lacks: the first state laid over it, or
    // the base itself when it is the only one.
    let over = *ids.get(1).unwrap_or(&ids[0]);
    // Test 14: test 13 never acted. The base in the reported save is one fixed state of 28
    // pieces (the body: all of them pieces of the worn look), and the other state holds the
    // clothes she has on plus what the script added (Lucia's pendant where Vicki's was). So:
    // when every piece of the base is a piece of the look a lead wears with the wardrobe OFF,
    // the other states are emptied and the first of them is given the worn look's remaining
    // pieces. Base and items together are then the look picked in F5, piece for piece.
    for lead in &LEADS {
        if !lead.known() || !lead.wearing() || (settings::wardrobe(lead.index) != Wardrobe::Off && !lead.body_theirs()) {
            continue;
        }
        let worn: Pieces = lead.wearing_pieces.try_lock().map(|p| p.clone()).unwrap_or_default();
        // Test 15: test 14 held for the look the save was loaded in and no other: the base is
        // the body AND hair of that look (after look 1 was picked it still held look 0's bun
        // 49ac91c5 and 4ddc4266, which look 1 has not), so it was no longer part of the worn
        // look. Now: a base of which two thirds or more are pieces of the worn look is this
        // lead's. If it is not part of the worn look, the base state itself is emptied and
        // given the whole worn look (the game lets a state that is not composed be changed);
        // the other states are emptied; the first of them gets what the base then still lacks.
        let held = base.iter().filter(|p| worn.contains(p)).count();
        if worn.is_empty() || held * 3 < base.len() * 2 {
            continue;
        }
        let before: Vec<usize> = ids[1..].iter().map(|id| items_of(*id).len()).collect();
        let stale = held != base.len();
        // Test 17: from here until the next such state, pieces the game adds to the new state
        // by itself are kept to those of the worn look (`piece_added`).
        NEUTRAL[0].store(worn[0].0, Relaxed);
        NEUTRAL[1].store(worn[0].1, Relaxed);
        KEPT_STATE.store(u64::from(new) | ((lead.index as u64 + 1) << 32), Release);
        // SAFETY: the title's own routines to empty a state and to add a piece to it, as the
        // base skin uses them; each takes the composer's lock itself and is fault-guarded.
        if crate::guard::guarded(|| unsafe {
            if stale {
                (c.clear)(ids[0]);
                for piece in &worn {
                    let pair = [piece.0, piece.1];
                    (c.add)(pair.as_ptr(), ids[0], 0, 0);
                }
            }
            for id in &ids[1..] {
                (c.clear)(*id);
            }
        })
        .is_err()
        {
            KEPT_STATE.store(0, Release);
            return;
        }
        let base_now = items_of(ids[0]);
        if crate::guard::guarded(|| unsafe {
            for piece in worn.iter().filter(|p| !base_now.contains(p)) {
                let pair = [piece.0, piece.1];
                (c.add)(pair.as_ptr(), over, 0, 0);
            }
        })
        .is_err()
        {
            KEPT_STATE.store(0, Release);
            return;
        }
        if said {
            let after = items_of(over);
            let odd: Pieces = base_now.iter().filter(|p| !worn.contains(p)).copied().collect();
            say(format_args!(
                "{} wears: the wardrobe is OFF and this is their body ({held} of the base's {} pieces are the worn look's){}: the base {:#x} now holds {} pieces ({} of them not the worn look's: {}); state {:#x} held {:?} items and now holds {}: {}",
                lead.name,
                base.len(),
                if stale { "; the base was of another look and is given the worn one" } else { "" },
                ids[0],
                base_now.len(),
                odd.len(),
                shown(&odd),
                over,
                before,
                after.len(),
                shown(&after)
            ));
        }
        break;
    }
}

/// Before the dress call in the game's wrapper: a repeat of the last replaced request for the
/// same ped within a second is answered "done" (`rax` = 1) and left out.
unsafe extern "win64" fn dress_called(regs: *mut Regs) {
    let regs = unsafe { &mut *regs };
    regs.rax = 0;
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    if crate::vise_link::save_loading(BASE.load(Relaxed)) {
        return;
    }
    if regs.rcx < 0x1_0000 || is_preview_copy(regs.rcx) {
        return;
    }
    let Some(lead) = mem::u64(regs.rcx as usize + 0x20).and_then(lead_of_record) else {
        return;
    };
    if lead.worn(regs.rdx).is_none() {
        return;
    }
    let mut look = [0u8; 12];
    if !mem::bytes(regs.rdx as usize, &mut look) {
        return;
    }
    let asked = (regs.rcx, look, regs.r8 as u8, regs.r9 as u32);
    let now = std::time::Instant::now();
    let Ok(mut last) = WEARS_LAST.try_lock() else {
        return;
    };
    // Never an outfit the game put together itself (kind 3: the wardrobe's, a shop's, a
    // save's). The filter was made for a look of kind 1 asked for 14 times a second without
    // end (after a grenade, 2026-12-02). Answered "done" without the call, the game waits for
    // an outfit that never comes: on 2026-12-05 one such answer in the wardrobe (as Mandy,
    // 22:36:22) was followed by a load that never finished, and the same answer given on
    // purpose in 0.5.6 left the quick menu dead.
    let composed = look[8] & 0xf == 3;
    // Test 2 (2026-12-07): the one case in which an outfit of kind 3 is answered "done" after
    // all. The game has asked for this very outfit `INSIST_TIMES` times in a row and was given
    // the look picked in F5 each time (`Lead::insisted`): the lead wears that look already, and
    // dressing them in it once more is only the flicker. The game goes on asking; nothing is
    // dressed. Six in a row is twice the most our own games have asked (3), so the wardrobe's
    // and the menus' requests, where a "done" without the call did harm, stay as they are.
    //
    // WITHDRAWN the same evening (`INSIST_DONE` false). It held the look and ended the asking,
    // here and in the reporter's game; but with it he could load no save but the autosave, on
    // two builds of the runtime: a loading screen without end. The load waits for the outfit it
    // asked for, as on 2026-12-05. The count and the log line stay; the request is dressed.
    if composed {
        let times = lead.insisted(regs.rdx);
        if times >= INSIST_TIMES && !INSIST_DONE {
            if times == INSIST_TIMES {
                say(format_args!(
                    "{} wears: the game asked {times} times in a row for an outfit of its own (filed {:#010x}) and was given the outfit picked in F5 each time (only noted: it is dressed again each time); {}",
                    lead.name,
                    u32::from_le_bytes([look[4], look[5], look[6], look[7]]),
                    lead.against_worn(regs.rdx)
                ));
            }
        } else if times >= INSIST_TIMES {
            regs.rax = 1;
            if times == INSIST_TIMES {
                say(format_args!(
                    "{} wears: the game asked {times} times in a row for an outfit of its own (filed {:#010x}) and was given the outfit picked in F5 each time: from now on this request is answered \"done\" and nobody is dressed again; {}",
                    lead.name,
                    u32::from_le_bytes([look[4], look[5], look[6], look[7]]),
                    lead.against_worn(regs.rdx)
                ));
            } else if times % 200 == 0 {
                say(format_args!("{} wears: the game still asks for that outfit (filed {:#010x}): {times} times in a row so far, answered \"done\"", lead.name, u32::from_le_bytes([look[4], look[5], look[6], look[7]])));
            }
            return;
        }
    }
    if let Some((before, when)) = last.as_ref() {
        if !composed && *before == asked && now.duration_since(*when) < WEARS_RUN {
            regs.rax = 1;
            let n = WEARS_SKIPPED.fetch_add(1, Relaxed) + 1;
            if n == 1 || n % 1000 == 0 {
                say(format_args!("{} wears: a repeat of the last request for the same ped was left out ({n} so far)", lead.name));
            }
        }
    }
    *last = Some((asked, now));
}

/// TEST 22 (2026-12-08), "body: theirs" with the lead's own identity and a choice of moves.
/// A lead built from a character's own model had no voice or subtitles, no punches or kicks
/// and an odd health bar (the user, 2026-12-07). A lead tried here, from notes the user was
/// given by someone building on this mod (not yet seen in a run of ours): the game reads two
/// words of a model's record only while it builds a ped of it, `+0x174` (who this is: the hash
/// of `player_lucia` / `player_jason` for a lead; it is also the key the game files a lead's
/// outfits under) and `+0x25c` (the brawling style). So, just before the game builds the lead
/// from the character's model, the lead's own identity and the moves chosen (the lead's own,
/// the other lead's, or the character's) are written into the character's record, and the
/// character's own two words are put back a few seconds later (`body_give_back`, from the
/// mod's own thread), so the game's own peds of that character stay as they were.
const RECORD_IDENTITY: usize = 0x174;
const RECORD_BRAWL: usize = 0x25c;
/// The identity each lead's own record must hold: checked before anything is written.
const LEAD_IDENTITY: [u32; 2] = [0xd058_819f, 0x072b_3ff4];
/// Test 24: was 3 s. The user saw (2026-12-09) the lead switched TO after a load come up with a red
/// health bar and no voice, while the lead played at the load was right: the game reads the record
/// again when a lead becomes the player, long after 3 s. So the words stay lent while the lead is
/// built from that model; they go back when the lead is built otherwise (`build_entered`).
const LENT_FOR: std::time::Duration = std::time::Duration::from_secs(60 * 60 * 24 * 365);

/// A character's record with a lead's words in it: the record, the character's own two words
/// (to be put back), and when they were replaced.
struct Lent {
    record: usize,
    identity: u32,
    brawl: u32,
    /// Test 25: the further words lent (`lend_extra` in the ini): each offset with the
    /// character's own word, to be put back.
    extra: Vec<(usize, u32)>,
    when: std::time::Instant,
}

/// Puts back everything `l` lent.
fn give_back_words(l: &Lent) -> bool {
    let mut done = mem::write_u32(l.record + RECORD_IDENTITY, l.identity) && mem::write_u32(l.record + RECORD_BRAWL, l.brawl);
    for (off, v) in &l.extra {
        done &= mem::write_u32(l.record + off, *v);
    }
    done
}

/// Per lead: what that lead has lent to a character's record and not yet taken back.
static LENT: Mutex<[Option<Lent>; 2]> = Mutex::new([None, None]);
/// Set where a body is lent, so the once-a-second give-back skips the lock while nothing is lent.
static ANY_LENT: AtomicBool = AtomicBool::new(false);

/// The lead is about to be built from the character's own model: see above.
fn body_lend(lead: &Lead) {
    let (own, other) = (lead.record.load(Relaxed), lead.other_record.load(Relaxed));
    if own < 0x1_0000 || other < 0x1_0000 || own == other {
        return;
    }
    let Ok(mut lent) = LENT.try_lock() else { return };
    // What this lead lent before goes back first (a load right after a load).
    if let Some(l) = lent[lead.index].take() {
        give_back_words(&l);
    }
    let (Some(own_identity), Some(own_brawl)) = (mem::u32(own + RECORD_IDENTITY), mem::u32(own + RECORD_BRAWL)) else { return };
    // The character's own words: as the other lead kept them, if that lead has lent to the same
    // record and not taken back yet; else as they stand.
    let kept = lent[1 - lead.index].as_ref().filter(|l| l.record == other).map(|l| (l.identity, l.brawl));
    let Some((their_identity, their_brawl)) = kept.or_else(|| Some((mem::u32(other + RECORD_IDENTITY)?, mem::u32(other + RECORD_BRAWL)?))) else { return };
    if own_identity != LEAD_IDENTITY[lead.index] {
        say(format_args!(
            "{}: body: theirs: nothing lent: the lead's record holds {own_identity:08x} at +0x174, not {:08x} (another game build?)",
            lead.name,
            LEAD_IDENTITY[lead.index]
        ));
        return;
    }
    let (brawl, whose) = match settings::moves(lead.index) {
        1 => match Some(LEADS[1 - lead.index].record.load(Relaxed)).filter(|r| *r >= 0x1_0000).and_then(|r| mem::u32(r + RECORD_BRAWL)) {
            Some(b) => (b, "the other lead's"),
            None => (own_brawl, "the lead's own (the other lead's model is not known yet)"),
        },
        2 => (their_brawl, "the character's own"),
        _ => (own_brawl, "the lead's own"),
    };
    // (Test 23 compared the two records word by word here and dropped the result: 168 pairs of reads and
    // as many strings per build, for nothing; removed.)
    let done = mem::write_u32(other + RECORD_IDENTITY, own_identity) && mem::write_u32(other + RECORD_BRAWL, brawl);
    say(format_args!(
        "{}: body: theirs: the character's record gets the lead's identity {own_identity:08x} (was {their_identity:08x}) and the moves {brawl:08x}, {whose} (was {their_brawl:08x}; the lead's own {own_brawl:08x}): {}",
        lead.name,
        if done { "written, kept while the lead is built from that model" } else { "COULD NOT BE WRITTEN" }
    ));
    // TEST 25: the further words the ini names (`lend_extra`), from the lead's record too.
    let other_kept: Vec<(usize, u32)> = lent[1 - lead.index].as_ref().filter(|l| l.record == other).map(|l| l.extra.clone()).unwrap_or_default();
    let mut extra = Vec::new();
    let mut said = Vec::new();
    for off in settings::lend_extra() {
        if off == RECORD_IDENTITY || off == RECORD_BRAWL || off >= 0x2a0 || off % 4 != 0 {
            continue;
        }
        let Some(mine) = mem::u32(own + off) else { continue };
        let theirs = other_kept.iter().find(|e| e.0 == off).map(|e| e.1).or_else(|| mem::u32(other + off));
        let Some(theirs) = theirs else { continue };
        if mem::write_u32(other + off, mine) {
            extra.push((off, theirs));
            said.push(format!("+{off:#x} {theirs:08x}->{mine:08x}"));
        }
    }
    say(format_args!("{}: body: theirs: test 25: {} further words lent: {}", lead.name, said.len(), if said.is_empty() { "none (lend_extra is empty)".to_string() } else { said.join(" ") }));
    ANY_LENT.store(true, Relaxed);
    lent[lead.index] = Some(Lent { record: other, identity: their_identity, brawl: their_brawl, extra, when: std::time::Instant::now() });
}

/// Puts a character's own two words back into its record: for `lead` only, or for both;
/// with `only_due`, only what was lent `LENT_FOR` ago or longer. Touches memory and the log
/// only (it is called from the mod's own thread too, where no game routine may be run).
pub fn body_give_back(lead: Option<usize>, only_due: bool) {
    if !ANY_LENT.load(Relaxed) {
        return;
    }
    let Ok(mut lent) = LENT.try_lock() else { return };
    for (index, slot) in lent.iter_mut().enumerate() {
        if lead.is_some_and(|l| l != index) || !slot.as_ref().is_some_and(|l| !only_due || l.when.elapsed() >= LENT_FOR) {
            continue;
        }
        if let Some(l) = slot.take() {
            let done = give_back_words(&l);
            say(format_args!(
                "{}: body: theirs: the character's own identity {:08x}, moves {:08x} and {} further words are back in its record{}",
                LEADS[index].name,
                l.identity,
                l.brawl,
                l.extra.len(),
                if done { "" } else { " (COULD NOT BE WRITTEN)" }
            ));
        }
    }
    if lent.iter().all(Option::is_none) {
        ANY_LENT.store(false, Relaxed);
    }
}

/// Alpha 2.1: the Moves choice on a lead's OWN body too (Jason fighting like Lucia, and the other
/// way round, with the wardrobe still working). The lead's own record gets the chosen brawling
/// style just before the lead is built; the original is kept and written back when the choice
/// is the lead's own again or the lead is built from a character's model.
static OWN_MOVES: Mutex<[Option<u32>; 2]> = Mutex::new([None, None]);

fn own_moves(lead: &Lead, active: bool) {
    let own = lead.record.load(Relaxed);
    if own < 0x1_0000 {
        return;
    }
    let Ok(mut kept) = OWN_MOVES.try_lock() else { return };
    let original = |i: usize, kept: &[Option<u32>; 2]| -> Option<u32> {
        kept[i].or_else(|| Some(LEADS[i].record.load(Relaxed)).filter(|r| *r >= 0x1_0000).and_then(|r| mem::u32(r + RECORD_BRAWL)))
    };
    let Some(mine) = original(lead.index, &kept) else { return };
    let want = if !active {
        mine
    } else {
        match settings::moves(lead.index) {
            1 => original(1 - lead.index, &kept).unwrap_or(mine),
            2 => Some(lead.other_record.load(Relaxed)).filter(|r| *r >= 0x1_0000 && settings::character(lead.index).key != 0).and_then(|r| mem::u32(r + RECORD_BRAWL)).unwrap_or(mine),
            _ => mine,
        }
    };
    if want == mine {
        if kept[lead.index].take().is_some() {
            mem::write_u32(own + RECORD_BRAWL, mine);
            say(format_args!("{}: moves: their own again", lead.name));
        }
        return;
    }
    kept[lead.index] = Some(mine);
    if mem::write_u32(own + RECORD_BRAWL, want) {
        say(format_args!("{}: moves: {want:08x} on their own body (their own {mine:08x})", lead.name));
    }
}

/// Entry of the routine that builds a ped dressed: `ecx` the model number, `rdx` the appearance.
unsafe extern "win64" fn build_entered(regs: *mut Regs) {
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    if crate::vise_link::save_loading(BASE.load(Relaxed)) {
        return;
    }
    let regs = unsafe { &mut *regs };
    ready_early();
    let number = (regs.rcx as u32 & NO_MODEL) as usize;
    let Some(lead) = LEADS.iter().find(|l| l.known() && l.number.load(Relaxed) == number) else {
        // "Swap places": a ped of the character a lead plays as.
        if let Some(lead) = LEADS.iter().find(|l| l.played() && number != NO_MODEL as usize && l.other_number.load(Relaxed) == number) {
            swap_in(lead, regs, "built", 0);
        }
        return;
    };
    let wearing = lead.wearing();
    // The character's model is put in only while it is loaded: the title would build the ped from
    // a model that is not there and crash on it. Nothing is asked for or waited for here.
    let theirs = wearing && lead.body_theirs() && lead.body_in();
    if !theirs {
        // Built as themselves, or in a look on their own model: nothing of theirs stays lent.
        body_give_back(Some(lead.index), false);
    }
    own_moves(lead, !theirs && !settings::restore());
    if theirs {
        // "Body: theirs": the model's number is the character's, the look the one picked.
        let (other, look) = (lead.other_number.load(Relaxed) as u64, lead.look.load(Relaxed) as u64);
        lead.body_files();
        body_lend(lead);
        wears_said(lead, "body: theirs (experimental): built from the character's own model, in the look picked", regs.rdx, 0, regs.ret);
        regs.rcx = (regs.rcx & !u64::from(NO_MODEL)) | other;
        if look != 0 {
            regs.rdx = look;
        }
        return;
    }
    if let Some(look) = lead.worn(regs.rdx).map(|l| lead.in_time(l)) {
        lead.files_this_session(look);
        wears_said(lead, if wearing { "built in the other look" } else { "built in their own default look" }, regs.rdx, 0, regs.ret);
        regs.rdx = look;
    }
    // Cutscene / build-time eyes (matching `outfit_entered`): swap the vanilla eye item for the private eye child
    // on built lead/clone peds matching the local player's model whenever Lead-scope eye colour is active.
    let lp = local_player();
    let lead_rec = lead.record.load(Relaxed) as u64;
    let eyes = lp >= 0x1_0000
        && lead_rec >= 0x1_0000
        && mem::u64(lp as usize + 0x20) == Some(lead_rec)
        && !crate::eye_colour::is_global_scope()
        && crate::add_items::EYE_ON.load(Relaxed);
    // a ped is not built in a look whose files are not in: its own dress asks again (`outfit_entered`)
    if let Some(look) = face_look(lead, regs.rdx, eyes, None).filter(|&l| is_resident(l as usize)) {
        if EYE_LOOK_SAID.fetch_add(1, Relaxed) < 40 {
            say(format_args!(
                "face: built {} ped in look {:#010x} filed {:#010x} with the right face in it (instead of look {:#010x})",
                lead.name,
                mem::u32(look as usize).unwrap_or(0),
                mem::u32(look as usize + 4).unwrap_or(0),
                mem::u32(regs.rdx as usize).unwrap_or(0),
            ));
        }
        regs.rdx = look;
    }
}

/// Entry of the make-the-player routine (a session starts): the looks' files are asked for anew.
unsafe extern "win64" fn create_entered(_regs: *mut Regs) {
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    if IN_TICK.load(Acquire) {
        return;
    }
    MERGES_SAID.store(0, Relaxed);
    KEPT_OUT_SAID.store(0, Relaxed);
    KEPT_STATE.store(0, Release);
    READY_EARLY_AT.store(0, Relaxed);
    // Release composer states made for the cutscene eye before clearing.
    on_save_load();
    // A body model of the session before goes back when its load begins, not here.
    crate::pack_hold::forget_bodies();
    for lead in &LEADS {
        lead.dress_retry.store(0, Relaxed);
        // Asked for at once, and again when the lead's ped is built (`files_this_session`):
        // the game puts the save's outfit together from what is loaded by then.
        if lead.wearing() {
            ask_files(lead.number.load(Relaxed) as u32, lead.files_look());
            say(format_args!("{} wears: a session starts: the look's files are asked for", lead.name));
        } else if settings::swapped(lead.index) && !settings::restore() && lead.known() && lead.own_look.load(Relaxed) != 0 {
            // A lead who is themselves again after playing as someone else: their own look's
            // files, asked for as early as a worn look's are, so that the game has them when it
            // puts the save's outfit together.
            ask_files(lead.number.load(Relaxed) as u32, lead.own_look.load(Relaxed));
            say(format_args!("{} is themselves again: a session starts: their own look's files are asked for", lead.name));
        }
        lead.loaded.store(false, Relaxed);
        // The base skin's look went with the session before: made again at the first request.
        lead.skin_made.store(false, Relaxed);
        lead.skin_stale.store(true, Relaxed);
        // "Swap places": the lead's own look for the character's model, asked for at once too.
        lead.stand_in_asked.store(false, Relaxed);
        lead.body_asked.store(false, Relaxed);
        lead.body_kept.store(false, Relaxed);
        if lead.body_theirs() {
            lead.body_files();
            lead.body_model();
        }
        if lead.played() {
            lead.stand_in_files();
        }
    }
    if let Ok(mut last) = WEARS_LAST.try_lock() {
        *last = None;
    }
    if let Ok(mut seen) = PIECES_SEEN.try_lock() {
        seen.clear();
    }
    if let Ok(mut said) = GUARDED.try_lock() {
        said.clear();
    }
}

/// Before the game's every-frame removal of peds, on its own thread: acts on a change of a
/// lead's character or look, or of the mod on/off.
unsafe extern "win64" fn tick(_regs: *mut Regs) {
    if UNLOADING.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    tick_now();
}

/// Runs one Protagonist Swap tick on the title's frame thread.
pub(crate) fn tick_now() {
    // without our hooks (another mod swaps, or they were refused) there is nothing to keep up
    if UNLOADING.load(Acquire) || !super::INSTALLED.load(Acquire) {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return;
    }
    let base = BASE.load(Relaxed);
    if base == 0 || crate::vise_link::save_loading(base) {
        return;
    }
    if TICKS.fetch_add(1, Relaxed) == 0 {
        say(format_args!("the every-frame hook runs"));
    }
    if IN_TICK.swap(true, AcqRel) {
        return;
    }
    struct InTickGuard;
    impl Drop for InTickGuard {
        fn drop(&mut self) {
            IN_TICK.store(false, Release);
        }
    }
    let _in_tick = InTickGuard;
    crate::dress_gate::sync_keep_wear_look();
    gate_make_pending();
    gate_repair_tick();
    let in_cutscene = crate::vise_link::cutscene_playing();
    if !in_cutscene {
        handed_tick();
        face_wait_tick();
    }
    for lead in &LEADS {
        let pf_key = PREFETCH_KEY[lead.index].swap(0, Relaxed);
        if pf_key != 0 && !in_cutscene && lead.known() {
            if let Some(other) = lookup(pf_key) {
                let (look, count) = look_of(other.number, 0);
                if count > 0 && !is_resident(look.as_ptr() as usize) {
                    ask_files(lead.number.load(Relaxed) as u32, look.as_ptr() as usize);
                }
            }
        }
        // Retry dressing any look (story look, base skin, or own look) until resident and taken, or up to 300 ticks.
        // Paused during cutscenes so retry budget is preserved and resumes cleanly once the cutscene ends.
        let left = lead.dress_retry.load(Relaxed);
        if left > 0 && !in_cutscene {
            let next = left - 1;
            lead.dress_retry.store(next, Relaxed);
            let own = lead.retry_own.load(Relaxed);
            let (target_look, files_look, what) = if own {
                let o = lead.own_look.load(Relaxed);
                (o, o, "their own default look, again")
            } else {
                (
                    lead.look.load(Relaxed),
                    lead.files_look(),
                    if lead.skin_worn.load(Relaxed) { "the base skin, again" } else { "the other look, again" },
                )
            };
            if target_look == 0 {
                lead.dress_retry.store(0, Relaxed);
            } else {
                let res = is_resident(target_look);
                let first_res = res && !lead.retry_seen_res.swap(true, Relaxed);
                match retry_action(next, res, first_res) {
                    RetryAction::Dress => {
                        if lead.dress_player(target_look, what) {
                            lead.dress_retry.store(0, Relaxed);
                        }
                    }
                    RetryAction::ReAsk => {
                        ask_files(lead.number.load(Relaxed) as u32, files_look);
                    }
                    RetryAction::Wait | RetryAction::Done => {}
                }
            }
        }
        let key = settings::character(lead.index).key;
        // Villain Wear asked for the look again (its Outfits card of the look already set, `redress`)
        if !in_cutscene && REDRESS[lead.index].swap(false, Relaxed) && !settings::restore() && key != 0 && lead.wearing() {
            say(format_args!("{} puts on {} look {} again (Villain Wear)", lead.name, settings::character(lead.index).name, settings::look(lead.index)));
            lead.put_on();
        }
        let now = wanted(lead);
        let before = {
            let Ok(mut seen) = lead.seen.try_lock() else { continue };
            seen.replace(now)
        };
        // What the run started with is no change.
        let Some(before) = before else { continue };
        if before == now {
            continue;
        }
        let who = settings::character(lead.index).name;
        if now.2 {
            if !before.2 {
                say(format_args!("{} is now as the game has them ({})", lead.name, if settings::restore() { "the mod is OFF" } else { "no character chosen" }));
                lead.take_off();
            }
        } else {
            say(format_args!("{} now plays as {who}, look {}", lead.name, now.1));
            if lead.wearing() {
                lead.put_on();
            } else {
                // The character cannot be worn: not left in the one before.
                lead.take_off();
            }
        }
    }
}

/// Places the hooks, all at once with the title's other threads held.
pub fn install(base: usize) -> Result<(), String> {
    if UNLOADING.load(Acquire) {
        return Err("unloading".into());
    }
    BASE.store(base, Relaxed);
    let mut patches: Vec<Patch> = vec![
        hook::hook_entry(base + BUILD_PED, &BUILD_PED_PROLOGUE, build_entered, "build hook")?,
        // The call site is checked against the routine's address, so it is made before the
        // entry above is written (the call's bytes do not change).
        hook::redirect_call(base + WRAPPER_DRESS_SITE, base + APPLY_OUTFIT, dress_called, true, "repeat filter")?,
        hook::hook_entry(base + CREATE_PLAYER, &CREATE_PLAYER_PROLOGUE, create_entered, "session hook")?,
        hook::redirect_call(base + EVERY_FRAME_SITE, base + EVERY_FRAME_TARGET, tick, false, "every-frame hook")?,
    ];
    // The composer's "add a piece" (keeps the game's own additions out of a state fitted to the worn look). Left out if the bytes differ.
    match hook::hook_entry(base + ADD_PIECE, &ADD_PIECE_PROLOGUE, piece_added, "add-a-piece hook") {
        Ok(patch) => patches.push(patch),
        Err(why) => say(format_args!("the hook on add-a-piece was not placed: {why}")),
    }
    // TEST 12: the finish of a state.
    match hook::hook_entry(base + FINISH_STATE, &FINISH_STATE_PROLOGUE, state_finished, "test 12: finish-a-state") {
        Ok(patch) => patches.push(patch),
        Err(why) => say(format_args!("test 12: the hook on finish-a-state was not placed: {why}")),
    }
    // TEST 13: a state put together from a base and item states (same first bytes as the finish).
    match hook::hook_entry(base + MERGE_STATES, &FINISH_STATE_PROLOGUE, states_merged, "test 13: merge-states") {
        Ok(patch) => patches.push(patch),
        Err(why) => say(format_args!("test 13: the hook on merge-states was not placed: {why}")),
    }
    // The dress routine is one other mods hook too: a link of the host's detour chain where it has one. Else a jump at
    // the entry, in front of a detour found there (Modmee's dress gate, VISE-style loaders).
    // It returns al 1 when the dress is queued and 0 when refused (null ped, full queue, no draw proxy...): the hook
    // may refuse the same way (size_guard). Last, as a link is live at once.
    let dress = base + APPLY_OUTFIT;
    let link = match crate::hook::join_chain_refusing(dress, &APPLY_OUTFIT_PROLOGUE, outfit_entered, &DRESS_ORIGINAL) {
        Ok(link) => {
            say(format_args!("dress hook: in the host's detour chain"));
            Some(link)
        }
        Err(alone) => {
            let (patch, chained) = crate::hook::hook_entry_chainable_refusing(dress, &APPLY_OUTFIT_PROLOGUE, outfit_entered, "dress hook")?;
            say(format_args!("dress hook: {} ({alone})", if chained { "another tool's detour was at the entry: chained in front of it" } else { "the entry was the title's own: hooked directly" }));
            patches.push(patch);
            None
        }
    };
    *DRESS_LINK.lock().unwrap_or_else(|e| e.into_inner()) = link;
    if let Err(why) = hook::write_live(&patches) {
        leave_dress_chain();
        return Err(why);
    }
    if UNLOADING.load(Acquire) {
        leave_dress_chain();
        let undo: Vec<Patch> = patches.iter().map(crate::hook::undo).collect();
        let _ = hook::write_live(&undo);
        return Err("unloading".into());
    }
    let count = patches.len() + usize::from(link.is_some());
    if let Ok(mut g) = PATCHES.lock() {
        *g = patches;
    }
    EVERY_FRAME_HOOKED.store(true, Release);
    say(format_args!("{count} hooks placed (dress, build, repeat filter, session, every frame, add-a-piece, finish-a-state, merge-states)"));
    Ok(())
}

fn leave_dress_chain() {
    if let Ok(mut link) = DRESS_LINK.try_lock() {
        if link.is_some_and(crate::hook::leave_chain) {
            *link = None;
        }
    }
}

/// Restores all Protagonist Swap hooks and waits briefly for any in-flight hook callback to exit before unload.
pub fn unload() {
    UNLOADING.store(true, Release);
    EVERY_FRAME_HOOKED.store(false, Release);
    leave_dress_chain();
    let undo: Vec<Patch> = PATCHES
        .try_lock()
        .map(|p| p.iter().map(crate::hook::undo).collect())
        .unwrap_or_default();
    if !undo.is_empty() && hook::write_live(&undo).is_ok() {
        if let Ok(mut p) = PATCHES.try_lock() {
            p.clear();
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
    while BUSY.load(Acquire) != 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Whether the bytes at every hook's place are as this game build has them (the runtime may
/// still be setting the code up right after the image appears).
pub fn code_ready(base: usize) -> bool {
    let check = |rva: usize, bytes: &[u8]| {
        let mut b = vec![0u8; bytes.len()];
        mem::bytes(base + rva, &mut b) && b == bytes
    };
    let call = |site: usize, target: usize| {
        let mut b = [0u8; 5];
        mem::bytes(base + site, &mut b) && hook::is_call_to(&b, base + site, base + target)
    };
    // the dress routine may already carry another tool's detour (the hook chains in front of it)
    let dress_ok = {
        let mut b = [0u8; APPLY_OUTFIT_PROLOGUE.len()];
        mem::bytes(base + APPLY_OUTFIT, &mut b) && hook::call_site_ok(&b, &APPLY_OUTFIT_PROLOGUE)
    };
    dress_ok
        && check(BUILD_PED, &BUILD_PED_PROLOGUE)
        && check(CREATE_PLAYER, &CREATE_PLAYER_PROLOGUE)
        && call(WRAPPER_DRESS_SITE, APPLY_OUTFIT)
        && call(EVERY_FRAME_SITE, EVERY_FRAME_TARGET)
}

/// Villain Wear: per lead, the items of the owner's saved outfit over the worn look (set from appearance.rs).
pub static OWNERS_OUTFIT: std::sync::Mutex<[Vec<u32>; 2]> = std::sync::Mutex::new([Vec::new(), Vec::new()]);

/// The game's outfit `pieces` is the owner's saved outfit: nine in ten of its items are in it.
fn owners_outfit(lead: usize, pieces: &[(u32, u32)]) -> bool {
    let Ok(o) = OWNERS_OUTFIT.try_lock() else { return false };
    let Some(mine) = o.get(lead).filter(|m| !m.is_empty()) else { return false };
    let held = mine.iter().filter(|i| pieces.iter().any(|p| p.0 == **i)).count();
    held * 10 >= mine.len() * 9
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn done_when_no_ticks_left() {
        assert_eq!(retry_action(0, false, false), RetryAction::Done);
        assert_eq!(retry_action(0, true, false), RetryAction::Done);
        assert_eq!(retry_action(0, true, true), RetryAction::Done);
    }

    #[test]
    fn resident_dresses_immediately_on_first_resident_tick_then_every_5() {
        assert_eq!(retry_action(298, true, true), RetryAction::Dress);
        assert_eq!(retry_action(297, true, false), RetryAction::Wait);
        for left in [DRESS_RETRY_TICKS - 1, 5, 10, 15, 60, 295, DRESS_RETRY_TICKS] {
            assert_eq!(retry_action(left, true, false), RetryAction::Dress, "left={left}");
        }
        for left in [1, 2, 4, 6, 9, 11, 298] {
            assert_eq!(retry_action(left, true, false), RetryAction::Wait, "left={left}");
        }
    }

    #[test]
    fn non_resident_reasks_every_30_and_dresses_every_10_otherwise_waits() {
        for left in [30, 60, 90, 120, 180, 240, 300] {
            assert_eq!(retry_action(left, false, false), RetryAction::ReAsk);
        }
        for left in [10, 20, 40, 50, 70, 110, 290] {
            assert_eq!(retry_action(left, false, false), RetryAction::Dress);
        }
        for left in [1, 2, 9, 11, 59, 61, 299] {
            assert_eq!(retry_action(left, false, false), RetryAction::Wait);
        }
    }

    #[test]
    fn pieces_seen_only_caches_non_empty_results() {
        assert!(!should_cache_pieces(&None));
        assert!(!should_cache_pieces(&Some(Vec::new())));
        assert!(should_cache_pieces(&Some(vec![(0x9342_c964, 0x44e2_1c90)])));
    }

    #[test]
    fn clear_eye_look_misses_drops_zero_state_entries_only() {
        {
            let mut made = EYE_LOOKS.lock().unwrap_or_else(|e| e.into_inner());
            made.clear();
            made.push(((1, 10), 0, 0));
            made.push(((2, 20), 42, 0x1000));
            made.push(((3, 30), 0, 0x2000));
        }
        clear_eye_look_misses();
        let mut made = EYE_LOOKS.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(*made, vec![((2, 20), 42, 0x1000)]);
        made.clear();
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    #[test]
    fn add_on_looks_are_left_to_the_title() {
        let mut look = [0u8; 12];
        look[8] = 0x31;
        assert!(gate_addon(&look));
        look[8] = 0x30;
        assert!(!gate_addon(&look));
        look[8] = 0x03;
        assert!(!gate_addon(&look));
    }

    #[test]
    fn a_look_the_title_would_refuse_never_takes_the_place_of_its_outfit() {
        for own_dress in [false, true] {
            assert_eq!(hand_over(true, own_dress), HandOver::Now);
            assert_ne!(hand_over(false, own_dress), HandOver::Now);
        }
        // it goes on once its files are in, and that dress starts no other
        assert_eq!(hand_over(false, false), HandOver::Later);
        assert_eq!(hand_over(false, true), HandOver::Never);
    }

    #[test]
    fn fit_needs_the_mask_and_the_same_token() {
        assert!(fit_verdict(true, 7, Some(7)));
        assert!(!fit_verdict(false, 7, Some(7)));
        assert!(!fit_verdict(true, 7, Some(8)));
        assert!(!fit_verdict(true, 7, None));
    }

    #[test]
    fn normalize_face_eyes_restores_missing_eye_even_for_partner_ped() {
        const LUCIA_EYE: u32 = 0x9b09_8d4e;
        const SYN_EYE: u32 = crate::add_items_logic::EYE_FIRST;
        const VAR: u32 = crate::add_items_logic::DEFAULT_VAR;
        let whole: Vec<(u32, u32)> = (1..=16).map(|i| (i, VAR)).collect();
        let is_eye = |id: u32| id == LUCIA_EYE || id == SYN_EYE;
        let swap = |id: u32| (id == LUCIA_EYE).then_some(SYN_EYE);
        let parent = |id: u32| (id == SYN_EYE).then_some(LUCIA_EYE);

        // Partner ped (eyes=false, eye_on=false): restores stock eye 0x9b098d4e instead of empty sockets.
        let (pieces, restored) = normalize_face_eyes(&whole, false, false, LUCIA_EYE, &is_eye, &swap, &parent);
        assert_eq!(restored, Some(LUCIA_EYE));
        assert!(pieces.contains(&(LUCIA_EYE, VAR)));

        // Played ped with Lead eye colour active (eyes=true, eye_on=true): restores synthetic eye child.
        let (pieces, restored) = normalize_face_eyes(&whole, true, true, LUCIA_EYE, &is_eye, &swap, &parent);
        assert_eq!(restored, Some(SYN_EYE));
        assert!(pieces.contains(&(SYN_EYE, VAR)));

        // Partner ped carrying lingering synthetic eye child swaps back to stock parent.
        let mut with_syn = whole.clone();
        with_syn.push((SYN_EYE, VAR));
        let (pieces, restored) = normalize_face_eyes(&with_syn, false, false, LUCIA_EYE, &is_eye, &swap, &parent);
        assert_eq!(restored, None);
        assert!(pieces.contains(&(LUCIA_EYE, VAR)) && !pieces.iter().any(|p| p.0 == SYN_EYE));
    }
}
