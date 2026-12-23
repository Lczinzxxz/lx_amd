//! Opt-in dedicated heaps for render targets that would be committed.
//! A private direct queue initializes each target before it is published.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Foundation::{
    CloseHandle, E_FAIL, E_INVALIDARG, ERROR_TIMEOUT, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
    DXGI_FORMAT_R10G10B10A2_UNORM,
};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Error, GUID, HRESULT, Interface};

use crate::barriers;
use crate::host::Host;
use crate::hostmem::Pool;

pub(crate) const SWITCH: &str = "LARP_COMMITTED_RT_PLACED_TEST";

fn enabled(is_blackwell: bool) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let enabled = larp_core::switch::asked(SWITCH)
            .or_else(|| larp_core::switch::asked("LARP_PLACED_RT"))
            .unwrap_or(is_blackwell);
        tracing::info!(switch = SWITCH, enabled, "dedicated render-target heap experiment");
        enabled
    })
}

const FORMATS: [DXGI_FORMAT; 4] = [
    DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
    DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_R10G10B10A2_UNORM,
];

fn eligible(desc: &D3D12_RESOURCE_DESC, layout: u32) -> bool {
    let flags = desc.Flags;
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.SampleDesc.Count == 1
        && (flags & D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET).0 != 0
        && (flags & (D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS)).0 == 0
        && FORMATS.contains(&desc.Format)
        && can_restore_layout(D3D12_BARRIER_LAYOUT(layout as i32), flags)
}

fn can_restore_layout(layout: D3D12_BARRIER_LAYOUT, flags: D3D12_RESOURCE_FLAGS) -> bool {
    match layout {
        D3D12_BARRIER_LAYOUT_COMMON
        | D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COMMON
        | D3D12_BARRIER_LAYOUT_RENDER_TARGET
        | D3D12_BARRIER_LAYOUT_COPY_SOURCE
        | D3D12_BARRIER_LAYOUT_COPY_DEST
        | D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COPY_SOURCE
        | D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_COPY_DEST => true,
        D3D12_BARRIER_LAYOUT_GENERIC_READ
        | D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_GENERIC_READ
        | D3D12_BARRIER_LAYOUT_SHADER_RESOURCE
        | D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_SHADER_RESOURCE => (flags & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE).0 == 0,
        D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS | D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_UNORDERED_ACCESS => {
            (flags & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS).0 != 0
        }
        _ => false,
    }
}

fn heap_size(plain: (u64, u64), castable: Option<(u64, u64)>) -> Option<(u64, u64)> {
    let valid = |(size, alignment): (u64, u64)| size != 0 && size != u64::MAX && alignment.is_power_of_two();
    if !valid(plain) || castable.is_some_and(|info| !valid(info)) {
        return None;
    }
    let (size, alignment) = castable.map_or(plain, |(size, alignment)| (plain.0.max(size), plain.1.max(alignment)));
    let alignment = alignment.max(u64::from(D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT));
    Some((size.checked_next_multiple_of(alignment)?, alignment))
}

