//! The title's alias pool on the host: its resources' host copies share
//! memory where the title has them share physical pages.
//!
//! The title's render targets, the other textures its passes write and its
//! pass-lifetime buffers lie in one reservation, the alias pool, whose
//! address pages show few physical pages: resources whose passes do not
//! overlap are given the same pages.
//! A drive as a Series S had 1,739 MiB of addresses over 360 MiB of pages.
//! A host copy of memory of its own for each resource holds what the
//! addresses come to, not what the pages do: 1,072 MiB for the 530
//! resources used in one run, 1,645 for all 644.
//!
//! Here the pool's resources are placed in one heap, and two of them
//! overlap in it only if the title has them share a physical page. That
//! restriction is what makes the title's own records enough: the title
//! takes a resource into use by a barrier from the undefined layout, with
//! the discard flag or a clear behind it for a texture, and at that barrier
//! puts every resource that shares a page with it back to undefined
//! (`crate::barriers` passes them unchanged), which is what D3D12 asks of
//! resources that share memory. Two resources the title does not have
//! share get no such barriers between them, however far apart their passes
//! are, so they never overlap here. The title's pages cannot be followed
//! page by page: it gives a resource pages that are not next to each
//! other, and a placed resource is one range of its heap. So the layer
//! packs them itself under the restriction, which came to 387 MiB for
//! those 530 resources and 476 for the 644.
//!
//! **The members** are the title's objects at addresses in the pool
//! ([`member`], at `crate::resource` `create_at_address`; [`gone`] at their
//! end). The title places the pool and creates every object of it before
//! any is used, at start-up and again at a frame reset, where it frees the
//! reservation and takes a new one.
//!
//! **The layout** of a reservation is made at the first host copy asked
//! for in it ([`texture`], [`buffer`]): each member's size and alignment
//! from the device, the physical pages under it from `larp_hle`
//! (`crate::regions::pool_pages`), the members packed largest first at the
//! lowest offset where everything they would overlap shares a page with
//! them, and a heap of what that comes to. A host whose heaps hold one kind
//! of resource gets a heap for targets, one for other textures and one for
//! buffers. A member made after the layout, or whose description is not
//! the one laid out, gets memory of its own as before (counted).
//!
//! A placed resource holds its heap (private data), so the heap of a layout
//! the title has replaced goes with the last resource in it. The title
//! releases its members before it places the pool again, but a view slot
//! keeps what it shows until something looks at the slot, and the title need
//! not write it again: so a replaced layout is kept here ([`Replaced`]) while
//! a submission has the slots that still show a resource in its heaps made
//! again from their records (`crate::host` `let_replaced_pools_go`), and
//! until nothing is placed in them.
//!
//! Sharing is for a card that has no room for a host copy each
//! (`crate::cardmem::share_pool`); with room, nothing here is used.
//!
//! The memory of a texture taken into use holds what the member before it
//! left: `crate::barriers` gives it zeros where the title's shaders may read
//! it unwritten.
//!
//! Lock order: [`STATE`] is taken under a texture's own lock
//! (`crate::resource` `hosted`); a buffer's copy asks for its place with no
//! lock of `crate::shadow`'s held. Under it only the reservations' lock
//! (`crate::regions`) is taken, and `larp_hle`'s table of pages is
//! asked without waiting for it. A place is fixed per member and nothing
//! is reserved by asking: a copy made and let go unused (another thread's
//! was stored first) leaves nothing behind.
//! A submission takes it for its look at the replaced layouts with only its
//! own lock held, and never while it looks at or makes slots.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS, D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_FLAGS, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_HEAP_TIER_2, ID3D12Heap,
    D3D12_RESIDENCY_PRIORITY_HIGH, ID3D12Device, ID3D12Device1, ID3D12Pageable, ID3D12Resource,
};

/// Off by default. A shared alias heap may need a host discard on first use.
/// Keep this separate from the layout and ownership locks.
fn initialize() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| larp_core::switch::exact_on("LARP_ALIAS_INIT", "1"))
}

static PENDING_INIT: Mutex<Vec<(ID3D12Resource, u32)>> = Mutex::new(Vec::new());

pub(crate) fn placed_texture(texture: &ID3D12Resource, layout: u32) {
    if initialize() {
        PENDING_INIT.lock().unwrap_or_else(|error| error.into_inner()).push((texture.clone(), layout));
    }
}

pub(crate) fn take_initializations() -> Vec<(ID3D12Resource, u32)> {
    if !initialize() {
        return Vec::new();
    }
    std::mem::take(&mut *PENDING_INIT.lock().unwrap_or_else(|error| error.into_inner()))
}

use windows::core::Interface;

// Match the priority of frame targets in this shared pool. A pageable render
// target takes its owning heap's priority (Larp #4650).
//
// On by default, on the 8 GB cards above all (larpcity #4650, on by default since
// v1.3.1-rc.2; Clancy b4a2452; Vodka v0.5.3 #210 brought it back after 0.5.0 had
// switched it off on tight budgets). Left at the default priority, the pool's heap
// (about 0.5 GiB of every pass's render targets) is the first thing Windows moves to
// PC memory when a new heap needs room, and the wait for the card then stays near
// 100 ms a frame: on a real card of 8 GB, driving, 25.9 fps fell to 7.7 without it and
// only to 18-20 with it. `LARP_RESIDENCY_ALIAS_POOL=0` turns it off.
fn prioritize_heaps(device: &ID3D12Device, heaps: &[ID3D12Heap]) {
    let var = |name: &str| std::env::var(name).ok();
    let on = alias_pool_high(var("LARP_RESIDENCY_PRIORITY").as_deref(), var("LARP_RESIDENCY_ALIAS_POOL").as_deref());
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            on,
            tight_budget = crate::cardmem::tight_budget(),
            "alias pool: heaps at HIGH residency priority (LARP_RESIDENCY_ALIAS_POOL)"
        );
    });
    if !on {
        return;
    }
    let Ok(device) = device.cast::<ID3D12Device1>() else {
        return;
    };
    let pageables: Vec<_> = heaps.iter().filter_map(|heap| heap.cast::<ID3D12Pageable>().ok()).map(Some).collect();
    if pageables.is_empty() {
        return;
    }
    let priorities = vec![D3D12_RESIDENCY_PRIORITY_HIGH; pageables.len()];
    // SAFETY: Both arrays contain one entry per live ID3D12Pageable heap.
    match unsafe { device.SetResidencyPriority(pageables.len() as u32, pageables.as_ptr(), priorities.as_ptr()) } {
        Ok(()) => tracing::debug!(count = pageables.len(), "alias pool: high residency priority applied"),
        Err(error) => tracing::debug!(%error, "alias pool: keeping the runtime's residency priority"),
    }
}

