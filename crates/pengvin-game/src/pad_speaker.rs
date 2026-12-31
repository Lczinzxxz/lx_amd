use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

const MAKER_CALL: usize = 0x1d2_dd9d;
const PAD_HAPTICS_MAKER: usize = 0x5cb_2fd0;
const ROUTE_LOOKUP: usize = 0x4de_7250;
const ROUTE_CALLS: [usize; 2] = [0x4de_66e9, 0x4de_6ab3];
const VOICE_MIX_CALL: usize = 0x4de_67fd;
const VOICE_MIX: usize = 0x4de_6a20;
const ADD_SEND: usize = 0x4de_7060;
const VOICE_ROUTE_LOAD: usize = 0x4de_6766;
const VOICE_ROUTE: usize = 0x52e;
const MAKE_GROUP: usize = 0x180_e380;
const GROUP_INDEX: usize = 0x4ee_f150;
const ADD_GROUP: usize = 0x58f_baa0;
const SCANNER_VOICE_CALL: usize = 0xb9_a41c;
const SCANNER_POSITIONAL_VOICE_CALL: usize = 0xb9_a36c;
const MAKE_VOICE: usize = 0x4a_75b0;
const MANAGER: usize = 0xa92_4088;
const PAD_ID: usize = 0xaa3_6942;
const GROUPS: usize = 0x18;
const GROUP_SIZE: usize = 0x820;
const SPEAKER_ROUTE: i32 = 6;
const FALLBACK_ROUTE: i32 = 2;
/// The voices go to the pad and stay in the main output too. Windows: whether the pad's speaker is heard there is not
/// known, and players lost the sound of the phone with it.
const IN_BOTH: bool = cfg!(windows);

type Maker = extern "win64" fn();
type MakeGroup = extern "win64" fn(usize, *const u8, i32, u8, u8, i32) -> usize;
type GroupIndex = extern "win64" fn(usize, usize) -> u32;
type AddGroup = extern "win64" fn(usize, usize) -> u64;
type MakeVoice = extern "win64" fn(usize, usize, usize, usize) -> usize;
type RouteLookup = extern "win64" fn(usize, i32, u8) -> i32;
type VoiceMix = extern "win64" fn(usize, usize, usize, usize, usize, i32, f32, f32, f32, usize);
type AddSend = extern "win64" fn(i32, f32, *const f32, usize);

static BASE: AtomicUsize = AtomicUsize::new(0);
static INDEX: AtomicU32 = AtomicU32::new(u32::MAX);
static GROUP: AtomicUsize = AtomicUsize::new(0);

extern "win64" fn scanner_voice(
    engine: usize,
    sound: usize,
    handle: usize,
    settings: usize,
) -> usize {
    if active_index().is_some() && settings != 0 {
        // SAFETY: the verified call passes the title's initialized settings;
        // the corresponding PS5 field is the byte at +0x394.
        unsafe { std::ptr::write((settings + 0x394) as *mut u8, 6) };
    }
    // SAFETY: the title's voice maker, whose call `install` redirected here once `BASE` was set.
    let make_voice: MakeVoice = unsafe { at(MAKE_VOICE) };
    make_voice(engine, sound, handle, settings)
}

extern "win64" fn scanner_positional_voice(
    engine: usize,
    sound: usize,
    handle: usize,
    settings: usize,
) -> usize {
    if active_index().is_some() && settings != 0 {
        // SAFETY: this call passes the same initialized voice-settings type.
        unsafe { std::ptr::write((settings + 0x394) as *mut u8, 6) };
    }
    // SAFETY: the title's voice maker, whose call `install` redirected here once `BASE` was set.
    let make_voice: MakeVoice = unsafe { at(MAKE_VOICE) };
    make_voice(engine, sound, handle, settings)
}

fn active_index() -> Option<i32> {
    if !crate::haptics::voices_on_pad() {
        return None;
    }
    let index = INDEX.load(Ordering::Acquire);
    (index != u32::MAX).then_some(index as i32)
}

fn voice_route(route: i32, source: i32, output_active: bool) -> i32 {
    match (route, source, output_active) {
        (FALLBACK_ROUTE, SPEAKER_ROUTE, true) => SPEAKER_ROUTE,
        (SPEAKER_ROUTE, _, false) => FALLBACK_ROUTE,
        _ => route,
    }
}

/// The route by which the main output is mixed for a voice that takes `route`.
fn main_route(route: i32) -> i32 {
    if IN_BOTH && route == SPEAKER_ROUTE { FALLBACK_ROUTE } else { route }
}

extern "win64" fn voice_mix(
    engine: usize,
    voice: usize,
    matrix: usize,
    other: usize,
    params: usize,
    route: i32,
    gain: f32,
    haptic_gain: f32,
    factor: f32,
    sends: usize,
) {
    let index = active_index();
    let source = if route == FALLBACK_ROUTE && index.is_some() {
        // SAFETY: the verified caller read the same byte from this voice before calling.
        i32::from(unsafe { std::ptr::read_volatile((voice + VOICE_ROUTE) as *const i8) })
    } else {
        route
    };
    let on_pad = voice_route(route, source, index.is_some());
    let route = main_route(on_pad);
    // SAFETY: the title's voice mix, whose call `install` redirected here once `BASE` was set.
    let voice_mix: VoiceMix = unsafe { at(VOICE_MIX) };
    voice_mix(
        engine,
        voice,
        matrix,
        other,
        params,
        route,
        gain,
        haptic_gain,
        factor,
        sends,
    );
    let Some(index) = index else { return };
    if on_pad != SPEAKER_ROUTE || sends == 0 {
        return;
    }
    // The title's send builder uses two fixed arrays of 15 entries, with
    // counts at +4 and +0x54. Only append when both have room.
    // SAFETY: `sends` is the non-null send builder the title just gave its own voice mix, on its
    // thread; `ADD_SEND` is the title's function that appends to it, called only with room left.
    unsafe {
        let count = std::ptr::read_unaligned((sends + 4) as *const u32);
        let matrices = std::ptr::read_unaligned((sends + 0x54) as *const u32);
        if count >= 15 || matrices >= 15 {
            return;
        }
        let mut mono = [0.0f32; 16];
        mono[0] = 2.0;
        at::<AddSend>(ADD_SEND)(index, gain, mono.as_ptr(), sends);
    }
}

