//! The title's rain that never falls, build 1.0.2.1 only: **off unless `LARP_RAIN_FIX=1`**
//! (ported from Clancy 2.0, `bf3d968e`; no menu row here).
//!
//! The title's weather types are records of 0x38 bytes (loaded by
//! +0x236f3f0): the name's hash, eight timecycle modifiers (the first the
//! atmosphere's, one of the others the precipitation's), a pointer to the
//! type's data (its rain at +0x18) and one to its kind's hash. The first 17
//! are the base types; the rest are the season cycles' own versions of them.
//! Most of the cycles' wet types (rain, showers, storms) point at data
//! whose rain is 0, and some name a clear or high pressure atmosphere: the
//! clouds or the sound of rain come and nothing falls, or a sunny sky stays
//! over it.
//!
//! Right after the title's weather update, on its thread, this looks at the
//! records being blended just then (the one before, the next, and the one a
//! timed transition heads for) and, outside missions and cutscenes:
//!
//! - a wet type whose data does not rain gets the data of the base type that
//!   rains for its kind ([`rainy_base_for`]); one whose data rains keeps it;
//! - its atmosphere modifier is the base type's, so the sky goes with it;
//! - the rain at the camera ([`RAIN_FX`], below 0 while the title samples it
//!   itself) is the blend's, as the title blends any value of the types
//!   (+0x5384ee0), and at least the strength the type's precipitation
//!   modifier names.
//!
//! What was there is remembered and goes back when the type leaves the
//! blend, or a mission or a cutscene starts. Only
//! values this wrote are taken back; one the title wrote since stays. Types
//! that are not wet, the base types, and a rain something else has set are
//! left alone. Nothing here is in a save: the records are the title's loaded
//! data.
//!
//! No kernel call is made per update. The pointers are bounded by the
//! title's own arrays (types, their data, the kinds), whose memory is looked
//! at once each time one of them moves or grows ([`Tables::checked`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

/// The title's weather update (`void()`): push rsi ; sub rsp, 0x50.
const WEATHER_UPDATE: usize = 0x237_0f50;
const WEATHER_UPDATE_PROLOGUE: [u8; 5] = [0x56, 0x48, 0x83, 0xec, 0x50];
/// A timed transition's type and the forced type, -1 none.
const OVER_TYPE: usize = 0xab4_61b0;
const FORCED_TYPE: usize = 0xab4_61cc;
const ON_MISSION: usize = 0x9e4_0e38;
/// The atmospheres missions and cutscenes put on: a pointer to their table,
/// whose word at +4 is how many are on; null before the first.
const ATMOSPHERES: usize = 0x856_e340;
const ATMOSPHERES_ON: usize = 4;

/// An instruction of the title that uses one of the addresses above: where
/// it is, its length, where its displacement is, the bytes before it, the
/// address it must reach, and what it is.
type Use = (usize, usize, usize, &'static [u8], usize, &'static str);
type Bytes = (usize, &'static [u8], &'static str);

const SHARED_USES: [Use; 4] = [
    (0x3e9_5de0, 6, 2, &[0x38, 0x0d], ON_MISSION, "the mission native's test"),
    (0x3e9_5de8, 6, 2, &[0x88, 0x0d], ON_MISSION, "the mission native's write"),
    (0x334_5fc5, 7, 3, &[0x48, 0x8b, 0x05], ATMOSPHERES, "an atmosphere lookup's table read"),
    (0x334_7025, 11, 3, &[0x48, 0xc7, 0x05], ATMOSPHERES, "the atmospheres' end's write"),
];
const SHARED_BYTES: [Bytes; 2] = [
    (WEATHER_UPDATE, &WEATHER_UPDATE_PROLOGUE, "the weather update"),
    // mov dword [rsi+4], 0, at the end of the atmospheres.
    (0x334_7004, &[0xc7, 0x46, 0x04, 0, 0, 0, 0], "the atmospheres' count"),
];

/// The weather types: their count, their array.
const TYPE_COUNT: usize = 0xab4_5e80;
const TYPES: usize = 0xab4_5eb8;
/// The types' data (0x170 bytes each): the count, the array.
const DATA_COUNT: usize = 0xab4_5e84;
const DATA: usize = 0xab4_5e98;
/// The kinds (0x28 bytes each, the name's hash first): the count, the array.
const KIND_COUNT: usize = 0xab4_5e88;
const KINDS: usize = 0xab4_5ea8;
/// The types being blended, and how far on the next one is (0 to 1).
const PREV_TYPE: usize = 0xab4_6190;
const NEXT_TYPE: usize = 0xab4_6194;
const BLEND: usize = 0xab4_6198;
/// How far on a timed transition is (0 to 1); its type is
/// [`OVER_TYPE`], -1 none.
const OVER_PART: usize = 0xab4_61bc;
/// A type the title's update puts in place of both blended ones, -1 none.
const HELD_TYPE: usize = 0xab4_6418;
/// The rain at the camera, below 0 while the title samples it itself, and
/// where the title keeps it while it holds the rain back (+0x336e6d0), to
/// put it back after (+0x336e760).
const RAIN_FX: usize = 0x9e6_ffd0;
const RAIN_FX_KEPT: usize = 0x9e6_ffe0;

const TYPE_BYTES: usize = 0x38;
const TYPE_ATMOSPHERE: usize = 0x04;
const TYPE_MODIFIERS: usize = 8;
const TYPE_DATA: usize = 0x28;
const TYPE_KIND: usize = 0x30;
const DATA_BYTES: usize = 0x170;
const DATA_RAIN: usize = 0x18;
const KIND_BYTES: usize = 0x28;
/// The base types; the cycles' own come after.
const BASE_TYPES: usize = 17;
/// The most types, and the most data records and kinds, the title's arrays
/// are taken to have.
const MOST_TYPES: usize = 512;
const MOST_DATA: usize = 2048;

/// The base types that rain for the kinds of [`rainy_base`].
const RAINY_BASES: [usize; 5] = [7, 8, 10, 11, 12];