/// Whether the alias pool's heaps are kept at high residency priority: unless
/// `LARP_RESIDENCY_PRIORITY` or `LARP_RESIDENCY_ALIAS_POOL` says 0, off, false or no.
fn alias_pool_high(priority: Option<&str>, pool: Option<&str>) -> bool {
    let off = |value: Option<&str>| {
        value.is_some_and(|v| ["0", "off", "false", "no"].iter().any(|word| v.trim().eq_ignore_ascii_case(word)))
    };
    !off(priority) && !off(pool)
}

const PAGE: usize = 64 << 10;

/// A title object at an address of the pool.
struct Member {
    /// The object (several may be made at one address; the last is the
    /// member).
    object: usize,
    /// The end of its title memory.
    end: usize,
    /// Its host copy's description (a buffer's: its bytes on 64 KiB), and
    /// the formats a texture's host copy is made castable to
    /// (`crate::formatviews::casts_for`).
    desc: D3D12_RESOURCE_DESC,
    casts: Box<[u32]>,
}

/// Where a member's host copy lies.
struct Place {
    heap: usize,
    offset: u64,
    desc: D3D12_RESOURCE_DESC,
}

/// A reservation's layout.
struct Layout {
    range: (usize, usize),
    /// Which placement of the pool it is of
    /// (`crate::regions::pool_placements`).
    placement: u64,
    heaps: Vec<ID3D12Heap>,
    places: HashMap<usize, Place>,
}

/// A layout the title replaced: it placed the pool again, or freed the
/// reservation. Nothing is placed in its heaps any more.
struct Replaced {
    placement: u64,
    /// Held here so that a resource placed in one is known by it
    /// ([`heap_of`]): no other heap has its address meanwhile.
    heaps: Vec<ID3D12Heap>,
    /// The view slots that let go of a resource in them, the looks made
    /// for such slots, and when the next is due (`crate::host::now_ms`).
    slots: usize,
    looks: u64,
    due: u64,
}

/// A replaced layout's end here ([`State::ended`], [`State::looked`]).
struct Ended {
    layout: Replaced,
    /// How many resources are still placed in its heaps.
    left: usize,
}

/// The looks made for the slots of a replaced layout, the second this long
/// after the first and each later one that much longer after the one before:
/// the last is 45 seconds after the first.
const LOOKS: u64 = 10;
const LOOK_AGAIN_MS: u64 = 1000;

#[derive(Default)]
struct State {
    /// By address.
    members: BTreeMap<usize, Member>,
    layouts: Vec<Layout>,
    replaced: Vec<Replaced>,
    /// Reservations (with their placement) no heap could be made for: not
    /// tried again.
    refused: Vec<(usize, usize, u64)>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for State {}

impl State {
    /// The layouts of placements before `placement`, and of reservations
    /// not in `live`, are replaced.
    fn replace(&mut self, placement: u64, live: &[(usize, usize)]) {
        for l in self.layouts.extract_if(.., |l| l.placement < placement || !live.contains(&l.range)) {
            self.replaced.push(Replaced { placement: l.placement, heaps: l.heaps, slots: 0, looks: 0, due: 0 });
        }
    }

    /// Takes the replaced layouts with nothing placed in their heaps
    /// (`left`: how many resources are).
    fn ended(&mut self, left: impl Fn(&Replaced) -> usize) -> Vec<Ended> {
        self.replaced.extract_if(.., |r| left(r) == 0).map(|layout| Ended { layout, left: 0 }).collect()
    }

    /// The slots of replaced layouts were looked for at time `now`, and
    /// `slots` of them let go of resources in a layout's heaps (`None`: that
    /// layout was not looked for). Takes the ones with nothing placed in
    /// their heaps now, and those looked for [`LOOKS`] times.
    fn looked(
        &mut self,
        now: u64,
        slots: impl Fn(&Replaced) -> Option<usize>,
        left: impl Fn(&Replaced) -> usize,
    ) -> Vec<Ended> {
        for r in &mut self.replaced {
            if let Some(slots) = slots(r) {
                r.slots += slots;
                r.looks += 1;
                r.due = now + LOOK_AGAIN_MS * r.looks;
            }
        }
        let mut ended = self.ended(&left);
        ended.extend(self.replaced.extract_if(.., |r| r.looks >= LOOKS).map(|layout| Ended { left: left(&layout), layout }));
        ended
    }