type Refused = (&'static str, Error);

fn at(step: &'static str) -> impl FnOnce(Error) -> Refused {
    move |error| (step, error)
}

struct Placed {
    texture: ID3D12Resource,
    heap: ID3D12Heap,
    size: u64,
}

fn place(
    device: &ID3D12Device10,
    plain: &D3D12_RESOURCE_DESC,
    desc: &D3D12_RESOURCE_DESC1,
    clear: Option<&[u32; 5]>,
    casts: &[u32],
    castable: Option<(u64, u64)>,
) -> Result<Placed, Refused> {
    // SAFETY: allocation info for one resource on this live device.
    let info = unsafe { device.GetResourceAllocationInfo(0, &[*plain]) };
    let (size, alignment) =
        heap_size((info.SizeInBytes, info.Alignment), castable).ok_or(("allocation size", E_INVALIDARG.into()))?;
    let desc_heap = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: alignment,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation with the device's allocation size and alignment.
    unsafe { device.CreateHeap(&desc_heap, &mut heap) }.map_err(at("CreateHeap"))?;
    let heap = heap.ok_or(("CreateHeap", E_FAIL.into()))?;
    let formats: Vec<_> = casts.iter().map(|&format| DXGI_FORMAT(format as i32)).collect();
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: offset zero in a live RT heap sized for the description and its
    // castable formats. The optional clear value has the same layout as in
    // resource::host_texture (format and four color components).
    unsafe {
        device.CreatePlacedResource2(
            &heap,
            0,
            desc,
            D3D12_BARRIER_LAYOUT_UNDEFINED,
            clear.map(|value| std::ptr::from_ref(value).cast()),
            (!formats.is_empty()).then_some(formats.as_slice()),
            &mut texture,
        )
    }
    .map_err(at("CreatePlacedResource2"))?;
    let texture = texture.ok_or(("CreatePlacedResource2", E_FAIL.into()))?;
    // A distinct key keeps dedicated resources out of poolheap::pooled.
    const HEAP_KEY: GUID = GUID::from_u128(0x8156_9552_310b_41d2_8548_0cd5_b621_8052);
    // SAFETY: a live resource and heap. The resource holds a COM reference
    // to the heap until its own last release.
    unsafe { texture.SetPrivateDataInterface(&HEAP_KEY, &heap) }.map_err(at("hold dedicated heap"))?;
    Ok(Placed { texture, heap, size })
}

static PLACED: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn make(
    host: &Host,
    device: &ID3D12Device10,
    plain: &D3D12_RESOURCE_DESC,
    desc: &D3D12_RESOURCE_DESC1,
    layout: u32,
    clear: Option<&[u32; 5]>,
    casts: &[u32],
) -> Option<ID3D12Resource> {
    if !enabled(host.is_nvidia_blackwell()) || !eligible(plain, layout) {
        return None;
    }
    let _zone = larp_tracy::zone!("host texture: dedicated render-target heap");
    let made: Result<Placed, Refused> = (|| {
        let mut state = INIT.lock().unwrap_or_else(|error| error.into_inner());
        if matches!(*state, Initializer::Disabled) {
            return Err(("initializer disabled", E_FAIL.into()));
        }
        let castable = if casts.is_empty() {
            None
        } else {
            Some(crate::poolheap::castable_info(host, plain, casts).ok_or(("castable allocation size", E_FAIL.into()))?)
        };
        let placed = place(device, plain, desc, clear, casts, castable)?;
        crate::hostmem::heap(Pool::Textures, &placed.heap);
        state.clear(&host.device, &placed.texture, layout)?;
        if let Some(priority) = crate::residency::for_texture_flags(plain.Flags.0 as u32) {
            crate::residency::set_heap(&host.device, &placed.heap, priority);
        }
        crate::host::name(&placed.heap, || format!("dedicated render-target heap {}x{}", plain.Width, plain.Height));
        Ok(placed)
    })();
    let texture = match made {
        Ok(placed) => {
            PLACED.fetch_add(1, Relaxed);
            BYTES.fetch_add(placed.size, Relaxed);
            Some(placed.texture)
        }
        Err((step, error)) => {
            if REFUSED.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(switch = SWITCH, step, %error, ?plain, layout, "dedicated render target refused, trying committed allocation");
            }
            None
        }
    };
    report();
    texture
}

fn report() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|error| error.into_inner());
    if last.is_some_and(|at| at.elapsed().as_secs() < 60) {
        return;
    }
    *last = Some(Instant::now());
    tracing::info!(
        switch = SWITCH,
        placed = PLACED.load(Relaxed),
        bytes = BYTES.load(Relaxed),
        refused = REFUSED.load(Relaxed),
        "dedicated render-target heap totals"
    );
}

const RTV_SLOTS: u32 = 16;
const WAIT_MS: u32 = 10_000;

enum Initializer {
    New,
    Ready(Init),
    Disabled,
}

static INIT: Mutex<Initializer> = Mutex::new(Initializer::New);