/// Where the title uses the addresses above, checked before the hook is
/// placed.
const USES: [Use; 21] = [
    (0x236_f405, 7, 3, &[0x48, 0x8b, 0x3d], TYPES, "the type loader's array read"),
    (0x236_f41a, 6, 2, &[0x8b, 0x05], TYPE_COUNT, "the type loader's count read"),
    (0x236_fef0, 6, 2, &[0x8b, 0x15], DATA_COUNT, "the data lookup's count read"),
    (0x236_fefb, 7, 3, &[0x48, 0x8b, 0x05], DATA, "the data lookup's array read"),
    (0x236_ff20, 6, 2, &[0x8b, 0x15], KIND_COUNT, "the kind lookup's count read"),
    (0x236_ff2b, 7, 3, &[0x48, 0x8b, 0x05], KINDS, "the kind lookup's array read"),
    (0x1f6_cfa4, 6, 2, &[0x8b, 0x0d], PREV_TYPE, "a blend's read of the type before"),
    (0x1f6_cfc4, 6, 2, &[0x8b, 0x0d], NEXT_TYPE, "a blend's read of the next type"),
    (0x1f6_cfd8, 6, 2, &[0x8b, 0x0d], OVER_TYPE, "a blend's read of the timed type"),
    (0x538_4ee4, 9, 5, &[0xc4, 0xe2, 0x71, 0x99, 0x05], BLEND, "the blend's read of its part"),
    (0x538_4eed, 7, 2, &[0x83, 0x3d], OVER_TYPE, "the blend's test of a timed type"),
    (0x538_4efe, 9, 5, &[0xc4, 0xe2, 0x71, 0xb9, 0x05], OVER_PART, "the blend's read of the timed part"),
    (0x237_1079, 6, 2, &[0x8b, 0x05], HELD_TYPE, "the update's held type read"),
    (0x237_1083, 6, 2, &[0x89, 0x05], NEXT_TYPE, "the update's held type as the next"),
    (0x237_1089, 6, 2, &[0x89, 0x05], PREV_TYPE, "the update's held type as the one before"),
    (0xe5_f923, 8, 4, &[0xc5, 0x78, 0x28, 0x0d], RAIN_FX, "the rain particles' read of the rain"),
    (0x336_e6e0, 8, 4, &[0xc5, 0xfb, 0x10, 0x05], RAIN_FX, "the held back rain's read"),
    (0x336_e6fa, 8, 4, &[0xc5, 0xfb, 0x11, 0x05], RAIN_FX_KEPT, "the held back rain's keeping"),
    (0x336_e760, 8, 4, &[0xc5, 0xfb, 0x10, 0x05], RAIN_FX_KEPT, "the held back rain's return"),
    (0x336_e771, 8, 4, &[0xc5, 0xfb, 0x11, 0x05], RAIN_FX, "the held back rain put back"),
    (0x237_0f9b, 7, 2, &[0x83, 0x3d], FORCED_TYPE, "the update's forced type test"),
];

/// Instructions whose bytes hold the records' sizes and fields.
const FIELDS: [(usize, &[u8], &str); 8] = [
    (0x236_f426, &[0x48, 0x6b, 0xd8, 0x38], "a type's size"),
    (0x236_f446, &[0x89, 0x54, 0x01, 0x04], "a type's atmosphere"),
    (0x236_f50e, &[0x4b, 0x89, 0x44, 0x3e, 0x28], "a type's data"),
    (0x236_f51b, &[0x4b, 0x89, 0x44, 0x3e, 0x30], "a type's kind"),
    (0x236_ff06, &[0x48, 0x05, 0x70, 0x01, 0x00, 0x00], "a data record's size"),
    (0x236_ff36, &[0x48, 0x83, 0xc0, 0x28], "a kind's size"),
    (0x245_ef4f, &[0x48, 0x8b, 0x44, 0x08, 0x28], "a type's data read"),
    (0x245_ef66, &[0xc5, 0xfa, 0x10, 0x40, 0x18], "a data record's rain"),
];

static STATE: Mutex<State> = Mutex::new(State::new());

/// Every address used, checked against the instructions of the title that
/// use it, and the code against its bytes.
///
/// # Safety
/// `size` bytes are mapped and readable at `base`.
unsafe fn checks(base: usize, size: usize, uses: &[Use], code: &[Bytes]) -> Result<(), String> {
    let bytes = |at: usize, len: usize| -> Option<&[u8]> {
        // SAFETY: inside the mapped image (checked against its size).
        (at.checked_add(len)? <= size).then(|| unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) })
    };
    for &(at, len, disp, op, want, what) in uses {
        let got = bytes(at, len).filter(|b| b.starts_with(op)).map(|b| {
            let d = i32::from_le_bytes([b[disp], b[disp + 1], b[disp + 2], b[disp + 3]]);
            (at as i64 + len as i64 + i64::from(d)) as usize
        });
        if got != Some(want) || want >= size {
            return Err(format!("{what} at title+{at:#x} does not reach title+{want:#x} ({got:x?})"));
        }
    }
    for &(at, expected, what) in code {
        if bytes(at, expected.len()) != Some(expected) {
            return Err(format!("{what} at title+{at:#x} is not as expected"));
        }
    }
    Ok(())
}

/// Whether a mission is on, or an atmosphere a mission or a cutscene put on:
/// the weather is theirs then. `known` keeps the atmospheres' table once it
/// was found readable (looked at through the kernel when it is another one
/// only); one that is not readable counts as theirs.
///
/// # Safety
/// The shared checks passed for the image at `base`; called on the thread
/// of the title's weather update.
unsafe fn mission(base: usize, known: &mut usize) -> bool {
    // SAFETY: checked globals of the image.
    let (on, table) = unsafe {
        (
            std::ptr::read_volatile((base + ON_MISSION) as *const u8) != 0,
            std::ptr::read_volatile((base + ATMOSPHERES) as *const usize),
        )
    };
    if on {
        return true;
    }
    if table == 0 {
        return false;
    }
    if table != *known {
        if !table.is_multiple_of(8) || !copy(table, &mut [0u8; 8]) {
            return true;
        }
        *known = table;
    }
    // SAFETY: the title's table, found readable; the title makes it once and
    // ends it with its session, when no weather is updated.
    unsafe { std::ptr::read_volatile((table + ATMOSPHERES_ON) as *const u32) != 0 }
}

/// Copies `out.len()` bytes at `addr` of our own process, through the
/// kernel: false, with no fault, where they are not all readable.
#[cfg(windows)]
fn copy(addr: usize, out: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if addr == 0 || out.is_empty() || addr.checked_add(out.len()).is_none() {
        return false;
    }
    let mut done = 0;
    // SAFETY: the destination is `out`; the kernel checks the source.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), addr as _, out.as_mut_ptr().cast(), out.len(), &mut done) };
    ok != 0 && done == out.len()
}

#[cfg(not(windows))]
fn copy(_addr: usize, _out: &mut [u8]) -> bool {
    false
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The weather update, and then the fix.
extern "system" fn hook_weather_update() {
    let original = ORIGINAL.load(Relaxed);
    // SAFETY: the trampoline `detour` stored before the hook could be reached.
    let original = unsafe { std::mem::transmute::<usize, extern "system" fn()>(original) };
    original();
    // SAFETY: the hook is only placed with the checks passed; the title's weather thread,
    // right after its update.
    unsafe { updated(BASE.load(Relaxed)) };
}

/// Places the hook when `LARP_RAIN_FIX=1`, on the retail build whose instructions are the ones
/// read. Call before the title runs.
pub(crate) fn install(blake3_hex: &str, base: usize, size: usize) {
    if !std::env::var("LARP_RAIN_FIX").is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true")) {
        return;
    }
    if blake3_hex != crate::hooks::RETAIL_BUILD {
        tracing::info!("rain fix: not for this game build (1.0.2.1 only), nothing placed");
        return;
    }
    // SAFETY: the mapped image of `size` bytes.
    let checked = unsafe {
        checks(base, size, &SHARED_USES, &SHARED_BYTES).and_then(|()| checks(base, size, &USES, &FIELDS))
    };
    BASE.store(base, Relaxed);
    let placed = checked.and_then(|()| {
        // SAFETY: a function start whose 5 bytes are whole, position independent instructions
        // (compared above); the hook has its signature; no title thread runs yet.
        unsafe {
            larp_loader::detour(base + WEATHER_UPDATE, &WEATHER_UPDATE_PROLOGUE, &[], hook_weather_update as *const () as usize, &ORIGINAL)
        }
        .map_err(|e| format!("the weather update not hooked: {e}"))
    });
    match placed {
        Ok(()) => tracing::info!("rain fix: wet weathers whose data has no rain get it, with their sky, outside missions (LARP_RAIN_FIX)"),
        Err(e) => tracing::warn!("rain fix: nothing placed: {e}"),
    }
}