    /// Tells [`replaced_due`] what there is to look at.
    fn publish(&self) {
        OLDEST.store(self.layouts.iter().map(|l| l.placement).min().unwrap_or(u64::MAX), Relaxed);
        DUE.store(self.replaced.iter().map(|r| r.due).min().unwrap_or(u64::MAX), Relaxed);
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The earliest placement a layout stands for, and when the next look for
/// the slots of a replaced one is due (`u64::MAX`: none): what
/// [`replaced_due`] goes by without the lock.
static OLDEST: AtomicU64 = AtomicU64::new(u64::MAX);
static DUE: AtomicU64 = AtomicU64::new(u64::MAX);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

// Since the start.
const LAID_OUT: usize = 0;
const PLACED_TEXTURES: usize = 1;
const PLACED_BUFFERS: usize = 2;
/// A host copy asked for at a pool address that the layout does not have
/// (made after it), and one whose description is not the one laid out.
const LATE: usize = 3;
const UNLIKE: usize = 4;
/// The pages could not be asked without waiting; a heap was refused; a
/// placement was refused (the caller then makes the copy on its own).
const BUSY: usize = 5;
const NO_HEAP: usize = 6;
const REFUSED: usize = 7;
const COUNTS: usize = 8;
static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
/// Of the layout made last: members, the bytes of a host copy each, the
/// heaps' bytes.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The title made `object`, of host description `desc`, at `[address,
/// end)` (a buffer's: its bytes on 64 KiB): a member, if the address is in
/// the pool.
/// `casts`: the formats a texture's host copy is made castable to.
pub(crate) fn member(object: usize, address: usize, end: usize, desc: D3D12_RESOURCE_DESC, casts: Box<[u32]>) {
    if crate::regions::pool_range_of(address).is_none() {
        return;
    }
    state().get_or_insert_with(State::default).members.insert(address, Member { object, end, desc, casts });
}

/// `object` at `address` ended.
pub(crate) fn gone(object: usize, address: usize) {
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    if s.members.get(&address).is_some_and(|m| m.object == object) {
        s.members.remove(&address);
    }
}

/// Where the host copy of the texture at `address`, of host description
/// `desc`, is placed: the heap and the offset. `None`: it is made with
/// memory of its own.
pub(crate) fn texture(address: usize, desc: &D3D12_RESOURCE_DESC) -> Option<(ID3D12Heap, u64)> {
    let found = place(address, desc);
    if found.is_some() {
        COUNT[PLACED_TEXTURES].fetch_add(1, Relaxed);
    }
    found
}

/// As [`texture`], for the host copy of the buffer at `address` of `size`
/// bytes (on 64 KiB).
pub(crate) fn buffer(address: usize, size: u64) -> Option<(ID3D12Heap, u64)> {
    let found = place(address, &buffer_desc(size));
    if found.is_some() {
        COUNT[PLACED_BUFFERS].fetch_add(1, Relaxed);
    }
    found
}

/// A placement the host refused: the caller made the copy on its own.
pub(crate) fn refused() {
    COUNT[REFUSED].fetch_add(1, Relaxed);
}

/// The private data under which a placed resource holds its heap ([`hold`]).
// {8E0B2F64-6C1D-4E57-9A33-51D0C7A4E2B9}
const KEY: windows::core::GUID = windows::core::GUID::from_u128(0x8e0b2f64_6c1d_4e57_9a33_51d0c7a4e2b9);

/// Whether host resource `resource` was placed in a pool's heap ([`hold`]):
/// its memory is other members' too, so what it held before the title took
/// it into use again is not what it was left with.
pub(crate) fn pooled(resource: &ID3D12Resource) -> bool {
    let mut size = 0u32;
    // SAFETY: a plain query on a live object; no data is asked for, only its size.
    let asked = unsafe { resource.GetPrivateData(&KEY, &mut size, None) };
    held(&asked, size)
}

/// The address of the heap `resource` was made to hold ([`hold`]), if any:
/// to compare with heaps held meanwhile ([`replaced_due`]).
pub(crate) fn heap_of(resource: &ID3D12Resource) -> Option<usize> {
    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
    let mut size = size_of_val(&raw) as u32;
    // SAFETY: a plain query on a live object, into a place of the size given
    // for the one pointer `hold` keeps there.
    unsafe { resource.GetPrivateData(&KEY, &mut size, Some((&raw mut raw).cast())) }.ok()?;
    if raw.is_null() {
        return None;
    }
    // SAFETY: the host took a reference for the caller with the pointer it
    // gave; it ends here.
    drop(unsafe { <ID3D12Heap as windows::core::Interface>::from_raw(raw) });
    Some(raw as usize)
}

/// The heaps, by address, of the layouts the title has replaced whose slots
/// are to be looked for at time `now` ([`Replaced`]); `None`, at the cost of
/// three loads, while there are none. They stay until [`replaced_looked`]:
/// both are called under the submission lock alone.
pub(crate) fn replaced_due(now: u64) -> Option<Vec<usize>> {
    // A placement of the pool is seen here before anything is placed in it:
    // the old heaps can go before the new ones are made.
    let placement = crate::regions::pool_placements();
    if OLDEST.load(Relaxed) >= placement && DUE.load(Relaxed) > now {
        return None;
    }
    let (ended, heaps) = {
        let mut g = state();
        let s = g.as_mut()?;
        s.replace(placement, &crate::regions::pool_ranges());
        let ended = s.ended(left);
        s.publish();
        (ended, s.replaced.iter().filter(|r| r.due <= now).flat_map(|r| r.heaps.iter().map(raw)).collect::<Vec<_>>())
    };
    ended.into_iter().for_each(Ended::say);
    (!heaps.is_empty()).then_some(heaps)
}

/// The slots that showed resources in `heaps` ([`replaced_due`]'s at `now`)
/// were looked for, and as many as `slots` has for each let go of them. A
/// layout's heaps are let go here with the last resource in them, or after
/// [`LOOKS`] looks: what is placed in them then holds them, as before.
pub(crate) fn replaced_looked(now: u64, heaps: &[usize], slots: &[usize]) {
    let of = |r: &Replaced| {
        let theirs = |heap: usize| r.heaps.iter().any(|own| raw(own) == heap);
        heaps.iter().zip(slots).filter(|&(&heap, _)| theirs(heap)).map(|(_, &n)| n).reduce(|a, b| a + b)
    };
    let ended = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        let ended = s.looked(now, of, left);
        s.publish();
        ended
    };
    ended.into_iter().for_each(Ended::say);
}

fn raw(heap: &ID3D12Heap) -> usize {
    windows::core::Interface::as_raw(heap) as usize
}

/// How many resources are placed in the heaps of `layout`: each holds its
/// heap once ([`hold`]), beside the reference the layout has. (A heap
/// [`place`] gave for a resource not made yet counts as one too.)
fn left(layout: &Replaced) -> usize {
    layout.heaps.iter().map(|heap| crate::host::references(heap).saturating_sub(1) as usize).sum()
}

impl Ended {
    /// Lets the layout's heaps go and says so: the line that tells whether
    /// view slots were what kept them.
    fn say(self) {
        let Replaced { placement, heaps, slots, looks, .. } = self.layout;
        // SAFETY: plain queries of live heaps.
        let bytes: u64 = heaps.iter().map(|heap| unsafe { heap.GetDesc() }.SizeInBytes).sum();
        drop(heaps);
        tracing::info!(
            "alias pool: the title replaced its placement {placement}, {} MB shared: {slots} view slots let go of what they \
             showed there in {looks} look(s), {} resources are still placed in it: {}",
            bytes >> 20,
            self.left,
            if self.left == 0 { "freed" } else { "not freed, they hold it; not looked at again" },
        );
    }
}

/// Whether a size query of private data ([`pooled`]) found some: the runtime
/// answers it with S_OK and the size; an answer of DXGI_ERROR_MORE_DATA (the
/// contract of a buffer too small) with a size is taken as found too, so the
/// answer does not hang on which of the two a runtime gives.
fn held(asked: &windows::core::Result<()>, size: u32) -> bool {
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_MORE_DATA;
    size != 0 && asked.as_ref().map_or_else(|e| e.code() == DXGI_ERROR_MORE_DATA, |()| true)
}

#[cfg(test)]
mod held_tests {
    use super::held;
    use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_MORE_DATA, DXGI_ERROR_NOT_FOUND};

    /// A size query that found data says so by either answer, with a size; none
    /// found (DXGI_ERROR_NOT_FOUND, or no size) is not held.
    #[test]
    fn found_by_either_answer_with_a_size() {
        assert!(held(&Ok(()), 8));
        assert!(held(&Err(DXGI_ERROR_MORE_DATA.into()), 8));
        assert!(!held(&Ok(()), 0));
        assert!(!held(&Err(DXGI_ERROR_MORE_DATA.into()), 0));
        assert!(!held(&Err(DXGI_ERROR_NOT_FOUND.into()), 0));
        assert!(!held(&Err(DXGI_ERROR_NOT_FOUND.into()), 8));
    }
}

#[cfg(test)]
mod replaced_tests {
    use super::*;

    const POOL: (usize, usize) = (0x1000_0000, 0x2000_0000);
    const ELSEWHERE: (usize, usize) = (0x5000_0000, 0x6000_0000);