impl Initializer {
    fn clear(&mut self, device: &ID3D12Device, texture: &ID3D12Resource, layout: u32) -> Result<(), Refused> {
        // Only a fully completed initializer returns to Ready.
        let mut init = match std::mem::replace(self, Self::Disabled) {
            Self::New => Init::new(device).map_err(at("create initializer"))?,
            Self::Ready(init) => init,
            Self::Disabled => return Err(("initializer disabled", E_FAIL.into())),
        };
        match init.clear(device, texture, layout) {
            Ok(()) => {
                *self = Self::Ready(init);
                Ok(())
            }
            Err((step, error)) => {
                let in_flight = init.pending.is_some();
                if in_flight {
                    // An uncertain submission may still use its command
                    // allocator, RTVs, texture, heap and completion event.
                    std::mem::forget(init);
                }
                tracing::warn!(switch = SWITCH, step, %error, in_flight, "dedicated render-target initializer disabled");
                Err((step, error))
            }
        }
    }
}

struct Init {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList7,
    command: ID3D12CommandList,
    fence: ID3D12Fence,
    value: u64,
    rtvs: ID3D12DescriptorHeap,
    rtv_step: usize,
    pending: Option<ID3D12Resource>,
    event: HANDLE,
}

// SAFETY: The device objects and event can move between threads. INIT
// serializes all access to this initializer and its command allocator.
unsafe impl Send for Init {}

impl Drop for Init {
    fn drop(&mut self) {
        // SAFETY: this instance owns the event. Uncertain submissions
        // retain the initializer, so the event has no outstanding waits here.
        let _ = unsafe { CloseHandle(self.event) };
    }
}

