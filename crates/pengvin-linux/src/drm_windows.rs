use std::collections::HashMap;
use std::ffi::c_void;

#[derive(Clone, Copy, Debug, Default)]
pub struct AmdgpuDeviceInfo {
    pub device_id: u32,
    pub family: u32,
    pub external_rev: u32,
    pub chip_rev: u32,
    pub pci_revision_id: u32,
    pub num_shader_engines: u32,
    pub num_cu_per_sh: u32,
    pub virtual_address_offset: u64,
    pub virtual_address_max: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Adapter {
    handle: u32,
    luid: [u32; 2],
    sources: u32,
    present_moves: u32,
}

/// `D3DKMT_ENUMADAPTERS`.
#[repr(C)]
struct Adapters {
    count: u32,
    list: [Adapter; 16],
}

/// `D3DKMT_QUERYADAPTERINFO`.
#[repr(C)]
struct Query {
    adapter: u32,
    kind: u32,
    data: *mut c_void,
    size: u32,
}

/// `KMTQAITYPE_UMDRIVERPRIVATE`: what AMD's kernel driver tells the drivers above it.
const DRIVER_PRIVATE: u32 = 0;
/// `KMTQAITYPE_ADAPTERADDRESS`: bus, device, function.
const ADDRESS: u32 = 6;
/// Words of AMD's shorter answer (the size asked for picks the answer), and where it names the chip, as in Mesa's
/// `radv_wddm2_umd_basic_props`.
const BASIC: usize = 3008 / 4;
const DEVICE_ID: usize = 2444 / 4;
const FAMILY: usize = DEVICE_ID + 1;
const EXTERNAL_REV: usize = DEVICE_ID + 2;

#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTEnumAdapters(adapters: *mut Adapters) -> i32;
    fn D3DKMTQueryAdapterInfo(query: *const Query) -> i32;
    fn D3DKMTCloseAdapter(adapter: *const u32) -> i32;
}

fn ask<const N: usize>(adapter: u32, kind: u32) -> Option<[u32; N]> {
    let mut words = [0u32; N];
    let query = Query { adapter, kind, data: words.as_mut_ptr().cast(), size: size_of_val(&words) as u32 };
    // SAFETY: the call writes at most `size` bytes into `words`.
    (unsafe { D3DKMTQueryAdapterInfo(&query) } >= 0).then_some(words)
}

/// The card in the PCI slot `DDDD:BB:DD.F`, asked of AMD's kernel driver; `None` for another maker's.
pub fn amdgpu_device_info_at_pci(pci_slot: &str) -> Option<AmdgpuDeviceInfo> {
    let mut found = Adapters {
        count: 0,
        list: [Adapter { handle: 0, luid: [0; 2], sources: 0, present_moves: 0 }; 16],
    };
    // SAFETY: a writable `D3DKMT_ENUMADAPTERS`; each handle it gives is closed below.
    if unsafe { D3DKMTEnumAdapters(&mut found) } < 0 {
        return None;
    }
    let mut info = None;
    for adapter in &found.list[..(found.count as usize).min(16)] {
        if info.is_none()
            && let Some([bus, device, function]) = ask(adapter.handle, ADDRESS)
            && pci_slot.split_once(':').is_some_and(|(_, at)| at == format!("{bus:02x}:{device:02x}.{function:x}"))
        {
            info = ask::<BASIC>(adapter.handle, DRIVER_PRIVATE).filter(|w| w[FAMILY] != 0).map(|w| AmdgpuDeviceInfo {
                device_id: w[DEVICE_ID],
                family: w[FAMILY],
                external_rev: w[EXTERNAL_REV],
                ..Default::default()
            });
        }
        // SAFETY: a handle from the list, closed once.
        unsafe { D3DKMTCloseAdapter(&adapter.handle) };
    }
    info
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveMode {
    pub width: u16,
    pub height: u16,
    pub refresh_hz: u32,
    pub clock_khz: u32,
}

#[derive(Clone, Debug, Default)]
pub struct ConnectorInfo {
    /// Only read for Nouveau, which Windows does not have.
    pub mode: Option<ActiveMode>,
    pub vendor_id: Option<u16>,
    pub name: String,
    pub display_name: Option<String>,
    pub width_mm: u32,
    pub height_mm: u32,
    pub refresh_hz: Option<u32>,
    pub vrr_capable: Option<bool>,
}

pub fn parse_edid_monitor_name(_edid: &[u8]) -> Option<String> {
    None
}

pub fn connector_display_names() -> HashMap<String, String> {
    HashMap::new()
}

pub fn connected_connectors() -> Vec<ConnectorInfo> {
    Vec::new()
}

/// Linux asks amdgpu whether the card's memory is the system's; unknown here.
pub fn amdgpu_shares_ram_at_pci(_pci_slot: &str) -> Option<bool> {
    None
}

/// The patched Nouveau module's facts: there is none here.
pub fn nouveau_keep_page_tables(_fd: crate::BackingHandle) -> bool {
    false
}

pub fn nouveau_keep_ram_in_l2(_fd: crate::BackingHandle) -> bool {
    false
}

pub fn nouveau_reused_bytes(_fd: crate::BackingHandle) -> Option<u64> {
    None
}

pub fn nouveau_stray_bytes(_fd: crate::BackingHandle) -> Option<u64> {
    None
}

pub fn nouveau_page_bytes(_fd: crate::BackingHandle) -> Option<[u64; 3]> {
    None
}