    /// A state with a layout per (range, placement); no heaps.
    fn laid_out(layouts: &[((usize, usize), u64)]) -> State {
        let layout = |&(range, placement): &_| Layout { range, placement, heaps: Vec::new(), places: HashMap::new() };
        State { layouts: layouts.iter().map(layout).collect(), ..Default::default() }
    }

    fn placements(s: &State) -> (Vec<u64>, Vec<u64>) {
        (s.layouts.iter().map(|l| l.placement).collect(), s.replaced.iter().map(|r| r.placement).collect())
    }

    /// The same range placed again replaces the layout it had; a thread
    /// that comes late with the placement before does not replace the new one.
    #[test]
    fn a_placement_of_the_same_range_replaces_the_layout_before_it() {
        let mut s = laid_out(&[(POOL, 1)]);
        s.replace(1, &[POOL]);
        assert_eq!(placements(&s), (vec![1], vec![]));
        s.replace(2, &[POOL]);
        assert_eq!(placements(&s), (vec![], vec![1]));

        let mut s = laid_out(&[(POOL, 2)]);
        s.replace(1, &[POOL]);
        assert_eq!(placements(&s), (vec![2], vec![]));
        // A reservation the title freed.
        s.replace(2, &[ELSEWHERE]);
        assert_eq!(placements(&s), (vec![], vec![2]));
    }

    /// A replaced layout stays until nothing is placed in its heaps,
    /// whatever becomes of another.
    #[test]
    fn a_replaced_layout_stays_until_nothing_is_placed_in_it() {
        let mut s = laid_out(&[(POOL, 1), (POOL, 2)]);
        s.replace(3, &[POOL]);
        let held = |r: &Replaced| if r.placement == 1 { 3 } else { 0 };
        let ended = s.ended(held);
        assert_eq!(ended.iter().map(|e| (e.layout.placement, e.left)).collect::<Vec<_>>(), [(2, 0)]);
        assert_eq!(placements(&s).1, [1]);

        // Its slots let go of two resources; the third is still there.
        assert!(s.looked(500, |_| Some(2), |_| 1).is_empty());
        assert_eq!((s.replaced[0].slots, s.replaced[0].looks, s.replaced[0].due), (2, 1, 500 + LOOK_AGAIN_MS));
        let ended = s.looked(1500, |_| Some(1), |_| 0);
        assert_eq!(ended.iter().map(|e| (e.left, e.layout.slots, e.layout.looks)).collect::<Vec<_>>(), [(0, 3, 2)]);
        assert_eq!(placements(&s).1, []);
    }

    /// What goes on holding a heap is looked for a number of times, ever
    /// further apart, and the layout is then let go with it; a look for
    /// another layout's slots does not count.
    #[test]
    fn looks_for_a_layout_still_in_use_end() {
        let mut s = laid_out(&[(POOL, 1), (POOL, 2)]);
        s.replace(3, &[POOL]);
        let of_first = |r: &Replaced| (r.placement == 1).then_some(0);
        let mut now = 0;
        for look in 1..LOOKS {
            assert!(s.looked(now, of_first, |_| 1).is_empty(), "look {look}");
            assert_eq!(s.replaced[0].due, now + look * LOOK_AGAIN_MS);
            now = s.replaced[0].due;
        }
        assert_eq!(now, 45_000);
        let ended = s.looked(now, of_first, |_| 1);
        assert_eq!(ended.iter().map(|e| (e.layout.placement, e.layout.looks, e.left)).collect::<Vec<_>>(), [(1, LOOKS, 1)]);
        assert_eq!(placements(&s).1, [2]);
        assert_eq!((s.replaced[0].looks, s.replaced[0].due), (0, 0));
    }
}

/// `resource`, placed in `heap`, holds it until the host destroys it.
/// `false` where it cannot be made to (said once): the caller lets the
/// resource go and makes the copy on its own.
pub(crate) fn hold(resource: &ID3D12Resource, heap: &ID3D12Heap) -> bool {
    // SAFETY: a plain call on a live object; the host takes a reference of
    // its own to the heap and releases it when it destroys the resource.
    match unsafe { resource.SetPrivateDataInterface(&KEY, heap) } {
        Ok(()) => true,
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(error = %e, "alias pool: a resource placed in its heap could not be made to hold the heap: made on its own (said once)"));
            false
        }
    }
}

/// The description of a host buffer of `size` bytes, as
/// `Host::uav_buffer_from` makes it.
pub(crate) fn buffer_desc(size: u64) -> D3D12_RESOURCE_DESC {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

fn same(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    (a.Dimension, a.Width, a.Height, a.DepthOrArraySize, a.MipLevels, a.Format, a.SampleDesc.Count, a.SampleDesc.Quality, a.Flags)
        == (b.Dimension, b.Width, b.Height, b.DepthOrArraySize, b.MipLevels, b.Format, b.SampleDesc.Count, b.SampleDesc.Quality, b.Flags)
}

fn place(address: usize, desc: &D3D12_RESOURCE_DESC) -> Option<(ID3D12Heap, u64)> {
    let range = crate::regions::pool_range_of(address)?;
    if !crate::cardmem::share_pool() {
        return None;
    }
    let placement = crate::regions::pool_placements();
    let mut g = state();
    let s = g.as_mut()?;
    if !s.layouts.iter().any(|l| l.range == range && l.placement == placement) {
        // The layouts of placements before this one, and of reservations the
        // title freed, are replaced: a submission has their heaps let go.
        let live = crate::regions::pool_ranges();
        s.replace(placement, &live);
        s.publish();
        s.refused.retain(|r| r.2 == placement && live.contains(&(r.0, r.1)));
        if s.refused.contains(&(range.0, range.1, placement)) {
            return None;
        }
        match lay_out(&s.members, range, placement) {
            Ok(layout) => {
                s.layouts.push(layout);
                s.publish();
            }
            Err(Why::Busy) => {
                COUNT[BUSY].fetch_add(1, Relaxed);
                return None;
            }
            Err(Why::NoHeap) => {
                COUNT[NO_HEAP].fetch_add(1, Relaxed);
                s.refused.push((range.0, range.1, placement));
                return None;
            }
        }
    }
    let layout = s.layouts.iter().find(|l| l.range == range && l.placement == placement)?;
    let Some(place) = layout.places.get(&address) else {
        COUNT[LATE].fetch_add(1, Relaxed);
        return None;
    };
    if !same(&place.desc, desc) {
        COUNT[UNLIKE].fetch_add(1, Relaxed);
        return None;
    }
    Some((layout.heaps[place.heap].clone(), place.offset))
}

enum Why {
    Busy,
    NoHeap,
}

/// Which heap a resource of `desc` goes in on a host whose heaps hold one
/// kind: targets, other textures, buffers.
fn kind(desc: &D3D12_RESOURCE_DESC) -> usize {
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        2
    } else if (desc.Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)).0 != 0 {
        0
    } else {
        1
    }
}

