//! Read-only DXGI and desktop facts for an explicitly requested recommendation.

#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_REMOTE, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1, IDXGIFactory6,
};
#[cfg(windows)]
use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterSource {
    Launcher,
    DxgiHighPerformance,
}

#[derive(Debug)]
pub struct Adapter {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub dedicated_bytes: u64,
    pub source: AdapterSource,
}

#[derive(Debug)]
pub enum Selection {
    Found(Adapter),
    LauncherUnverified,
    Unavailable,
}

#[derive(Debug)]
pub struct Desktop {
    pub adapter: Selection,
    pub primary_size: Option<[u32; 2]>,
}

/// Read the launcher's adapter if requested, otherwise the first hardware candidate in DXGI order.
/// Device creation can still reject that candidate when the renderer starts.
#[cfg(windows)]
pub fn detect() -> Desktop {
    Desktop {
        adapter: adapter(),
        primary_size: primary_size(),
    }
}

/// Whether the card the host will pick (as [`detect`] finds it, read before the host's device is
/// made) is an RX 9000 card (RDNA 4: device ids 0x75xx): the title's recording threads are set
/// before there is a host.
#[cfg(windows)]
pub fn first_card_is_rdna4() -> bool {
    matches!(adapter(), Selection::Found(a) if a.vendor_id == 0x1002 && a.device_id & 0xFF00 == 0x7500)
}

#[cfg(not(windows))]
pub fn first_card_is_rdna4() -> bool {
    false
}

#[cfg(windows)]
fn adapter() -> Selection {
    let launcher_named = std::env::var_os("LX_DXR_ADAPTER")
        .is_some_and(|name| !name.to_string_lossy().trim().is_empty());
    if launcher_named {
        return crate::host::lx_adapter()
            .ok()
            .flatten()
            .and_then(|adapter| read_adapter(&adapter, AdapterSource::Launcher))
            .map_or(Selection::LauncherUnverified, Selection::Found);
    }
    high_performance_candidate().map_or(Selection::Unavailable, Selection::Found)
}

#[cfg(windows)]
fn high_performance_candidate() -> Option<Adapter> {
    // SAFETY: creates a DXGI factory for enumeration only.
    let factory = unsafe { CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok()?;
    for index in 0.. {
        // SAFETY: reads the next adapter from the live factory.
        let adapter = unsafe {
            factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
        }
        .ok()?;
        if let Some(info) = read_adapter(&adapter, AdapterSource::DxgiHighPerformance) {
            return Some(info);
        }
    }
    None
}

#[cfg(windows)]
fn read_adapter(adapter: &IDXGIAdapter1, source: AdapterSource) -> Option<Adapter> {
    // SAFETY: reads the description of the live adapter.
    let desc = unsafe { adapter.GetDesc1() }.ok()?;
    hardware_adapter(&desc, source)
}

#[cfg(windows)]
fn hardware_adapter(desc: &DXGI_ADAPTER_DESC1, source: AdapterSource) -> Option<Adapter> {
    let skip = (DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0) as u32;
    if desc.Flags & skip != 0 {
        return None;
    }
    let end = desc.Description.iter().position(|&unit| unit == 0).unwrap_or(desc.Description.len());
    let name = String::from_utf16_lossy(&desc.Description[..end]).trim().to_owned();
    Some(Adapter {
        name,
        vendor_id: desc.VendorId,
        device_id: desc.DeviceId,
        dedicated_bytes: desc.DedicatedVideoMemory as u64,
        source,
    })
}

#[cfg(windows)]
fn primary_size() -> Option<[u32; 2]> {
    // SAFETY: DEVMODEW is a plain C structure. The query fills the buffer after receiving its size.
    let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
    mode.dmSize = size_of::<DEVMODEW>() as u16;
    // SAFETY: null requests the primary display and the output buffer lives through the call.
    let read = unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) };
    (read != 0 && mode.dmPelsWidth != 0 && mode.dmPelsHeight != 0)
        .then_some([mode.dmPelsWidth, mode.dmPelsHeight])
}

#[cfg(not(windows))]
pub fn detect() -> Desktop {
    Desktop { adapter: Selection::Unavailable, primary_size: None }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn recommend_probe_uses_dedicated_memory_and_skips_nonlocal_adapters() {
        let mut desc = DXGI_ADAPTER_DESC1 {
            VendorId: 0x1002,
            DeviceId: 0x7480,
            DedicatedVideoMemory: 8 << 30,
            SharedSystemMemory: 16 << 30,
            ..Default::default()
        };
        let name: Vec<_> = "AMD Radeon RX 7600".encode_utf16().collect();
        desc.Description[..name.len()].copy_from_slice(&name);

        let adapter = hardware_adapter(&desc, AdapterSource::Launcher).unwrap();
        assert_eq!(adapter.name, "AMD Radeon RX 7600");
        assert_eq!(adapter.dedicated_bytes, 8 << 30);
        assert_eq!(adapter.source, AdapterSource::Launcher);

        for flag in [DXGI_ADAPTER_FLAG_REMOTE, DXGI_ADAPTER_FLAG_SOFTWARE] {
            desc.Flags = flag.0 as u32;
            assert!(hardware_adapter(&desc, AdapterSource::DxgiHighPerformance).is_none());
        }
    }
}