/// The base type that rains for a wet kind (its name's hash), if it is one.
fn rainy_base(kind: u32) -> Option<usize> {
    Some(match kind {
        0x54a6_9840 => 8,  // rain: rain
        0x7d71_0bf6 => 10, // heavyrain: thunderstorm
        0xe726_79d5 => 12, // shower: shower
        0x031e_5073 => 12, // showers: shower
        0xe7cb_5783 => 10, // heavyshower: thunderstorm
        0x995c_7f44 => 7,  // drizzle: drizzle
        0x7c1c_4a13 => 10, // thunderstorm: thunderstorm
        0x6515_d1fa => 11, // tropicalstorm: hurricane
        0x320d_0951 => 11, // hurricane: hurricane
        0xb677_829f => 8,  // thunder: rain (the title's own thunder is dry)
        0x606d_fa69 => 10, // thunderlightning: thunderstorm
        _ => return None,
    })
}

/// What a precipitation modifier brings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Falls {
    Nothing,
    Drizzle,
    Rain,
    HeavyRain,
}

/// The precipitation modifiers by their names' hashes
/// (`w_mod_precip_<percent>_<what>`): what falls, and how much of it.
const PRECIPITATION: [(u32, Falls, f32); 16] = [
    (0x03ab_85b6, Falls::Nothing, 0.0), // w_mod_precip_0
    (0xccf4_59bc, Falls::Drizzle, 0.2),
    (0x342d_c4b6, Falls::Drizzle, 0.4),
    (0x2c20_7b4e, Falls::Drizzle, 0.6),
    (0xce5f_f86f, Falls::Drizzle, 0.8),
    (0x2add_2736, Falls::Drizzle, 1.0),
    (0x2f81_3006, Falls::Rain, 0.2),
    (0xdab7_c79c, Falls::Rain, 0.4),
    (0x7534_96ae, Falls::Rain, 0.6),
    (0x341e_67d4, Falls::Rain, 0.8),
    (0x2045_4440, Falls::Rain, 1.0),
    (0xf959_e7d1, Falls::HeavyRain, 0.2),
    (0xe45b_8e26, Falls::HeavyRain, 0.4),
    (0xf10e_1333, Falls::HeavyRain, 0.6),
    (0x2574_1297, Falls::HeavyRain, 0.8),
    (0x60ce_51bb, Falls::HeavyRain, 1.0),
];

fn precipitation(modifier: u32) -> Option<(Falls, f32)> {
    PRECIPITATION.iter().find(|p| p.0 == modifier).map(|p| (p.1, p.2))
}

/// The base type that rains for a wet type: by its kind, and for a shower
/// by its precipitation modifier too, so what is seen goes with the sound
/// (which follows the modifier): rain of 60% or more is the rain, of 40%
/// the drizzle; heavy rain is the rain, from 60% the thunderstorm.
fn rainy_base_for(kind: u32, modifier: Option<u32>) -> Option<usize> {
    let base = rainy_base(kind)?;
    if base != 12 {
        return Some(base);
    }
    Some(match modifier.and_then(precipitation) {
        Some((Falls::HeavyRain, s)) if s >= 0.6 => 10,
        Some((Falls::HeavyRain, _)) => 8,
        Some((Falls::Rain, s)) if s >= 0.6 => 8,
        Some((Falls::Rain, s)) if s >= 0.4 => 7,
        _ => base,
    })
}

/// A part of a blend as it is used: 0 to 1, 0 for what is no number.
fn part(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
}

/// The types the title blends just now.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Blend {
    prev: i32,
    next: i32,
    part: f32,
    /// The type of a timed transition, -1 none, and how far on it is.
    over: i32,
    over_part: f32,
}

impl Blend {
    /// Only this type.
    const fn only(index: i32) -> Self {
        Self { prev: index, next: -1, part: 0.0, over: -1, over_part: 0.0 }
    }

    /// The blend of the three types' values, as the title's +0x5384ee0.
    fn of(&self, prev: f32, next: f32, over: f32) -> f32 {
        let between = if self.next < 0 { prev } else { prev + (next - prev) * part(self.part) };
        if self.over < 0 { between } else { between + (over - between) * part(self.over_part) }
    }
}

/// The title's arrays: where they are and how many each has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tables {
    types: usize,
    count: usize,
    data: usize,
    data_count: usize,
    kinds: usize,
    kind_count: usize,
}

/// A type's record as changed, and as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Change {
    index: usize,
    kind: u32,
    data: usize,
    our_data: usize,
    atmosphere: u32,
    our_atmosphere: u32,
}

/// Of the types of a blend, at most three.
type Changes = [Option<Change>; 3];

struct Plan {
    changes: Changes,
    /// The rain at the camera, if the wet types have a part in it by now.
    rain: Option<f32>,
}

/// What a type of the blend rains, and what is changed in its record.
struct Sample {
    rain: f32,
    wet: bool,
    change: Option<Change>,
}

/// Whether `len` bytes at `at` can be read, one byte a page, without a
/// fault (through the kernel: once per table, not per update).
fn readable(at: usize, len: usize) -> bool {
    let Some(end) = at.checked_add(len) else { return false };
    let mut byte = [0u8; 1];
    let mut page = at;
    while page < end {
        if !copy(page, &mut byte) {
            return false;
        }
        page = (page & !0xfff) + 0x1000;
    }
    copy(end - 1, &mut byte)
}

impl Tables {
    /// These arrays, if their numbers can be the title's; their memory is
    /// looked at where they are not the ones `known` from before.
    fn checked(self, known: Option<Tables>) -> Option<Self> {
        if known == Some(self) {
            return Some(self);
        }
        let fits = self.count > BASE_TYPES
            && self.count <= MOST_TYPES
            && (1..=MOST_DATA).contains(&self.data_count)
            && (1..=MOST_DATA).contains(&self.kind_count)
            && [self.types, self.data, self.kinds].iter().all(|at| *at >= 0x1_0000 && at.is_multiple_of(8));
        (fits
            && readable(self.types, self.count * TYPE_BYTES)
            && readable(self.data, self.data_count * DATA_BYTES)
            && readable(self.kinds, self.kind_count * KIND_BYTES))
        .then_some(self)
    }

    fn record(&self, index: usize) -> Option<usize> {
        (index < self.count).then(|| self.types + index * TYPE_BYTES)
    }

    /// A word of a type's record, `field` a multiple of 4 inside it.
    fn word(&self, index: usize, field: usize) -> Option<&AtomicU32> {
        let record = self.record(index)?;
        // SAFETY: an aligned word of a record inside the title's array
        // (`checked`), which the title keeps while its weather update and
        // what follows it on this thread run; never kept past an update.
        Some(unsafe { AtomicU32::from_ptr((record + field) as *mut u32) })
    }

    fn data_slot(&self, index: usize) -> Option<&AtomicUsize> {
        let record = self.record(index)?;
        // SAFETY: as `word`; the field is on 8 bytes.
        Some(unsafe { AtomicUsize::from_ptr((record + TYPE_DATA) as *mut usize) })
    }

    fn data(&self, index: usize) -> Option<usize> {
        Some(self.data_slot(index)?.load(Relaxed))
    }

    fn atmosphere(&self, index: usize) -> Option<u32> {
        Some(self.word(index, TYPE_ATMOSPHERE)?.load(Relaxed))
    }