/// The layout of reservation `range`, the pool's `placement`th, for
/// `members` (module comment).
fn lay_out(members: &BTreeMap<usize, Member>, range: (usize, usize), placement: u64) -> Result<Layout, Why> {
    let host = crate::host::host().ok_or(Why::NoHeap)?;
    let pages = crate::regions::pool_pages(range.0, range.1).ok_or(Why::Busy)?;
    // (The pages come in address order.)
    let under = |from: usize, to: usize| {
        let first = pages.partition_point(|p| p.0 < from & !(PAGE - 1));
        pages[first..].iter().take_while(move |p| p.0 < to).map(|p| p.1)
    };
    struct One {
        address: usize,
        desc: D3D12_RESOURCE_DESC,
        size: u64,
        alignment: u64,
        heap: usize,
        /// Console byte span and per-page sub-ranges (`larpcity/larp#1816`).
        bytes: u64,
        spans: Vec<([usize; 2], usize, usize)>,
    }
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a structure of the size given.
    let one_heap = unsafe {
        host.device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS,
            (&raw mut options).cast(),
            size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
        )
    }
    .is_ok()
        && options.ResourceHeapTier.0 >= D3D12_RESOURCE_HEAP_TIER_2.0;
    let mut ones: Vec<One> = Vec::new();
    let mut by_page: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    for (&address, m) in members.range(range.0..range.1) {
        // One the title gave no pages has no memory of the pool's.
        let mut any = false;
        for page in under(address, m.end) {
            by_page.entry(page).or_default().push(ones.len());
            any = true;
        }
        if !any {
            continue;
        }
        let (size, alignment) = if m.desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
            (m.desc.Width.next_multiple_of(PAGE as u64), PAGE as u64)
        } else {
            // SAFETY: a plain query on a live device.
            let info = unsafe { host.device.GetResourceAllocationInfo(0, &[m.desc]) };
            if info.SizeInBytes == u64::MAX || info.Alignment == 0 {
                by_page.values_mut().for_each(|v| v.retain(|&i| i != ones.len()));
                continue;
            }
            // What it takes made castable, where the host says: no less
            // than that.
            let castable = castable_info(host, &m.desc, &m.casts);
            (
                info.SizeInBytes.max(castable.map_or(0, |c| c.0)),
                info.Alignment.max(castable.map_or(0, |c| c.1)).max(PAGE as u64),
            )
        };
        let first = pages.partition_point(|p| p.0 < address & !(PAGE - 1));
        let spans = pages[first..]
            .iter()
            .take_while(|p| p.0 < m.end)
            .map(|p| (p.1, address.max(p.0) - p.0, m.end.min(p.0 + PAGE) - p.0))
            .collect();
        ones.push(One {
            address,
            desc: m.desc,
            size,
            alignment,
            heap: if one_heap { 0 } else { kind(&m.desc) },
            bytes: (m.end - address) as u64,
            spans,
        });
    }
    let mut shares: Vec<Vec<bool>> = vec![vec![false; ones.len()]; ones.len()];
    // Keep the water pass's scene-color copy away from unrelated texels.
    // The title can alias its console layouts where a PC driver cannot.
    let separate: Vec<bool> = ones.iter().map(|member| independent_alias_format(member.desc.Format.0)).collect();
    for there in by_page.values() {
        for &i in there {
            if separate[i] {
                continue;
            }
            for &j in there {
                shares[i][j] = i != j && !separate[j];
            }
        }
    }
    // Issue #215 / larpcity #1816 (hasmangreg, ivorycrayon): two alias-pool members
    // that share a console physical page usually overlap on only part of their bytes,
    // and the title reads retained bytes from the non-overlapping part even across an
    // UNDEFINED barrier. Allowing arbitrary host overlap overwrote those bytes and
    // produced bright red/blue/purple outlines along water edges and silhouettes over
    // water. Limit host overlap to each pair's common console bytes scaled to host size.
    let limit_overlap = alias_overlap_limit(host);
    static PACK_PARTIAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let pack_partial = limit_overlap
        && crate::perf_flags::env_bool_opt_in(
            &PACK_PARTIAL,
            "LARP_ALIAS_PACK_PARTIAL",
            "alias pool: try aligned offsets at the common-byte boundary",
        );
    static PACK_BEST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let pack_requested = crate::perf_flags::env_bool_opt_in(
        &PACK_BEST,
        "LX_DXR_ALIAS_PACK_BEST",
        "alias pool: try stricter packing before allocating the heaps",
    );
    // A large layout already has a dense share table. Bound the extra
    // common-byte table and the time spent trying alternative placements.
    let pack_best = pack_requested && ones.len() <= 2048;
    let pack_started = pack_best.then(std::time::Instant::now);
    let common: Vec<Vec<u64>> = if limit_overlap || pack_best {
        let mut on_page: HashMap<[usize; 2], Vec<(usize, usize, usize)>> = HashMap::new();
        for (i, one) in ones.iter().enumerate() {
            for &(page, lo, hi) in &one.spans {
                on_page.entry(page).or_default().push((i, lo, hi));
            }
        }
        let mut c = vec![vec![0u64; ones.len()]; ones.len()];
        for there in on_page.values() {
            for &(i, a0, a1) in there {
                for &(j, b0, b1) in there {
                    if i != j && a1.min(b1) > a0.max(b0) {
                        c[i][j] += (a1.min(b1) - a0.max(b0)) as u64;
                    }
                }
            }
        }
        c
    } else {
        Vec::new()
    };
    let guard_hdr_alias = host.is_discrete_nvidia() && !crate::host::on_wine();
    let allow = |i: usize, j: usize, minimum: u64| -> u64 {
        if minimum != 0 && !alias_share_at_least(common[i][j], ones[i].bytes, ones[j].bytes, minimum) {
            return 0;
        }
        if !limit_overlap {
            return u64::MAX;
        }
        let (a, b) = (&ones[i], &ones[j]);
        let shared = common[i][j];
        if guard_hdr_alias && incompatible_hdr_float_alias((&a.desc, a.bytes), (&b.desc, b.bytes), shared) {
            return 0;
        }
        allowed_overlap(shared, a.bytes, a.size, b.bytes, b.size)
    };
    // Largest first. Place each member within the bounds of its common bytes
    // with every member already placed in the same heap.
    let mut order: Vec<usize> = (0..ones.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(ones[i].size), ones[i].address));
    let items: Vec<_> = order
        .into_iter()
        .map(|i| (i, PlacedItem { kind: ones[i].heap, size: ones[i].size, alignment: ones[i].alignment }))
        .collect();
    let kinds = if one_heap { 1 } else { 3 };
    let max_heap_bytes = alias_heap_max_bytes();
    let pack = |minimum, deadline| {
        pack_placed(&items, kinds, max_heap_bytes, pack_partial, deadline, |i, j| {
            if shares[i][j] { allow(i, j, minimum) } else { 0 }
        })
    };
    let mut packing = pack(0, None).expect("the base layout has no deadline");
    if let Some(started) = pack_started {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(120);
        let baseline = packing.bytes();
        let mut best = baseline;
        let mut chosen = 0;
        let mut completed = 0;
        for minimum in [5, 10, 25, 50] {
            let Some(candidate) = pack(minimum, Some(deadline)) else {
                break;
            };
            completed += 1;
            let needed = candidate.bytes();
            // Preserve the original placement on a tie.
            if needed < best {
                packing = candidate;
                best = needed;
                chosen = minimum;
            }
        }
        tracing::info!(
            members = ones.len(), completed, baseline_mib = baseline >> 20, packed_mib = best >> 20,
            minimum_shared_percent = chosen, elapsed_ms = started.elapsed().as_millis(),
            "alias pool: compared packing before allocating render targets"
        );
    } else if pack_requested {
        tracing::info!(members = ones.len(), "alias pool: kept the normal packing above the experiment's member limit");
    }
    let flags = if one_heap {
        [D3D12_HEAP_FLAG_NONE; 3]
    } else {
        [D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS]
    };
    let mut heaps: Vec<ID3D12Heap> = Vec::new();
    let mut held = 0u64;
    for (n, placed) in packing.heaps.iter().enumerate() {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: placed.bytes(),
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: placed.alignment,
            Flags: flags[placed.kind],
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        let made = crate::oomretry::once_more("an alias pool heap", desc.SizeInBytes, || unsafe { host.device.CreateHeap(&desc, &mut heap) });
        let Some(heap) = made.as_ref().ok().and(heap) else {
            tracing::warn!(
                error = ?made.err(),
                bytes = desc.SizeInBytes,
                "alias pool: no heap for its host copies: each gets memory of its own"
            );
            return Err(Why::NoHeap);
        };
        crate::hostmem::heap(crate::hostmem::Pool::AliasPool, &heap);
        crate::host::name(&heap, || format!("the alias pool {:#x}+{:#x}, heap {n}", range.0, range.1 - range.0));
        held += desc.SizeInBytes;
        heaps.push(heap);
    }
    prioritize_heaps(&host.device, &heaps);
    let own: u64 = ones.iter().map(|o| o.size).sum();
    COUNT[LAID_OUT].fetch_add(1, Relaxed);
    LAST[0].store(ones.len() as u64, Relaxed);
    LAST[1].store(own, Relaxed);
    LAST[2].store(held, Relaxed);
    tracing::debug!(
        "alias pool: {:#x}+{:#x} laid out on the host: {} members of {} with pages under them, {} MB with memory of its \
         own each, {} MB in {} heap(s), members overlapping only where the title has them share a page",
        range.0,
        range.1 - range.0,
        ones.len(),
        members.range(range.0..range.1).count(),
        own >> 20,
        held >> 20,
        heaps.len(),
    );
    let places = ones
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let (heap, offset) = packing.places[i];
            (o.address, Place { heap, offset, desc: o.desc })
        })
        .collect();
    Ok(Layout { range, placement, heaps, places })
}