/// # Safety
/// `T` is the function pointer type of the title function at `offset`, and the image is
/// installed at `BASE`.
unsafe fn at<T: Copy>(offset: usize) -> T {
    const { assert!(size_of::<T>() == size_of::<usize>()) };
    let addr = BASE.load(Ordering::Relaxed) + offset;
    // SAFETY: per the caller, `T` is a function pointer, the size of `addr` (asserted above).
    unsafe { std::mem::transmute_copy(&addr) }
}

pub(crate) fn group() -> Option<usize> {
    active_index()?;
    match GROUP.load(Ordering::Relaxed) {
        0 => None,
        g => Some(g),
    }
}

extern "win64" fn makers() {
    INDEX.store(u32::MAX, Ordering::Release);
    GROUP.store(0, Ordering::Release);
    // SAFETY: the title's `PadHaptics` maker, whose call `install` redirected here once `BASE`
    // was set.
    let maker: Maker = unsafe { at(PAD_HAPTICS_MAKER) };
    maker();
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the title's start, on its thread, right after it made
    // `PadHaptics` with the same calls; the manager is its global.
    unsafe {
        let manager = *((base + MANAGER) as *const usize);
        if manager == 0 {
            tracing::warn!("DualSense speaker: no mix group manager; the Pad group is not made");
            return;
        }
        let group = at::<MakeGroup>(MAKE_GROUP)(manager, c"Pad".as_ptr().cast(), 1, 1, 0, -1);
        if group == 0 {
            tracing::warn!("DualSense speaker: the title made no Pad group");
            return;
        }
        let pool = *((manager + GROUPS) as *const usize);
        let count = *((manager + 0x14) as *const u32) as usize;
        if pool == 0
            || group < pool
            || !(group - pool).is_multiple_of(GROUP_SIZE)
            || (group - pool) / GROUP_SIZE >= count
        {
            tracing::warn!("DualSense: invalid Pad pool");
            return;
        }
        let index = at::<GroupIndex>(GROUP_INDEX)(pool, group) & 0xffff;
        if index == 0xffff || (group - pool) / GROUP_SIZE != index as usize {
            tracing::warn!(
                group = format_args!("{group:#x}"),
                index,
                "DualSense speaker: the Pad group is not where its index says; not used"
            );
            return;
        }
        *((base + PAD_ID) as *mut u16) = index as u16;
        at::<AddGroup>(ADD_GROUP)(manager, group);
        GROUP.store(group, Ordering::Relaxed);
        INDEX.store(index, Ordering::Release);
        tracing::info!(
            index,
            group = format_args!("{group:#x}"),
            "DualSense speaker: the Pad group is made for controller playback"
        );
    }
}

extern "win64" fn route(engine: usize, route: i32, flag: u8) -> i32 {
    let index = active_index();
    let routed = main_route(voice_route(route, route, index.is_some()));
    match index {
        Some(index) if route == SPEAKER_ROUTE && !IN_BOTH => index,
        _ => {
            // SAFETY: the title's route lookup, whose call `install` redirected here once `BASE`
            // was set.
            let lookup: RouteLookup = unsafe { at(ROUTE_LOOKUP) };
            lookup(engine, routed, flag)
        }
    }
}

/// # Safety
/// The image of `size` bytes at `base` stays mapped and nothing of it runs yet.
pub(crate) unsafe fn install(base: usize, size: usize) -> bool {
    let calls = [
        (MAKER_CALL, PAD_HAPTICS_MAKER, makers as *const () as usize),
        (ROUTE_CALLS[0], ROUTE_LOOKUP, route as *const () as usize),
        (ROUTE_CALLS[1], ROUTE_LOOKUP, route as *const () as usize),
        (VOICE_MIX_CALL, VOICE_MIX, voice_mix as *const () as usize),
        (
            SCANNER_VOICE_CALL,
            MAKE_VOICE,
            scanner_voice as *const () as usize,
        ),
        (
            SCANNER_POSITIONAL_VOICE_CALL,
            MAKE_VOICE,
            scanner_positional_voice as *const () as usize,
        ),
    ];
    if base == 0
        || base.checked_add(size).is_none()
        || MANAGER + 8 > size
        || PAD_ID + 2 > size
        || VOICE_ROUTE_LOAD + 7 > size
    {
        return false;
    }
    // SAFETY: the read lies inside the idle image.
    let route_load = unsafe { ((base + VOICE_ROUTE_LOAD) as *const [u8; 7]).read() };
    if route_load != [0x0f, 0xbe, 0xbe, 0x2e, 5, 0, 0] {
        tracing::warn!("DualSense speaker: unexpected title voice route load");
        return false;
    }
    BASE.store(base, Ordering::Relaxed);
    // SAFETY: the calls lie in the idle title image, as promised by the caller.
    if let Err(error) = unsafe { pengvin_loader::near::redirect_calls(base, size, &calls) } {
        tracing::warn!(%error, "DualSense speaker: title hooks unavailable");
        return false;
    }
    tracing::info!(
        "DualSense speaker: route 6 goes to the Pad group while controller audio is playing"
    );
    true
}