    /// The hash of the type's kind: a base type with none is its own.
    fn kind(&self, index: usize) -> Option<u32> {
        let record = self.record(index)?;
        // SAFETY: as `data_slot`.
        let kind = unsafe { ((record + TYPE_KIND) as *const usize).read_volatile() };
        if kind == 0 {
            return if index < BASE_TYPES { Some(self.word(index, 0)?.load(Relaxed)) } else { Some(0) };
        }
        let from = kind.checked_sub(self.kinds)?;
        if !from.is_multiple_of(KIND_BYTES) || from / KIND_BYTES >= self.kind_count {
            return None;
        }
        // SAFETY: a kind of the title's array (`checked`).
        Some(unsafe { (kind as *const u32).read_volatile() })
    }

    /// How much the data at `data` rains, if it is one of the title's.
    fn rain(&self, data: usize) -> Option<f32> {
        let from = data.checked_sub(self.data)?;
        if !from.is_multiple_of(DATA_BYTES) || from / DATA_BYTES >= self.data_count {
            return None;
        }
        // SAFETY: a data record of the title's array (`checked`).
        let rain = f32::from_bits(unsafe { ((data + DATA_RAIN) as *const u32).read_volatile() });
        rain.is_finite().then(|| rain.max(0.0))
    }

    /// The type's precipitation modifier: one of the modifiers after the
    /// atmosphere's.
    fn modifier(&self, index: usize) -> Option<u32> {
        (1..TYPE_MODIFIERS)
            .filter_map(|i| Some(self.word(index, TYPE_ATMOSPHERE + i * 4)?.load(Relaxed)))
            .find(|&m| precipitation(m).is_some())
    }

    /// What the type at `index` rains and what is to be changed, `old` being
    /// what is changed already. `None` where the record is not one to touch.
    fn sample(&self, index: usize, old: &Changes) -> Option<Sample> {
        let now = self.data(index)?;
        let kind = self.kind(index)?;
        let rain = self.rain(now)?;
        let modifier = self.modifier(index);
        let base = match rainy_base_for(kind, modifier) {
            Some(base) if index >= BASE_TYPES => base,
            _ => return Some(Sample { rain, wet: false, change: None }),
        };
        // The title can put just the data back in the middle of a blend: the
        // atmosphere it had is still the one remembered.
        let ours = old.iter().flatten().find(|c| {
            c.index == index
                && c.kind == kind
                && (c.our_data == now || (c.data == now && self.atmosphere(index) == Some(c.our_atmosphere)))
        });
        let data = ours.map_or(now, |c| c.data);
        let own_rain = self.rain(data)?;
        let (our_data, rain) = if own_rain > 0.0 {
            (data, own_rain)
        } else {
            let base_data = self.data(base)?;
            (base_data, self.rain(base_data)?)
        };
        // The modifier's strength never makes it rain less.
        let rain = modifier.and_then(precipitation).map_or(rain, |(_, strength)| rain.max(strength));
        if rain <= 0.0 {
            return None;
        }
        let atmosphere = match ours {
            Some(c) => c.atmosphere,
            None => self.atmosphere(index)?,
        };
        let our_atmosphere = self.atmosphere(base)?;
        let change = (our_data != data || our_atmosphere != atmosphere).then_some(Change {
            index,
            kind,
            data,
            our_data,
            atmosphere,
            our_atmosphere,
        });
        Some(Sample { rain, wet: true, change })
    }

    /// What `blend` asks for. `None`: nothing of it is to be changed.
    fn plan(&self, blend: Blend, old: &Changes) -> Option<Plan> {
        let types =
            [Some(blend.prev), (blend.next != -1).then_some(blend.next), (blend.over != -1).then_some(blend.over)];
        let mut rains = [0.0f32; 3];
        let mut changes: Changes = [None; 3];
        let mut wet = false;
        for i in 0..types.len() {
            let Some(index) = types[i] else { continue };
            // The same type twice in a blend is changed once.
            if let Some(same) = types[..i].iter().position(|t| *t == Some(index)) {
                rains[i] = rains[same];
                continue;
            }
            let sample = self.sample(usize::try_from(index).ok()?, old)?;
            rains[i] = sample.rain;
            changes[i] = sample.change;
            wet |= sample.wet;
        }
        if !wet {
            return None;
        }
        // The base types are what they are taken for, before anything new is
        // changed by them.
        if changes != *old && changes.iter().any(Option::is_some) {
            for base in RAINY_BASES {
                if self.rain(self.data(base)?)? <= 0.0 {
                    return None;
                }
            }
        }
        let rain = blend.of(rains[0], rains[1], rains[2]).min(1.0);
        Some(Plan { changes, rain: (rain > 0.0).then_some(rain) })
    }

    /// Puts back what `change` changed, where the record still is the one it
    /// was changed in and still holds our values.
    fn restore(&self, change: Change) {
        if self.kind(change.index) != Some(change.kind) {
            return;
        }
        let (Some(slot), Some(atmosphere)) = (self.data_slot(change.index), self.word(change.index, TYPE_ATMOSPHERE))
        else {
            return;
        };
        let data = slot.load(Relaxed);
        if data == change.our_data && data != change.data && self.rain(change.data).is_some() {
            let _ = slot.compare_exchange(change.our_data, change.data, Relaxed, Relaxed);
        }
        // Also where the title put the data back itself, but not in a record
        // that holds something else by now.
        if data == change.our_data || data == change.data {
            let _ = atmosphere.compare_exchange(change.our_atmosphere, change.atmosphere, Relaxed, Relaxed);
        }
    }

    /// Writes `change`; false, and nothing written, where the record holds
    /// neither what it had nor what we put there.
    fn apply(&self, change: Change) -> bool {
        let (Some(slot), Some(atmosphere)) = (self.data_slot(change.index), self.word(change.index, TYPE_ATMOSPHERE))
        else {
            return false;
        };
        let (data, sky) = (slot.load(Relaxed), atmosphere.load(Relaxed));
        if (data != change.data && data != change.our_data) || (sky != change.atmosphere && sky != change.our_atmosphere)
        {
            return false;
        }
        if data != change.our_data && slot.compare_exchange(data, change.our_data, Relaxed, Relaxed).is_err() {
            return false;
        }
        if sky != change.our_atmosphere
            && atmosphere.compare_exchange(sky, change.our_atmosphere, Relaxed, Relaxed).is_err()
        {
            let _ = slot.compare_exchange(change.our_data, data, Relaxed, Relaxed);
            return false;
        }
        true
    }
}

struct State {
    tables: Option<Tables>,
    changes: Changes,
    /// The rain at the camera as it was and as we wrote it, as bits.
    rain: Option<(u32, u32)>,
    /// The missions' atmosphere manager, once it was found readable.
    manager: usize,
    /// It was said that a wet weather rains.
    said: bool,
    lines: u32,
}

impl State {
    const fn new() -> Self {
        Self { tables: None, changes: [None; 3], rain: None, manager: 0, said: false, lines: 0 }
    }

    /// Whether something of the title's is changed.
    #[cfg_attr(not(test), allow(dead_code))]
    fn changed(&self) -> bool {
        self.rain.is_some() || self.changes.iter().any(Option::is_some)
    }