// Adapted from Vodka-RDNA #441. This only changes backing allocation;
// placement rules and tolerable overlaps remain the LX ones.
const DEFAULT_ALIAS_HEAP_BYTES: u64 = 512 << 20;

fn parse_alias_heap_max_bytes(raw: Option<&str>) -> u64 {
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .map_or(DEFAULT_ALIAS_HEAP_BYTES, |mb| mb.saturating_mul(1 << 20))
}

fn alias_heap_max_bytes() -> u64 {
    static MAX: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MAX.get_or_init(|| {
        let bytes = parse_alias_heap_max_bytes(std::env::var("LARP_ALIAS_HEAP_MAX_MB").ok().as_deref());
        tracing::info!(max_mib = bytes >> 20, "alias pool: placed heap limit (0 means unlimited)");
        bytes
    })
}

#[derive(Clone, Copy)]
struct PlacedItem {
    kind: usize,
    size: u64,
    alignment: u64,
}

struct PlacedHeap {
    kind: usize,
    members: Vec<(u64, u64, usize)>,
    ends: Vec<u64>,
    end: u64,
    alignment: u64,
}

impl PlacedHeap {
    fn new(kind: usize) -> Self {
        Self { kind, members: Vec::new(), ends: vec![0], end: PAGE as u64, alignment: PAGE as u64 }
    }

    fn bytes(&self) -> u64 {
        self.end.next_multiple_of(self.alignment)
    }

    fn bytes_with(&self, end: u64, alignment: u64) -> u64 {
        self.end.max(end).next_multiple_of(self.alignment.max(alignment))
    }

    fn place(&mut self, index: usize, at: u64, item: PlacedItem) {
        let end = at + item.size;
        self.members.push((at, end, index));
        self.end = self.end.max(end);
        self.alignment = self.alignment.max(item.alignment);
        if let Err(spot) = self.ends.binary_search(&end) {
            self.ends.insert(spot, end);
        }
    }
}

struct Packing {
    heaps: Vec<PlacedHeap>,
    places: Vec<(usize, u64)>,
}

impl Packing {
    fn bytes(&self) -> u64 {
        self.heaps.iter().map(PlacedHeap::bytes).sum()
    }
}

fn pack_placed(
    items: &[(usize, PlacedItem)],
    kinds: usize,
    max_heap_bytes: u64,
    pack_partial: bool,
    deadline: Option<std::time::Instant>,
    overlap_limit: impl Fn(usize, usize) -> u64,
) -> Option<Packing> {
    let split = max_heap_bytes != 0;
    let mut heaps: Vec<_> = if split { Vec::new() } else { (0..kinds).map(PlacedHeap::new).collect() };
    let mut places = vec![(0, 0); items.len()];
    let mut constraints = Vec::new();
    for (n, &(index, item)) in items.iter().enumerate() {
        if n % 16 == 0 && deadline.is_some_and(|end| std::time::Instant::now() >= end) {
            return None;
        }
        let chosen = heaps
            .iter()
            .enumerate()
            .filter(|(_, heap)| heap.kind == item.kind)
            .filter_map(|(h, heap)| {
                constraints.clear();
                constraints.extend(heap.members.iter().map(|&(from, to, j)| (from, to, overlap_limit(index, j))));
                let at = first_layout_offset(&heap.ends, &constraints, item.size, item.alignment, pack_partial);
                let before = heap.bytes();
                let after = heap.bytes_with(at + item.size, item.alignment);
                // An oversized resource has to stay whole. It can still alias
                // another member without increasing the heap's allocation.
                (!split || after <= max_heap_bytes || after == before).then_some((after - before, h, at))
            })
            .min_by_key(|&(growth, h, at)| (growth, h, at));
        let (heap, at) = if let Some((_, heap, at)) = chosen {
            (heap, at)
        } else {
            let heap = heaps.len();
            heaps.push(PlacedHeap::new(item.kind));
            (heap, 0)
        };
        heaps[heap].place(index, at, item);
        places[index] = (heap, at);
    }
    Some(Packing { heaps, places })
}

