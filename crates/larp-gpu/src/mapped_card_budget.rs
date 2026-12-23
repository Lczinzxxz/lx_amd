//! Optional budget for D3D12 resources in CPU-visible card memory.
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface};

static USED: AtomicU64 = AtomicU64::new(0);
static CONFIG: OnceLock<Config> = OnceLock::new();

#[derive(Clone, Copy)]
pub(crate) struct Config {
    pub(crate) enabled: bool,
    pub(crate) limit_bytes: Option<u64>,
}

/// Resolve both switches on the first allocation attempt, even if the gate is off or no backend is found.
pub(crate) fn config() -> Config {
    *CONFIG.get_or_init(|| Config {
        enabled: larp_core::switch::asked("LARP_GPU_UPLOAD").unwrap_or(true),
        limit_bytes: read_limit(),
    })
}

/// A status reader does not initialize configuration.
pub(crate) fn observed_config() -> Option<Config> {
    CONFIG.get().copied()
}

fn read_limit() -> Option<u64> {
    let option = std::env::var("LARP_GPU_UPLOAD_LIMIT_MIB").ok()?;
    let value = option.trim().parse::<u64>().ok().and_then(|n| n.checked_mul(1 << 20));
    if value.is_none() {
        tracing::warn!("LARP_GPU_UPLOAD_LIMIT_MIB must be a whole number of MiB");
    }
    value
}

struct Reservation {
    total: &'static AtomicU64,
    bytes: u64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.bytes != 0 {
            self.total.fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }
}

fn reserve(total: &'static AtomicU64, limit: u64, size: u64) -> Option<Reservation> {
    // Committed buffers and the CVV heaps are accounted in 64 KiB units.
    const ALIGNMENT: u64 = 64 << 10;
    let bytes = size.max(1).checked_add(ALIGNMENT - 1)? & !(ALIGNMENT - 1);
    total.fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
        used.checked_add(bytes).filter(|&needed| needed <= limit)
    }).ok()?;
    Some(Reservation { total, bytes })
}

/// Call before allocating. The resulting ticket returns bytes on allocation
/// failures or when the resource releases its last reference.
pub(crate) struct Ticket(Option<Reservation>);

/// Runs the placement check only after the gate and optional cap admit the request.
/// If the placement check declines, the reservation goes back immediately.
pub(crate) fn reserve_for_placement(size: u64, may_place: impl FnOnce() -> bool) -> Option<Ticket> {
    let config = config();
    if !config.enabled {
        return None;
    }
    reserve_with_limit(&USED, config.limit_bytes, size, may_place)
}

fn reserve_with_limit(
    total: &'static AtomicU64,
    limit: Option<u64>,
    size: u64,
    may_place: impl FnOnce() -> bool,
) -> Option<Ticket> {
    let reservation = match limit {
        Some(limit) => Some(reserve(total, limit, size)?),
        None => None,
    };
    may_place().then_some(Ticket(reservation))
}

impl Ticket {
    pub(crate) fn attach(self, resource: &ID3D12Resource) -> windows::core::Result<()> {
        let Some(bytes) = self.0 else { return Ok(()) };
        const KEY: GUID = GUID::from_u128(0x2582b6d1_8c89_4f75_8d22_94607d2f026b);
        let notice = Notice::interface(bytes);
        // SAFETY: the resource is live and this IUnknown remains owned
        // here until D3D12 takes its own reference. Errors reject the resource.
        unsafe { resource.SetPrivateDataInterface(&KEY, &notice) }
    }
}

#[repr(C)]
struct Notice {
    vtable: &'static IUnknown_Vtbl,
    refs: AtomicU32,
    _reservation: Reservation,
}

static VTABLE: IUnknown_Vtbl = IUnknown_Vtbl {
    QueryInterface: query,
    AddRef: retain,
    Release: release,
};

impl Notice {
    fn interface(reservation: Reservation) -> IUnknown {
        let notice = Box::new(Self { vtable: &VTABLE, refs: AtomicU32::new(1), _reservation: reservation });
        // SAFETY: repr(C), matching IUnknown vtable, and one transferred reference.
        unsafe { IUnknown::from_raw(Box::into_raw(notice).cast::<c_void>()) }
    }
}

unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return HRESULT(0x8000_4003_u32 as i32);
    }
    // SAFETY: COM supplies the interface and a writable out pointer.
    unsafe {
        *out = std::ptr::null_mut();
        if iid.as_ref() == Some(&IUnknown::IID) {
            retain(this);
            *out = this;
            return HRESULT(0);
        }
    }
    HRESULT(0x8000_4002_u32 as i32)
}

unsafe extern "system" fn retain(this: *mut c_void) -> u32 {
    // SAFETY: COM holds a live reference to our notice.
    unsafe { (*this.cast::<Notice>()).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    let ptr = this.cast::<Notice>();
    // SAFETY: Release is called once for every owned reference.
    let left = unsafe { (*ptr).refs.fetch_sub(1, Ordering::AcqRel) } - 1;
    if left == 0 {
        // SAFETY: the last owner frees the original allocation and returns the budget.
        drop(unsafe { Box::from_raw(ptr) });
    }
    left
}

#[test]
fn gpu_upload_budget_returns_room_at_the_last_reference() {
    static USED_TEST: AtomicU64 = AtomicU64::new(0);
    let one = 64 << 10;
    let notice = Notice::interface(reserve(&USED_TEST, one, 17).unwrap());
    let another = notice.clone();
    assert!(reserve(&USED_TEST, one, 1).is_none());
    drop(notice);
    assert!(reserve(&USED_TEST, one, 1).is_none());
    drop(another);
    assert!(reserve(&USED_TEST, one, 1).is_some());
    assert!(reserve(&USED_TEST, u64::MAX, u64::MAX).is_none());
}

#[test]
fn p79_reserves_gpu_upload_before_charging_placement() {
    static TOTAL: AtomicU64 = AtomicU64::new(0);
    const MIB: u64 = 1 << 20;
    let unexpected = || panic!("the placement check ran for a refused reservation");

    assert!(reserve_with_limit(&TOTAL, Some(0), MIB, unexpected).is_none());
    let held = reserve_with_limit(&TOTAL, Some(MIB), MIB, || true).unwrap();
    assert!(reserve_with_limit(&TOTAL, Some(MIB), MIB, unexpected).is_none());
    drop(held);

    assert!(reserve_with_limit(&TOTAL, Some(MIB), MIB, || {
        assert_eq!(TOTAL.load(Ordering::Acquire), MIB);
        false
    })
    .is_none());
    assert_eq!(TOTAL.load(Ordering::Acquire), 0);
    assert!(reserve_with_limit(&TOTAL, Some(MIB), MIB, || true).is_some());
    assert!(reserve_with_limit(&TOTAL, None, MIB, || true).is_some());
}