    /// What the title has done with the rain we wrote: gone where it wrote
    /// another; and where it only holds the rain back for now, what it puts
    /// back after is what was there before ours (ours, put back with nobody
    /// to take it away, would rain for good).
    fn settle_rain(&mut self, rain: &AtomicU32, kept: &AtomicU32) {
        if let Some((before, ours)) = self.rain
            && rain.load(Relaxed) != ours
        {
            let _ = kept.compare_exchange(ours, before, Relaxed, Relaxed);
            self.rain = None;
        }
    }

    fn release_rain(&mut self, rain: &AtomicU32) {
        if let Some((before, ours)) = self.rain.take() {
            let _ = rain.compare_exchange(ours, before, Relaxed, Relaxed);
        }
    }

    /// One update of the title's: `blend` what is blended, `None` where the
    /// rain is not ours to change (off, a mission, a cutscene).
    fn update(&mut self, tables: Option<Tables>, blend: Option<Blend>, rain: &AtomicU32, kept: &AtomicU32) {
        self.settle_rain(rain, kept);
        let Some(tables) = tables else {
            // Between two tables, or not readable for a moment: the records
            // changed stay remembered, to be put back when they are there.
            self.release_rain(rain);
            return;
        };
        if self.tables.is_some_and(|t| (t.types, t.data) != (tables.types, tables.data)) {
            // Loaded anew: the records changed are gone.
            self.changes = [None; 3];
        }
        self.tables = Some(tables);
        // Records past the count for now (the array being filled): kept, and
        // the rest is put back until they are there again.
        let mut hidden: Changes = [None; 3];
        for (slot, change) in hidden.iter_mut().zip(self.changes) {
            *slot = change.filter(|c| c.index >= tables.count);
        }
        if hidden.iter().any(Option::is_some) {
            for change in self.changes.into_iter().flatten() {
                tables.restore(change);
            }
            self.changes = hidden;
            self.release_rain(rain);
            return;
        }
        let plan = blend.and_then(|b| tables.plan(b, &self.changes));
        let wanted = plan.as_ref().map_or([None; 3], |p| p.changes);
        for change in self.changes.into_iter().flatten() {
            if !wanted.contains(&Some(change)) {
                tables.restore(change);
            }
        }
        if wanted.into_iter().flatten().any(|change| !tables.apply(change)) {
            // The title wrote something of its own there: all of ours goes.
            for change in wanted.into_iter().flatten() {
                tables.restore(change);
            }
            self.changes = [None; 3];
            self.release_rain(rain);
            return;
        }
        self.changes = wanted;
        let Some(amount) = plan.and_then(|p| p.rain) else {
            self.release_rain(rain);
            return;
        };
        let now = rain.load(Relaxed);
        let before = match self.rain {
            Some((before, _)) => before,
            None => {
                // Only from the title's own "sample it": below 0.
                let value = f32::from_bits(now);
                if !(value.is_finite() && value < 0.0) {
                    return;
                }
                now
            }
        };
        let ours = amount.to_bits();
        if now == ours || rain.compare_exchange(now, ours, Relaxed, Relaxed).is_ok() {
            self.rain = Some((before, ours));
        }
    }

    /// A line where the rain begins and where it is given back, the first 40
    /// of a run (a few an hour come).
    /// `why` where the rain is not ours: off, or a mission's.
    fn say(&mut self, blend: Option<Blend>, why: &str) {
        let rains = self.rain.is_some();
        if rains == self.said {
            return;
        }
        self.said = rains;
        if self.lines >= 40 {
            return;
        }
        self.lines += 1;
        match (blend, self.rain) {
            (Some(b), Some((_, ours))) => {
                let records = self.changes.iter().flatten().count();
                let rain = f32::from_bits(ours);
                tracing::info!(prev = b.prev, next = b.next, over = b.over, records, rain, "rain fix: a wet weather rains");
            }
            _ => tracing::info!(why, "rain fix: the rain is the title's own again"),
        }
    }
}

/// A global of the title's image.
///
/// # Safety
/// The checks passed for the image at `base`; `rva` is one of the checked
/// globals.
unsafe fn at<T: Copy>(base: usize, rva: usize) -> T {
    // SAFETY: the caller's promise.
    unsafe { std::ptr::read_volatile((base + rva) as *const T) }
}

/// # Safety
/// As [`at`].
unsafe fn tables_now(base: usize) -> Tables {
    // SAFETY: the caller's promise.
    unsafe {
        Tables {
            types: at(base, TYPES),
            count: at::<u32>(base, TYPE_COUNT) as usize,
            data: at(base, DATA),
            data_count: at::<u32>(base, DATA_COUNT) as usize,
            kinds: at(base, KINDS),
            kind_count: at::<u32>(base, KIND_COUNT) as usize,
        }
    }
}

/// What the title blends just now: a held or a forced type in place of the
/// two of its schedule, and a timed transition over either.
///
/// # Safety
/// As [`at`].
unsafe fn blend_now(base: usize) -> Blend {
    // SAFETY: the caller's promise.
    unsafe {
        let held = at::<i32>(base, HELD_TYPE);
        let one = if held >= 0 { held } else { at::<i32>(base, FORCED_TYPE) };
        let blend = if one >= 0 {
            Blend::only(one)
        } else {
            Blend { next: at(base, NEXT_TYPE), part: at(base, BLEND), ..Blend::only(at(base, PREV_TYPE)) }
        };
        Blend { over: at(base, OVER_TYPE), over_part: at(base, OVER_PART), ..blend }
    }
}