#[cfg(test)]
mod split_alias_tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    fn item(index: usize, kind: usize, mib: u64) -> (usize, PlacedItem) {
        (index, PlacedItem { kind, size: mib * MIB, alignment: PAGE as u64 })
    }

    #[test]
    fn caps_disjoint_heaps_and_preserves_legacy_layout_when_disabled() {
        let items = [item(0, 0, 300), item(1, 0, 300), item(2, 1, 200)];
        let split = pack_placed(&items, 3, 512 * MIB, false, None, |_, _| 0).unwrap();
        assert_eq!(split.heaps.len(), 3);
        assert_ne!(split.places[0].0, split.places[1].0);
        assert_eq!(split.heaps[split.places[2].0].kind, 1);
        assert!(split.heaps.iter().all(|heap| heap.bytes() <= 512 * MIB));
        let legacy = pack_placed(&items, 3, 0, false, None, |_, _| 0).unwrap();
        assert_eq!(legacy.places, [(0, 0), (0, 300 * MIB), (1, 0)]);
    }

    #[test]
    fn keeps_an_oversized_resource_and_a_partner_that_adds_no_bytes_together() {
        let items = [item(0, 0, 700), item(1, 0, 300), item(2, 0, 300)];
        let packing = pack_placed(&items, 1, 512 * MIB, false, None, |i, j| {
            if (i, j) == (1, 0) { 300 * MIB } else { 0 }
        }).unwrap();
        assert_eq!(packing.heaps.len(), 2);
        assert_eq!(packing.places[0], packing.places[1]);
        assert_ne!(packing.places[0].0, packing.places[2].0);
        assert_eq!(packing.heaps[0].bytes(), 700 * MIB);
    }

    #[test]
    fn parses_alias_heap_limit_with_an_explicit_legacy_setting() {
        assert_eq!(parse_alias_heap_max_bytes(None), 512 * MIB);
        assert_eq!(parse_alias_heap_max_bytes(Some("wrong")), 512 * MIB);
        assert_eq!(parse_alias_heap_max_bytes(Some(" 256 ")), 256 * MIB);
        assert_eq!(parse_alias_heap_max_bytes(Some("0")), 0);
    }
}

/// A new packing trial may forbid an existing alias. The normal alias and
/// format rules still decide which pairs may overlap and by how many bytes.
fn alias_share_at_least(common: u64, a: u64, b: u64, percent: u64) -> bool {
    u128::from(common) * 100 >= u128::from(a.min(b)) * u128::from(percent)
}

/// Find the first aligned place within every existing member's overlap limit.
/// The optional search also tries starts at the end of an allowed overlap.
fn first_layout_offset(
    ends: &[u64],
    placed: &[(u64, u64, u64)],
    size: u64,
    alignment: u64,
    pack_partial: bool,
) -> u64 {
    let fits = |at: u64| {
        let end = at.saturating_add(size);
        placed.iter().all(|&(from, to, limit)| {
            to.min(end).saturating_sub(from.max(at)) <= limit
        })
    };
    let mut first = ends.iter().copied()
        .map(|end| end.next_multiple_of(alignment))
        .find(|&at| fits(at))
        .unwrap_or(0);
    if pack_partial {
        for &(from, to, limit) in placed {
            if limit == 0 || limit >= size.min(to - from) {
                continue;
            }
            let at = (to - limit).next_multiple_of(alignment);
            if at < first && fits(at) {
                first = at;
            }
        }
    }
    first
}

/// Formats whose members get a range of their own in the shared heap.
fn independent_alias_format(format: i32) -> bool {
    static FORMATS: std::sync::OnceLock<Vec<i32>> = std::sync::OnceLock::new();
    FORMATS.get_or_init(|| alias_formats(std::env::var("LARP_ALIAS_OWN").ok().as_deref())).contains(&format)
}

fn alias_formats(configured: Option<&str>) -> Vec<i32> {
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R11G11B10_FLOAT;
    match configured {
        None => vec![DXGI_FORMAT_R11G11B10_FLOAT.0],
        Some(value) => value
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter_map(|word| word.parse::<i32>().ok())
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::{alias_formats, alias_share_at_least, first_layout_offset};

    #[test]
    fn stricter_alias_pack_requires_shared_title_bytes() {
        assert!(!alias_share_at_least(0, 100, 200, 5));
        assert!(!alias_share_at_least(4, 100, 200, 5));
        assert!(alias_share_at_least(5, 200, 100, 5));
        assert!(alias_share_at_least(25, 100, 200, 25));
        assert!(!alias_share_at_least(25, 100, 200, 50));
    }

    #[test]
    fn partial_pack_respects_alignment_and_every_overlap_limit() {
        let first = [(0, 16, 4)];
        assert_eq!(first_layout_offset(&[0, 16], &first, 10, 4, false), 16);
        assert_eq!(first_layout_offset(&[0, 16], &first, 10, 4, true), 12);
        assert_eq!(first_layout_offset(&[0, 16], &first, 10, 8, true), 16);
        let both = [(0, 16, 4), (12, 20, 0)];
        assert_eq!(first_layout_offset(&[0, 16, 20], &both, 10, 4, true), 20);
    }

    #[test]
    fn scene_color_alias_is_separate_unless_overridden() {
        assert_eq!(alias_formats(None), [26]);
        assert!(alias_formats(Some("")).is_empty());
        assert_eq!(alias_formats(Some("26, 10 24")), [26, 10, 24]);
    }
}

/// The size and alignment of a texture of `desc` made castable to `casts`,
/// where there are any and the host has the call that says.
pub(crate) fn castable_info(host: &crate::host::Host, desc: &D3D12_RESOURCE_DESC, casts: &[u32]) -> Option<(u64, u64)> {
    use windows::Win32::Graphics::Direct3D12::{D3D12_MIP_REGION, D3D12_RESOURCE_DESC1, ID3D12Device12};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
    use windows::core::Interface;
    if casts.is_empty() {
        return None;
    }
    let device: ID3D12Device12 = host.device.cast().ok()?;
    let desc1 = D3D12_RESOURCE_DESC1 {
        Dimension: desc.Dimension,
        Alignment: desc.Alignment,
        Width: desc.Width,
        Height: desc.Height,
        DepthOrArraySize: desc.DepthOrArraySize,
        MipLevels: desc.MipLevels,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Layout: desc.Layout,
        Flags: desc.Flags,
        SamplerFeedbackMipRegion: D3D12_MIP_REGION::default(),
    };
    let formats: Vec<DXGI_FORMAT> = casts.iter().map(|&f| DXGI_FORMAT(f as i32)).collect();
    let (count, list) = (formats.len() as u32, formats.as_ptr());
    // SAFETY: one description, its one list of `count` formats.
    let info = unsafe { device.GetResourceAllocationInfo3(0, 1, &desc1, Some(&count), Some(&list), None) };
    (info.SizeInBytes != u64::MAX && info.Alignment != 0).then_some((info.SizeInBytes, info.Alignment))
}

/// The diagnostics report's line.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].load(Relaxed));
    let members = state().as_ref().map_or(0, |s| s.members.len());
    tracing::debug!(
        "memory of the alias pool, shared on the host (on: {}): {members} title objects in it now; layouts made {}, the last \
         of {} members, {} MB with memory of its own each, {} MB in its heaps; host copies placed in a heap since the start: \
         {} textures, {} buffers; made with memory of their own: {} not in the layout (made after it), {} of another \
         description than laid out, {} whose placement the host refused (each expected 0); layouts put off because the \
         pages' table was busy {}, heaps refused {}",
        u8::from(crate::cardmem::share_pool()),
        c[LAID_OUT],
        LAST[0].load(Relaxed),
        LAST[1].load(Relaxed) >> 20,
        LAST[2].load(Relaxed) >> 20,
        c[PLACED_TEXTURES],
        c[PLACED_BUFFERS],
        c[LATE],
        c[UNLIKE],
        c[REFUSED],
        c[BUSY],
        c[NO_HEAP],
    );
}