impl Init {
    fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        let direct = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let rtv = D3D12_DESCRIPTOR_HEAP_TYPE_RTV;
        // SAFETY: plain creations on a live device. The initial list is
        // closed and the fence has no GPU work associated with it yet.
        unsafe {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(direct)?;
            let list: ID3D12GraphicsCommandList7 = device.CreateCommandList(
                0, direct, &allocator, None::<&ID3D12PipelineState>,
            )?;
            list.Close()?;
            let command = list.cast()?;
            Ok(Self {
                queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: direct, ..Default::default() })?,
                allocator,
                list,
                command,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                value: 0,
                rtvs: device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: rtv,
                    NumDescriptors: RTV_SLOTS,
                    ..Default::default()
                })?,
                rtv_step: device.GetDescriptorHandleIncrementSize(rtv) as usize,
                pending: None,
                event: CreateEventW(None, false, false, None)?,
            })
        }
    }

    fn finished(&self) -> windows::core::Result<()> {
        // SAFETY: a plain query on the initializer's fence.
        ensure_complete(unsafe { self.fence.GetCompletedValue() }, self.value)
    }

    fn clear(&mut self, device: &ID3D12Device, texture: &ID3D12Resource, layout: u32) -> Result<(), Refused> {
        self.finished().map_err(at("fence before reset"))?;
        let value = self.value.checked_add(1).filter(|&value| value != u64::MAX).ok_or(("fence value", E_FAIL.into()))?;
        // SAFETY: a live placed texture, not yet available to its callers.
        let desc = unsafe { texture.GetDesc() };
        let mips = mip_count(&desc);
        if !(1..=RTV_SLOTS).contains(&mips) || desc.DepthOrArraySize == 0 {
            return Err(("RTV count", E_INVALIDARG.into()));
        }
        // SAFETY: the last list's fence completed before resetting the
        // allocator or overwriting its RTV descriptors.
        unsafe {
            self.allocator.Reset().map_err(at("reset allocator"))?;
            self.list.Reset(&self.allocator, None::<&ID3D12PipelineState>).map_err(at("reset list"))?;
        }
        self.record_clears(device, texture, desc, mips, layout);
        // SAFETY: the list is ours and open.
        unsafe { self.list.Close() }.map_err(at("close list"))?;

        // From this point any error prevents publication and retains the
        // objects the GPU might still use, even if the signal itself fails.
        self.pending = Some(texture.clone());
        self.value = value;
        // SAFETY: a closed list and live fence on our queue.
        unsafe {
            self.queue.ExecuteCommandLists(&[Some(self.command.clone())]);
            self.queue.Signal(&self.fence, value).map_err(at("signal fence"))?;
            self.fence.SetEventOnCompletion(value, self.event).map_err(at("arm fence event"))?;
        }
        // SAFETY: our event and a bounded wait.
        let status = unsafe { WaitForSingleObject(self.event, WAIT_MS) };
        if status == WAIT_TIMEOUT {
            return Err(("initialization timeout", HRESULT::from_win32(ERROR_TIMEOUT.0).into()));
        }
        if status != WAIT_OBJECT_0 {
            return Err(("wait for fence", Error::from_thread()));
        }
        self.finished().map_err(at("fence after wait"))?;
        self.pending = None;
        Ok(())
    }

    fn record_clears(
        &self,
        device: &ID3D12Device,
        texture: &ID3D12Resource,
        desc: D3D12_RESOURCE_DESC,
        mips: u32,
        layout: u32,
    ) {
        let target = D3D12_BARRIER_LAYOUT_RENDER_TARGET.0 as u32;
        let sync = D3D12_BARRIER_SYNC_RENDER_TARGET.0 as u32;
        let access = D3D12_BARRIER_ACCESS_RENDER_TARGET.0 as u32;
        let mut discard = barriers::discard_whole(texture, target);
        discard.sync[1] = sync;
        discard.access[1] = access;
        barriers::record_known(&self.list, &[discard]);

        // SAFETY: a plain query of our CPU descriptor heap.
        let start = unsafe { self.rtvs.GetCPUDescriptorHandleForHeapStart() }.ptr;
        for mip in 0..mips {
            let handle = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + mip as usize * self.rtv_step };
            let view = D3D12_RENDER_TARGET_VIEW_DESC {
                Format: desc.Format,
                ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_RTV {
                        MipSlice: mip,
                        ArraySize: u32::from(desc.DepthOrArraySize),
                        ..Default::default()
                    },
                },
            };
            // SAFETY: one reserved RTV slot per mip, covering all its slices.
            unsafe {
                device.CreateRenderTargetView(texture, Some(&view), handle);
                self.list.ClearRenderTargetView(handle, &[0.0; 4], None);
            }
        }
        if layout != target {
            let restore = D3D12_TEXTURE_BARRIER {
                SyncBefore: D3D12_BARRIER_SYNC_RENDER_TARGET,
                SyncAfter: D3D12_BARRIER_SYNC_NONE,
                AccessBefore: D3D12_BARRIER_ACCESS_RENDER_TARGET,
                AccessAfter: D3D12_BARRIER_ACCESS_NO_ACCESS,
                LayoutBefore: D3D12_BARRIER_LAYOUT_RENDER_TARGET,
                LayoutAfter: D3D12_BARRIER_LAYOUT(layout as i32),
                // SAFETY: borrow the live resource without taking a COM
                // reference. The caller holds it through fence completion.
                pResource: unsafe { std::mem::transmute_copy(texture) },
                Subresources: D3D12_BARRIER_SUBRESOURCE_RANGE { IndexOrFirstMipLevel: u32::MAX, ..Default::default() },
                Flags: D3D12_TEXTURE_BARRIER_FLAG_NONE,
            };
            let group = D3D12_BARRIER_GROUP {
                Type: D3D12_BARRIER_TYPE_TEXTURE,
                NumBarriers: 1,
                Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: &restore },
            };
            // SAFETY: the resource and range are live and cover the cleared
            // render target, on our open direct list.
            unsafe { self.list.Barrier(&[group]) };
        }
    }
}

fn mip_count(desc: &D3D12_RESOURCE_DESC) -> u32 {
    if desc.MipLevels == 0 {
        u64::BITS - desc.Width.max(u64::from(desc.Height)).leading_zeros()
    } else {
        u32::from(desc.MipLevels)
    }
}