/// The title's weather update has just run.
///
/// # Safety
/// The checks passed for the image at `base` and the hook is placed; called
/// on the thread of the title's weather update, right after it.
unsafe fn updated(base: usize) {
    // One thread runs the update; a second would find it taken.
    let Ok(mut state) = STATE.try_lock() else { return };
    let state = &mut *state;
    // SAFETY: the caller's promise; the rain's two words are the image's.
    unsafe {
        let tables = tables_now(base).checked(state.tables);
        let busy = mission(base, &mut state.manager);
        let blend = (!busy).then(|| blend_now(base));
        let rain = AtomicU32::from_ptr((base + RAIN_FX) as *mut u32);
        let kept = AtomicU32::from_ptr((base + RAIN_FX_KEPT) as *mut u32);
        state.update(tables, blend, rain, kept);
        state.say(blend, if busy { "a mission or a cutscene" } else { "dry" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAIN: u32 = 0x54a6_9840;
    const SHOWER: u32 = 0xe726_79d5;
    const SUNNY: u32 = 0x614a_1f91;
    /// `w_mod_atmos_hipr`: a clear, high pressure sky.
    const CLEAR_SKY: u32 = 0x11b4_94d3;
    const SAMPLED: u32 = (-1.0f32).to_bits();
    const TYPES_MADE: usize = 20;
    /// The data records made: what the base types rain by, a dry one, and
    /// two of the tests' own.
    const WET_DATA: usize = 0;
    const DRY_DATA: usize = 1;
    const OTHER_DATA: usize = 2;

    /// The title's arrays, in memory of the test's: 17 base types, of which
    /// the rainy ones have data that rains 0.75, then three of a cycle's
    /// (17 and 18 of kind 0, dry; 19 sunny).
    struct World {
        types: Vec<AtomicUsize>,
        data: Vec<AtomicUsize>,
        kinds: Vec<AtomicUsize>,
        rain: AtomicU32,
        kept: AtomicU32,
    }

    impl World {
        fn new(kind: u32) -> Self {
            let zeros = |bytes: usize| (0..bytes / 8).map(|_| AtomicUsize::new(0)).collect::<Vec<_>>();
            let w = Self {
                types: zeros(TYPES_MADE * TYPE_BYTES),
                data: zeros(3 * DATA_BYTES),
                kinds: zeros(2 * KIND_BYTES),
                rain: AtomicU32::new(SAMPLED),
                kept: AtomicU32::new(SAMPLED),
            };
            w.set_rain(WET_DATA, 0.75);
            w.kinds[0].store(kind as usize, Relaxed);
            w.kinds[KIND_BYTES / 8].store(SUNNY as usize, Relaxed);
            w.load();
            w
        }

        /// The types as the title loads them.
        fn load(&self) {
            for i in 0..TYPES_MADE {
                let wet = RAINY_BASES.contains(&i);
                self.set_data(i, if wet { WET_DATA } else { DRY_DATA });
                let kind = match i {
                    17 | 18 => self.kinds.as_ptr() as usize,
                    19 => self.kinds.as_ptr() as usize + KIND_BYTES,
                    _ => 0,
                };
                self.types[(i * TYPE_BYTES + TYPE_KIND) / 8].store(kind, Relaxed);
            }
        }

        fn tables(&self) -> Tables {
            Tables {
                types: self.types.as_ptr() as usize,
                count: TYPES_MADE,
                data: self.data.as_ptr() as usize,
                data_count: 3,
                kinds: self.kinds.as_ptr() as usize,
                kind_count: 2,
            }
        }

        fn data_at(&self, record: usize) -> usize {
            self.data.as_ptr() as usize + record * DATA_BYTES
        }

        fn set_data(&self, index: usize, record: usize) {
            self.types[(index * TYPE_BYTES + TYPE_DATA) / 8].store(self.data_at(record), Relaxed);
        }

        fn set_rain(&self, record: usize, rain: f32) {
            self.data[(record * DATA_BYTES + DATA_RAIN) / 8].store(rain.to_bits() as usize, Relaxed);
        }

        fn set_word(&self, index: usize, field: usize, value: u32) {
            self.tables().word(index, field).unwrap().store(value, Relaxed);
        }

        fn update(&self, s: &mut State, blend: Option<Blend>) {
            s.update(Some(self.tables()), blend, &self.rain, &self.kept);
        }

        fn sky(&self, index: usize) -> u32 {
            self.tables().atmosphere(index).unwrap()
        }

        fn has(&self, index: usize, record: usize) -> bool {
            self.tables().data(index) == Some(self.data_at(record))
        }

        fn rain(&self) -> f32 {
            f32::from_bits(self.rain.load(Relaxed))
        }

        /// Nothing of ours is left in the title's.
        fn as_loaded(&self) -> bool {
            [17, 18, 19].iter().all(|&i| self.has(i, DRY_DATA)) && self.rain() == -1.0
        }
    }

    const WET: Blend = Blend::only(17);
    const DRY: Blend = Blend::only(0);

    #[test]
    fn every_wet_kind_has_a_base_type_that_rains() {
        for kind in [
            RAIN, 0x7d71_0bf6, SHOWER, 0x031e_5073, 0xe7cb_5783, 0x995c_7f44, 0x7c1c_4a13, 0x6515_d1fa, 0x320d_0951,
            0xb677_829f, 0x606d_fa69,
        ] {
            assert!(rainy_base(kind).is_some_and(|b| RAINY_BASES.contains(&b)), "{kind:#x}");
        }
        assert_eq!(rainy_base(SUNNY), None);
        assert_eq!(rainy_base(0), None);
    }

    #[test]
    fn a_shower_rains_as_its_precipitation_modifier_says() {
        for (modifier, base) in [
            (Some(0x2045_4440), 8),  // rain 100%
            (Some(0x7534_96ae), 8),  // rain 60%
            (Some(0xdab7_c79c), 7),  // rain 40%
            (Some(0x2f81_3006), 12), // rain 20%
            (Some(0x60ce_51bb), 10), // heavy rain 100%
            (Some(0xf10e_1333), 10), // heavy rain 60%
            (Some(0xf959_e7d1), 8),  // heavy rain 20%
            (Some(0x2add_2736), 12), // drizzle 100%
            (None, 12),
        ] {
            assert_eq!(rainy_base_for(SHOWER, modifier), Some(base), "{modifier:x?}");
        }
        // Any other kind keeps its base type.
        assert_eq!(rainy_base_for(0x995c_7f44, Some(0x60ce_51bb)), Some(7));
    }

    #[test]
    fn the_modifiers_are_their_names_hashes() {
        let hash = |name: &str| {
            let mut h = 0u32;
            for b in name.bytes() {
                h = h.wrapping_add(u32::from(b));
                h = h.wrapping_add(h << 10);
                h ^= h >> 6;
            }
            h = h.wrapping_add(h << 3);
            h ^= h >> 11;
            h.wrapping_add(h << 15)
        };
        assert_eq!(hash("w_mod_precip_0"), PRECIPITATION[0].0);
        for (modifier, falls, strength) in &PRECIPITATION[1..] {
            let what = match falls {
                Falls::Drizzle => "drizzle",
                Falls::Rain => "rain",
                Falls::HeavyRain => "heavyrain",
                Falls::Nothing => unreachable!(),
            };
            let name = format!("w_mod_precip_{}_{what}", (strength * 100.0).round());
            assert_eq!(hash(&name), *modifier, "{name}");
        }
        assert_eq!(hash("w_mod_atmos_hipr"), CLEAR_SKY);
        for (name, kind) in [("rain", RAIN), ("shower", SHOWER), ("thunder", 0xb677_829f), ("sunny", SUNNY)] {
            assert_eq!(hash(name), kind, "{name}");
        }
    }

    #[test]
    fn the_blend_is_the_titles() {
        let b = Blend { next: 1, part: 0.25, ..DRY };
        assert_eq!(b.of(0.0, 0.8, 9.0), 0.2);
        assert_eq!(Blend { part: 7.0, ..b }.of(0.0, 0.8, 9.0), 0.8);
        assert_eq!(Blend { part: f32::NAN, ..b }.of(0.5, 0.8, 9.0), 0.5);
        // No next type: the one before, whatever the part.
        assert_eq!(Blend { part: 1.0, ..DRY }.of(0.5, 0.8, 9.0), 0.5);
        // A timed transition goes over both.
        assert_eq!(Blend { over: 2, over_part: 0.5, ..b }.of(0.0, 0.8, 1.0), 0.6);
    }

    #[test]
    fn a_dry_wet_type_rains_and_all_goes_back_when_it_leaves_or_the_fix_does() {
        for stop in [Some(DRY), None] {
            let w = World::new(RAIN);
            w.set_word(17, TYPE_ATMOSPHERE, CLEAR_SKY);
            let mut s = State::new();
            w.update(&mut s, Some(WET));
            assert!(w.has(17, WET_DATA) && s.changed());
            assert_eq!((w.sky(17), w.rain()), (0, 0.75));
            // The same again changes nothing.
            w.update(&mut s, Some(WET));
            assert_eq!((w.sky(17), w.rain()), (0, 0.75));
            w.update(&mut s, stop);
            assert!(w.as_loaded() && !s.changed());
            assert_eq!(w.sky(17), CLEAR_SKY);
        }
    }

    #[test]
    fn the_rain_comes_and_goes_with_the_blend() {
        let w = World::new(RAIN);
        let mut s = State::new();
        // Dry to wet: the record is changed before it has a part, and the
        // rain at the camera is the title's until it has.
        w.update(&mut s, Some(Blend { next: 17, ..DRY }));
        assert!(w.has(17, WET_DATA));
        assert_eq!(w.rain(), -1.0);
        w.update(&mut s, Some(Blend { next: 17, part: 0.5, ..DRY }));
        assert_eq!(w.rain(), 0.375);
        // Wet to another wet: both, as much as either.
        w.update(&mut s, Some(Blend { next: 18, part: 0.5, ..WET }));
        assert!(w.has(17, WET_DATA) && w.has(18, WET_DATA));
        assert_eq!(w.rain(), 0.75);
        // Wet to dry.
        w.update(&mut s, Some(Blend { next: 19, part: 0.8, ..Blend::only(18) }));
        assert!(w.has(17, DRY_DATA) && w.has(18, WET_DATA));
        assert!((w.rain() - 0.15).abs() < 1e-6);
        w.update(&mut s, Some(Blend::only(19)));
        assert!(w.as_loaded() && !s.changed());
    }

    #[test]
    fn a_timed_transition_to_a_wet_type_rains_as_it_goes() {
        let w = World::new(RAIN);
        let mut s = State::new();
        w.update(&mut s, Some(Blend { next: 19, part: 0.5, over: 17, over_part: 0.0, ..DRY }));
        assert!(w.has(17, WET_DATA));
        assert_eq!(w.rain(), -1.0);
        w.update(&mut s, Some(Blend { next: 19, part: 0.5, over: 17, over_part: 0.5, ..DRY }));
        assert_eq!(w.rain(), 0.375);
        // Done: the same type is the title's one, with no jump.
        w.update(&mut s, Some(Blend { over: 17, over_part: 1.0, ..WET }));
        assert_eq!(w.rain(), 0.75);
        w.update(&mut s, Some(DRY));
        assert!(w.as_loaded());
    }

    #[test]
    fn a_mission_takes_its_weather_as_the_title_has_it() {
        let w = World::new(RAIN);
        w.set_word(17, TYPE_ATMOSPHERE, CLEAR_SKY);
        let mut s = State::new();
        w.update(&mut s, Some(WET));
        // `updated` passes no blend in a mission or a cutscene.
        w.update(&mut s, None);
        assert!(w.as_loaded() && !s.changed());
        assert_eq!(w.sky(17), CLEAR_SKY);
        // The mission sets the rain itself; ours stays out of it after too.
        w.rain.store(0.3f32.to_bits(), Relaxed);
        w.update(&mut s, None);
        w.update(&mut s, Some(WET));
        assert_eq!(w.rain(), 0.3);
        // Let go of by it: ours again.
        w.rain.store(SAMPLED, Relaxed);
        w.update(&mut s, Some(WET));
        assert_eq!(w.rain(), 0.75);
    }

    #[test]
    fn a_rain_that_is_not_the_titles_sampled_one_is_left_alone() {
        let w = World::new(RAIN);
        let mut s = State::new();
        for other in [0.25f32, 0.0, f32::INFINITY, f32::NAN] {
            w.rain.store(other.to_bits(), Relaxed);
            w.update(&mut s, Some(WET));
            assert_eq!(w.rain.load(Relaxed), other.to_bits());
            w.update(&mut s, None);
            assert_eq!(w.rain.load(Relaxed), other.to_bits());
        }
    }

    #[test]
    fn a_rain_the_title_holds_back_is_put_back_as_its_own() {
        // +0x336e6d0 keeps the rain and writes 0; +0x336e760 puts it back.
        let w = World::new(RAIN);
        let mut s = State::new();
        w.update(&mut s, Some(WET));
        w.kept.store(w.rain.load(Relaxed), Relaxed);
        w.rain.store(0, Relaxed);
        w.update(&mut s, Some(WET));
        assert_eq!(w.rain(), 0.0, "held back: no rain");
        assert_eq!(w.kept.load(Relaxed), SAMPLED, "ours would have come back for good");
        w.rain.store(w.kept.load(Relaxed), Relaxed);
        w.update(&mut s, Some(WET));
        assert_eq!(w.rain(), 0.75);
        // The same with the weather gone dry, or the fix turned off, meanwhile.
        for stop in [Some(DRY), None] {
            w.update(&mut s, Some(WET));
            w.kept.store(w.rain.load(Relaxed), Relaxed);
            w.rain.store(0, Relaxed);
            w.update(&mut s, stop);
            assert!(!s.changed());
            w.rain.store(w.kept.load(Relaxed), Relaxed);
            w.update(&mut s, stop);
            assert!(w.as_loaded());
        }
    }

    #[test]
    fn data_put_back_by_the_title_alone_keeps_the_rainy_sky_and_the_first_one_remembered() {
        let w = World::new(RAIN);
        w.set_word(17, TYPE_ATMOSPHERE, CLEAR_SKY);
        let mut s = State::new();
        w.update(&mut s, Some(WET));
        w.set_data(17, DRY_DATA);
        w.update(&mut s, Some(WET));
        assert!(w.has(17, WET_DATA));
        assert_eq!((w.sky(17), w.rain()), (0, 0.75));
        w.update(&mut s, Some(DRY));
        assert!(w.as_loaded());
        assert_eq!(w.sky(17), CLEAR_SKY);
        // The same, and the fix off at once: only the sky is left to put back.
        w.update(&mut s, Some(WET));
        w.set_data(17, DRY_DATA);
        w.update(&mut s, None);
        assert!(w.as_loaded());
        assert_eq!(w.sky(17), CLEAR_SKY);
    }

    #[test]
    fn what_the_title_wrote_since_stays() {
        let w = World::new(RAIN);
        w.set_word(17, TYPE_ATMOSPHERE, CLEAR_SKY);
        let mut s = State::new();
        // Its own sky back: ours again. Another sky: ours goes.
        w.update(&mut s, Some(WET));
        w.set_word(17, TYPE_ATMOSPHERE, CLEAR_SKY);
        w.update(&mut s, Some(WET));
        assert_eq!(w.sky(17), 0);
        w.set_word(17, TYPE_ATMOSPHERE, 0x1234_5678);
        w.update(&mut s, Some(WET));
        assert_eq!(w.sky(17), 0x1234_5678);
        assert!(w.as_loaded());
        // Other data in the record: neither of its two fields is touched.
        w.set_word(17, TYPE_ATMOSPHERE, CLEAR_SKY);
        w.update(&mut s, Some(WET));
        w.set_data(17, OTHER_DATA);
        w.update(&mut s, None);
        assert!(w.has(17, OTHER_DATA));
        assert_eq!((w.sky(17), w.rain()), (0, -1.0));
    }

    #[test]
    fn a_type_that_rains_keeps_its_data_and_only_loses_a_sunny_sky() {
        let w = World::new(RAIN);
        w.set_rain(OTHER_DATA, 0.4);
        w.set_data(17, OTHER_DATA);
        w.set_word(17, TYPE_ATMOSPHERE, CLEAR_SKY);
        let mut s = State::new();
        w.update(&mut s, Some(WET));
        assert!(w.has(17, OTHER_DATA));
        assert_eq!((w.sky(17), w.rain()), (0, 0.4));
        w.update(&mut s, Some(DRY));
        assert!(w.has(17, OTHER_DATA));
        assert_eq!((w.sky(17), w.rain()), (CLEAR_SKY, -1.0));
    }

    #[test]
    fn the_modifier_makes_it_rain_more_never_less() {
        let w = World::new(SHOWER);
        let mut s = State::new();
        // Rain of 100% where the base type's data rains 0.75.
        w.set_word(17, TYPE_ATMOSPHERE + 8, 0x2045_4440);
        w.update(&mut s, Some(WET));
        assert_eq!(w.rain(), 1.0);
        w.set_word(17, TYPE_ATMOSPHERE + 8, 0x2f81_3006);
        w.update(&mut s, Some(WET));
        assert_eq!(w.rain(), 0.75);
        // In the atmosphere's place it is no precipitation modifier.
        w.set_word(18, TYPE_ATMOSPHERE, 0x2045_4440);
        assert_eq!(w.tables().modifier(18), None);
    }

    #[test]
    fn dry_types_and_the_base_types_are_the_titles() {
        let w = World::new(RAIN);
        let mut s = State::new();
        for index in [8, 10, 19, 0] {
            w.update(&mut s, Some(Blend::only(index)));
            assert!(!s.changed() && w.as_loaded(), "{index}");
        }
    }

    #[test]
    fn a_blend_or_a_record_that_is_not_one_leaves_nothing_changed() {
        let w = World::new(RAIN);
        let mut s = State::new();
        for blend in [
            Blend { next: TYPES_MADE as i32, part: 0.5, ..WET },
            Blend { next: -7, part: 0.5, ..WET },
            Blend { over: 4096, over_part: 0.5, ..WET },
            Blend::only(-1),
            Blend::only(i32::MAX),
        ] {
            w.update(&mut s, Some(WET));
            assert!(s.changed());
            w.update(&mut s, Some(blend));
            assert!(!s.changed() && w.as_loaded(), "{blend:?}");
        }
        // Data off the title's array, or between two of its records.
        for data in [0, w.data_at(3), w.data_at(1) + 8] {
            w.types[(18 * TYPE_BYTES + TYPE_DATA) / 8].store(data, Relaxed);
            w.update(&mut s, Some(Blend { next: 18, part: 0.5, ..WET }));
            assert!(!s.changed() && w.has(17, DRY_DATA));
        }
        w.load();
        // A kind off its array.
        w.types[(17 * TYPE_BYTES + TYPE_KIND) / 8].store(w.kinds.as_ptr() as usize + 4, Relaxed);
        w.update(&mut s, Some(WET));
        assert!(!s.changed());
        w.load();
        // A base type that does not rain: not the types this was written for.
        w.set_data(11, DRY_DATA);
        w.update(&mut s, Some(WET));
        assert!(!s.changed() && w.as_loaded());
        // Rain that is no number.
        w.load();
        w.set_rain(WET_DATA, f32::NAN);
        w.update(&mut s, Some(WET));
        assert!(!s.changed() && w.as_loaded());
    }

    #[test]
    fn a_table_loaded_anew_is_changed_anew_and_the_old_one_left() {
        let (a, b) = (World::new(RAIN), World::new(RAIN));
        let mut s = State::new();
        a.update(&mut s, Some(WET));
        // The same place filled again by the title (a save loaded).
        a.load();
        a.update(&mut s, Some(WET));
        assert!(a.has(17, WET_DATA));
        // Another place: nothing is written to the old one any more.
        s.update(Some(b.tables()), Some(WET), &a.rain, &a.kept);
        assert!(b.has(17, WET_DATA) && a.has(17, WET_DATA));
        s.update(Some(b.tables()), None, &a.rain, &a.kept);
        assert!(b.has(17, DRY_DATA) && a.has(17, WET_DATA));
        assert_eq!(a.rain(), -1.0);
    }

    #[test]
    fn a_table_gone_or_cut_short_for_a_moment_is_put_back_after() {
        let w = World::new(RAIN);
        let mut s = State::new();
        w.update(&mut s, Some(WET));
        s.update(None, Some(WET), &w.rain, &w.kept);
        assert_eq!(w.rain(), -1.0);
        assert!(s.changed(), "the record is still ours to put back");
        w.update(&mut s, None);
        assert!(w.as_loaded() && !s.changed());

        w.update(&mut s, Some(Blend { next: 18, part: 0.5, ..WET }));
        s.update(Some(Tables { count: 18, ..w.tables() }), Some(WET), &w.rain, &w.kept);
        assert!(w.has(17, DRY_DATA) && w.has(18, WET_DATA));
        assert_eq!(w.rain(), -1.0);
        w.update(&mut s, None);
        assert!(w.as_loaded() && !s.changed());
    }

    #[test]
    fn the_arrays_are_checked_once_for_as_long_as_they_stay() {
        let w = World::new(RAIN);
        let t = w.tables();
        assert_eq!(t.checked(None), Some(t));
        // Known: not looked at again (these are no addresses).
        let known = Tables { types: 0x10, ..t };
        assert_eq!(known.checked(Some(known)), Some(known));
        assert_eq!(known.checked(Some(t)), None);
        for bad in [
            Tables { count: BASE_TYPES, ..t },
            Tables { count: MOST_TYPES + 1, ..t },
            Tables { data_count: 0, ..t },
            Tables { data_count: usize::from(u16::MAX), ..t },
            Tables { kind_count: 0, ..t },
            Tables { types: t.types + 4, ..t },
            Tables { data: 0, ..t },
            Tables { kinds: usize::MAX - 7, ..t },
        ] {
            assert_eq!(bad.checked(None), None, "{bad:x?}");
        }
    }

    #[test]
    fn every_address_is_reached_by_a_checked_use() {
        let mut sites: Vec<usize> = USES.iter().map(|u| u.0).chain(FIELDS.iter().map(|f| f.0)).collect();
        for &(at, len, disp, op, want, what) in &USES {
            assert!(disp >= op.len() && disp + 4 <= len && at != 0 && want != 0, "{what}");
        }
        sites.sort_unstable();
        sites.dedup();
        assert_eq!(sites.len(), USES.len() + FIELDS.len(), "two uses at one place");
        for global in [
            TYPE_COUNT, TYPES, DATA_COUNT, DATA, KIND_COUNT, KINDS, PREV_TYPE, NEXT_TYPE, BLEND, OVER_PART, HELD_TYPE,
            RAIN_FX, RAIN_FX_KEPT, OVER_TYPE, FORCED_TYPE,
        ] {
            assert!(USES.iter().any(|u| u.4 == global), "title+{global:#x} is used unchecked");
        }
        // The sizes and fields are the bytes'.
        for (at, size) in [
            (0x236_f426, TYPE_BYTES),
            (0x236_f446, TYPE_ATMOSPHERE),
            (0x236_f50e, TYPE_DATA),
            (0x236_f51b, TYPE_KIND),
            (0x236_ff36, KIND_BYTES),
            (0x245_ef4f, TYPE_DATA),
            (0x245_ef66, DATA_RAIN),
        ] {
            let field = FIELDS.iter().find(|f| f.0 == at).unwrap();
            assert_eq!(usize::from(*field.1.last().unwrap()), size, "{}", field.2);
        }
        assert_eq!(FIELDS[4].1[2..], (DATA_BYTES as u32).to_le_bytes());
    }
}