/// Bound aliases to the title's common bytes unless the experiment bypasses it.
/// Set `LARP_ALIAS_OVERLAP_LIMIT=0` to compare against the Clancy layout.
fn alias_overlap_limit(host: &crate::host::Host) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let dedicated = host.adapter_memory();
        let water_separate = independent_alias_format(
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R11G11B10_FLOAT.0,
        );
        let on = std::env::var_os("LARP_ALIAS_OVERLAP_LIMIT")
            .is_none_or(|v| v.to_str().map(str::trim) != Some("0"));
        tracing::info!(
            on,
            card_mib = dedicated >> 20,
            water_separate,
            "alias pool: common-byte overlap limit (LARP_ALIAS_OVERLAP_LIMIT)"
        );
        on
    })
}

/// Placed RT/UAV textures with different HDR float formats can use
/// incompatible D3D12 tile layouts on native NVIDIA. Protect partial
/// overlaps; full guest aliases and same-format pairs keep their layout.
/// Based on Allan 48a1170 / VODKA #729.
fn incompatible_hdr_float_alias(
    (a, bytes_a): (&D3D12_RESOURCE_DESC, u64),
    (b, bytes_b): (&D3D12_RESOURCE_DESC, u64),
    shared: u64,
) -> bool {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT,
    };
    let writable = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    let hdr = |desc: &D3D12_RESOURCE_DESC| {
        desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
            && (desc.Flags & writable).0 != 0
            && matches!(
                desc.Format,
                DXGI_FORMAT_R11G11B10_FLOAT | DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R32G32B32A32_FLOAT
            )
    };
    shared != 0 && (shared < bytes_a || shared < bytes_b) && a.Format != b.Format && hdr(a) && hdr(b)
}

/// Maximum host byte overlap allowed between two alias-pool members that share `common`
/// console bytes, scaled to the smaller of each member's host size fraction.
fn allowed_overlap(common: u64, bytes_a: u64, size_a: u64, bytes_b: u64, size_b: u64) -> u64 {
    let scaled = |bytes: u64, size: u64| {
        (common.min(bytes) as u128 * size as u128 / bytes.max(1) as u128) as u64
    };
    scaled(bytes_a, size_a).min(scaled(bytes_b, size_b))
}

#[cfg(test)]
mod overlap_tests {
    use super::{allowed_overlap, incompatible_hdr_float_alias};

    #[test]
    fn incompatible_hdr_tiles_are_only_separated_on_partial_writable_aliases() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let half = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let full = D3D12_RESOURCE_DESC {
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..half
        };
        let readonly = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..full };
        let volume = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D, ..full };
        assert!(incompatible_hdr_float_alias((&half, 4), (&full, 2), 2));
        assert!(incompatible_hdr_float_alias((&full, 2), (&half, 4), 2));
        assert!(!incompatible_hdr_float_alias((&half, 4), (&full, 4), 4));
        assert!(!incompatible_hdr_float_alias((&half, 4), (&half, 2), 2));
        assert!(!incompatible_hdr_float_alias((&half, 4), (&readonly, 2), 2));
        assert!(!incompatible_hdr_float_alias((&half, 4), (&volume, 2), 2));
        assert!(!incompatible_hdr_float_alias((&half, 4), (&full, 2), 0));
    }

    #[test]
    fn allowed_overlap_scales_common_console_bytes_to_host_size() {
        // 1 MiB shared out of a 4 MiB (host 4 MiB) and 2 MiB (host 3 MiB) member -> min(1 MiB, 1.5 MiB) = 1 MiB.
        assert_eq!(allowed_overlap(1 << 20, 4 << 20, 4 << 20, 2 << 20, 3 << 20), 1 << 20);
        // Zero common bytes allows zero host overlap even if pages touch.
        assert_eq!(allowed_overlap(0, 4 << 20, 4 << 20, 2 << 20, 2 << 20), 0);
        // Full overlap caps at the smaller member's host size.
        assert_eq!(allowed_overlap(2 << 20, 4 << 20, 4 << 20, 2 << 20, 2 << 20), 2 << 20);
    }
}

#[cfg(test)]
mod residency_tests {
    use super::alias_pool_high;

    #[test]
    fn the_alias_pool_is_kept_at_high_priority_unless_turned_off() {
        assert!(alias_pool_high(None, None));
        for on in ["", "1", "on", "true", "yes", "maybe", " 1 "] {
            assert!(alias_pool_high(None, Some(on)), "{on:?} should keep the alias pool's priority");
            assert!(alias_pool_high(Some(on), None), "{on:?} should keep the alias pool's priority");
        }
        for off in ["0", "off", "OFF", "false", "No", " 0 ", "0\r\n"] {
            assert!(!alias_pool_high(None, Some(off)), "{off:?} should leave the alias pool's priority alone");
            assert!(!alias_pool_high(Some(off), None), "{off:?} should leave every priority alone");
        }
    }
}