fn ensure_complete(completed: u64, sent: u64) -> windows::core::Result<()> {
    match completed {
        u64::MAX => Err(DXGI_ERROR_DEVICE_REMOVED.into()),
        value if value < sent => Err(E_FAIL.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
    };

    fn target(format: DXGI_FORMAT) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 64,
            Height: 32,
            DepthOrArraySize: 2,
            MipLevels: 3,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        }
    }

    #[test]
    fn placedrt_admits_only_supported_targets_and_layouts() {
        let common = D3D12_BARRIER_LAYOUT_COMMON.0 as u32;
        for format in FORMATS {
            assert!(eligible(&target(format), common));
        }
        let plain = target(FORMATS[0]);
        assert!(!eligible(&target(DXGI_FORMAT_R16G16B16A16_FLOAT), common));
        assert!(!eligible(&D3D12_RESOURCE_DESC { SampleDesc: DXGI_SAMPLE_DESC { Count: 4, Quality: 0 }, ..plain }, common));
        assert!(!eligible(&D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..plain }, common));
        assert!(!eligible(
            &D3D12_RESOURCE_DESC { Flags: plain.Flags | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS, ..plain },
            common,
        ));
        assert!(!eligible(&plain, D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COMMON.0 as u32));
        assert!(!eligible(&plain, D3D12_BARRIER_LAYOUT_UNDEFINED.0 as u32));
        let uav = D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS.0 as u32;
        assert!(!eligible(&plain, uav));
        assert!(eligible(&D3D12_RESOURCE_DESC { Flags: plain.Flags | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..plain }, uav));
    }

    #[test]
    fn placedrt_heap_respects_both_allocation_queries() {
        const K64: u64 = 64 << 10;
        assert_eq!(heap_size((128, 4096), None), Some((K64, K64)));
        assert_eq!(heap_size((K64, K64), Some((2 * K64 + 1, 4 * K64))), Some((4 * K64, 4 * K64)));
        assert!(heap_size((0, K64), None).is_none());
        assert!(heap_size((K64, 0), None).is_none());
        assert!(heap_size((K64, K64), Some((u64::MAX, K64))).is_none());
        assert!(heap_size((u64::MAX - 1, K64), None).is_none());
    }

    #[test]
    fn placedrt_mips_include_the_implicit_full_chain() {
        let desc = target(FORMATS[0]);
        assert_eq!(mip_count(&desc), 3);
        assert_eq!(mip_count(&D3D12_RESOURCE_DESC { MipLevels: 0, ..desc }), 7);
    }

    #[test]
    fn placedrt_fence_requires_the_value_and_rejects_removed_device() {
        assert!(ensure_complete(0, 0).is_ok());
        assert!(ensure_complete(7, 7).is_ok());
        assert!(ensure_complete(8, 7).is_ok());
        assert_eq!(ensure_complete(6, 7).unwrap_err().code(), E_FAIL);
        assert_eq!(ensure_complete(u64::MAX, 7).unwrap_err().code(), DXGI_ERROR_DEVICE_REMOVED);
    }

    fn isolated_device(hardware: bool) -> (ID3D12Device, bool, bool) {
        use std::ffi::CString;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        use windows::core::{IUnknown, PCSTR};

        let sdk = std::env::var("LARP_P60_TEST_AGILITY").ok();
        // SAFETY: standalone, process-local device and optional debug setup.
        unsafe {
            let adapter: Option<IUnknown> = if hardware {
                None
            } else {
                let dxgi: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("DXGI factory");
                let warp: IDXGIAdapter = dxgi.EnumWarpAdapter().expect("WARP adapter");
                Some(warp.cast().expect("WARP interface"))
            };
            let factory: Option<ID3D12DeviceFactory> = sdk.map(|path| {
                let version = std::env::var("LARP_P60_TEST_SDK_VERSION").ok().and_then(|value| value.parse().ok()).unwrap_or(620);
                let path = CString::new(format!("{}\\", path.trim_end_matches(['\\', '/']))).expect("SDK path");
                let mut config: Option<ID3D12SDKConfiguration1> = None;
                D3D12GetInterface(&CLSID_D3D12SDKConfiguration, &mut config).expect("Agility SDK configuration");
                config
                    .expect("SDK configuration")
                    .CreateDeviceFactory(version, PCSTR(path.as_ptr().cast()))
                    .expect("Agility device factory")
            });
            let debug: Option<ID3D12Debug> = if let Some(factory) = &factory {
                factory.GetConfigurationInterface(&CLSID_D3D12Debug).ok()
            } else {
                let mut debug = None;
                D3D12GetDebugInterface(&mut debug).ok().and(debug)
            };
            if let Some(debug) = &debug {
                debug.EnableDebugLayer();
            }
            let mut device = None;
            if let Some(factory) = &factory {
                factory.CreateDevice(adapter.as_ref(), D3D_FEATURE_LEVEL_12_0, &mut device)
            } else {
                D3D12CreateDevice(adapter.as_ref(), D3D_FEATURE_LEVEL_12_0, &mut device)
            }
            .expect("D3D12 device creation");
            (device.expect("D3D12 device"), debug.is_some(), factory.is_some())
        }
    }

    #[test]
    #[ignore = "isolated D3D12 test; run with LARP_COMMITTED_RT_PLACED_TEST=1"]
    fn placedrt_initializes_isolated_targets() {
        assert!(enabled(false), "enable the experiment for this test");
        let hardware = std::env::var_os("LARP_P60_TEST_HARDWARE").is_some();
        let (device, debug, agility) = isolated_device(hardware);
        let device10: ID3D12Device10 = device.cast().expect("enhanced barriers device");
        assert!(!debug || device.cast::<ID3D12InfoQueue>().is_ok());
        let messages: Option<ID3D12InfoQueue> = device.cast().ok();
        eprintln!("P60 isolated device: hardware={hardware}, Agility={agility}, D3D12 debug={debug}");

        let mut init = Initializer::New;
        for (index, format) in FORMATS.into_iter().enumerate() {
            let mut plain = target(format);
            if index % 2 == 0 {
                plain.DepthOrArraySize = 1;
            }
            let desc = D3D12_RESOURCE_DESC1 {
                Dimension: plain.Dimension,
                Width: plain.Width,
                Height: plain.Height,
                DepthOrArraySize: plain.DepthOrArraySize,
                MipLevels: plain.MipLevels,
                Format: plain.Format,
                SampleDesc: plain.SampleDesc,
                Flags: plain.Flags,
                ..Default::default()
            };
            let Placed { texture, heap, size } = place(&device10, &plain, &desc, None, &[], None).expect("dedicated heap");
            // SAFETY: a live heap.
            assert_eq!(unsafe { heap.GetDesc() }.SizeInBytes, size);
            assert!(!crate::poolheap::pooled(&texture));
            drop(heap);
            let layout = if index % 2 == 0 { D3D12_BARRIER_LAYOUT_COPY_SOURCE } else { D3D12_BARRIER_LAYOUT_RENDER_TARGET };
            init.clear(&device, &texture, layout.0 as u32).expect("discard, clear and fence");
            let Initializer::Ready(init) = &init else { panic!("initializer did not become ready") };
            assert_eq!(init.value, index as u64 + 1);
            assert!(init.pending.is_none());
            init.finished().expect("initialization complete before publication");
        }
        if let Some(messages) = messages {
            // SAFETY: process-local info queue. Back each message pointer
            // with a suitably aligned and sized allocation.
            unsafe {
                for index in 0..messages.GetNumStoredMessagesAllowedByRetrievalFilter() {
                    let mut bytes = 0;
                    messages.GetMessage(index, None, &mut bytes).expect("debug message size");
                    let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())];
                    let message = buffer.as_mut_ptr().cast::<D3D12_MESSAGE>();
                    messages.GetMessage(index, Some(message), &mut bytes).expect("debug message");
                    let message = &*message;
                    if matches!(message.Severity, D3D12_MESSAGE_SEVERITY_ERROR | D3D12_MESSAGE_SEVERITY_CORRUPTION) {
                        let description = std::ffi::CStr::from_ptr(message.pDescription.cast()).to_string_lossy();
                        panic!("D3D12 validation: {description}");
                    }
                }
            }
        }
    }
}
