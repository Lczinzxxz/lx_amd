use super::*;
use larp_formats::texture::Desc;
use windows::Win32::Graphics::Dxgi::Common::*;

fn layout(swizzle: Swizzle, width: u32, height: u32, bytes: u32, mips: u32) -> Layout {
    Layout::new(&Desc {
        dimension: Dimension::Tex2d,
        width,
        height,
        depth: 1,
        mips,
        element_bytes: bytes,
        block: 4,
        samples: 1,
        swizzle,
    })
    .unwrap()
}

#[test]
fn plan_checks_source_footprint_and_supported_layouts() {
    let layout_of = |swizzle| layout(swizzle, 512, 512, 8, 4);
    let supported = layout_of(Swizzle::SW_64KB_S);
    let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: 512,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: DXGI_FORMAT_BC1_UNORM,
            Width: 512,
            Height: 512,
            Depth: 1,
            RowPitch: 1024,
        },
    };
    let bytes = supported.alignment as usize * 2;
    let plan = Plan::new(&supported, 0, footprint, bytes).unwrap();
    assert_eq!(plan.input_bytes, bytes);
    assert_eq!(plan.footprint.Offset, 0);
    assert!(Plan::new(&supported, 0, footprint, bytes - 1).is_none());
    assert!(Plan::new(&supported, 3, footprint, bytes).is_none());
    assert!(Plan::new(&supported, 4, footprint, bytes).is_none());
    for swizzle in [Swizzle::LINEAR, Swizzle::SW_64KB_S_X] {
        assert!(Plan::new(&layout_of(swizzle), 0, footprint, bytes).is_none());
    }
    let array = Layout::new(&Desc { depth: 2, ..supported.desc }).unwrap();
    assert!(Plan::new(&array, 0, footprint, bytes).is_none());
    let small = layout(Swizzle::SW_64KB_S, 128, 128, 8, 1);
    let small_footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Width: 128, Height: 128, RowPitch: 256, ..footprint.Footprint
        },
        ..footprint
    };
    assert!(Plan::new(&small, 0, small_footprint, small.size as usize).is_none());
    for f in [
        D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_BC7_UNORM, ..footprint.Footprint },
        D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R8_UNORM, ..footprint.Footprint },
        D3D12_SUBRESOURCE_FOOTPRINT { Width: 508, ..footprint.Footprint },
        D3D12_SUBRESOURCE_FOOTPRINT { Depth: 2, ..footprint.Footprint },
        D3D12_SUBRESOURCE_FOOTPRINT { RowPitch: 768, ..footprint.Footprint },
        D3D12_SUBRESOURCE_FOOTPRINT { RowPitch: 1025, ..footprint.Footprint },
        D3D12_SUBRESOURCE_FOOTPRINT { RowPitch: 256 * 1024, ..footprint.Footprint },
    ] {
        assert!(Plan::new(&supported, 0, D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Footprint: f, ..footprint
        }, bytes).is_none());
    }
}

#[test]
#[ignore = "requires a D3D12 device and the debug layer"]
fn gpu_copies_the_same_bc_bytes_as_cpu() {
    use crate::host::transition;
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::core::Interface;

    fn resource(
        device: &ID3D12Device,
        heap_type: D3D12_HEAP_TYPE,
        desc: &D3D12_RESOURCE_DESC,
        state: D3D12_RESOURCE_STATES,
    ) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES { Type: heap_type, ..Default::default() };
        let mut out = None;
        // SAFETY: valid descriptions and one COM result.
        unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut out) }
            .expect("create test resource");
        out.expect("resource")
    }

    fn buffer(
        device: &ID3D12Device,
        heap: D3D12_HEAP_TYPE,
        bytes: u64,
        flags: D3D12_RESOURCE_FLAGS,
        state: D3D12_RESOURCE_STATES,
    ) -> ID3D12Resource {
        resource(device, heap, &D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        }, state)
    }

    struct Check {
        _source: ID3D12Resource,
        _texture: ID3D12Resource,
        readback: ID3D12Resource,
        bytes: usize,
        pitch: usize,
        row_bytes: usize,
        expected: Vec<u8>,
    }

    // SAFETY: the list, scratch and each Check's resources live through the
    // fence. All mapped ranges use the resource's allocation for that case.
    unsafe {
        let mut debug: Option<ID3D12Debug> = None;
        D3D12GetDebugInterface(&mut debug).expect("D3D12 debug layer");
        debug.unwrap().EnableDebugLayer();
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("D3D12 device");
        let device = device.unwrap();
        let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(device.GetAdapterLuid()).unwrap();
        let desc = adapter.GetDesc1().unwrap();
        let end = desc.Description.iter().position(|&ch| ch == 0).unwrap_or(desc.Description.len());
        eprintln!(
            "BC detile on {}, native fp16: {:?}",
            String::from_utf16_lossy(&desc.Description[..end]),
            crate::host::native_16bit_supported(&device)
        );
        let messages: ID3D12InfoQueue = device.cast().unwrap();
        messages.ClearStoredMessages();
        let scratch = buffer(&device, D3D12_HEAP_TYPE_DEFAULT, SCRATCH_BYTES,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        let pass = make_pass(&device, scratch).unwrap();
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default()
        }).unwrap();
        let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();

        let mut checks = Vec::new();
        let mut seed = 0x51be_a8c3_u32;
        for (swizzle, w, h, bpe, mips, mip, format) in [
            (Swizzle::SW_256B_S, 512, 512, 8, 1, 0, DXGI_FORMAT_BC1_UNORM),
            (Swizzle::SW_256B_D, 512, 512, 16, 1, 0, DXGI_FORMAT_BC3_UNORM),
            (Swizzle::SW_4KB_S, 388, 260, 16, 1, 0, DXGI_FORMAT_BC6H_UF16),
            (Swizzle::SW_4KB_D, 512, 512, 8, 1, 0, DXGI_FORMAT_BC4_UNORM),
            (Swizzle::SW_64KB_S, 1028, 532, 16, 1, 0, DXGI_FORMAT_BC5_UNORM),
            (Swizzle::SW_64KB_D, 1544, 1056, 8, 4, 1, DXGI_FORMAT_BC1_UNORM),
            (Swizzle::SW_64KB_S, 4096, 4096, 16, 1, 0, DXGI_FORMAT_BC7_UNORM),
        ] {
            let layout = layout(swizzle, w, h, bpe, mips);
            let m = &layout.mips[mip as usize];
            let texture_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(w),
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: mips as u16,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                ..Default::default()
            };
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut bytes = 0;
            device.GetCopyableFootprints(&texture_desc, mip, 1, 0,
                Some(&mut footprint), None, None, Some(&mut bytes));
            let texture = resource(&device, D3D12_HEAP_TYPE_DEFAULT, &texture_desc,
                D3D12_RESOURCE_STATE_COPY_DEST);
            let base = layout.offset(mip, 0, 0, 0).unwrap();
            let plan = Plan::new(&layout, mip, footprint, (layout.size - base) as usize)
                .expect("eligible test layout");
            let raw = buffer(&device, D3D12_HEAP_TYPE_UPLOAD, 512 + plan.input_bytes as u64,
                D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
            let readback = buffer(&device, D3D12_HEAP_TYPE_READBACK, bytes,
                D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            let mut tiled = vec![0; layout.size as usize];
            for byte in &mut tiled {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                *byte = seed as u8;
            }
            let mut ptr = std::ptr::null_mut();
            raw.Map(0, None, Some(&mut ptr)).unwrap();
            std::ptr::copy_nonoverlapping(tiled.as_ptr().add(base as usize), ptr.cast::<u8>().add(512), plan.input_bytes);
            raw.Unmap(0, None);

            let row_bytes = m.width as usize * bpe as usize;
            let mut expected = vec![0; row_bytes * m.height as usize];
            layout.detile(&tiled, mip, 0, &mut expected, row_bytes, 0).unwrap();
            pass.record(&list, &plan, &raw, 512, &texture, mip);
            list.ResourceBarrier(&[transition(&texture, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: mip },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&readback),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            checks.push(Check {
                _source: raw, _texture: texture, readback,
                bytes: bytes as usize, pitch: footprint.Footprint.RowPitch as usize, row_bytes, expected
            });
        }
        // Reuse the same scratch for every dispatch before a single fence.
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let event = CreateEventW(None, false, false, None).unwrap();
        queue.Signal(&fence, 1).unwrap();
        fence.SetEventOnCompletion(1, event).unwrap();
        let waited = WaitForSingleObject(event, 10_000);
        CloseHandle(event).unwrap();
        assert_eq!(waited, WAIT_OBJECT_0, "wait for the synthetic compute and copies");

        for (case, check) in checks.iter().enumerate() {
            let mut ptr = std::ptr::null_mut();
            check.readback.Map(0, None, Some(&mut ptr)).unwrap();
            let readback = std::slice::from_raw_parts(ptr.cast::<u8>(), check.bytes);
            for (row, expected) in check.expected.chunks_exact(check.row_bytes).enumerate() {
                let at = row * check.pitch;
                assert_eq!(&readback[at..at + check.row_bytes], expected, "case {case}, row {row}");
            }
            check.readback.Unmap(0, None);
        }

        let mut errors = Vec::new();
        for i in 0..messages.GetNumStoredMessages() {
            let mut size = 0;
            messages.GetMessage(i, None, &mut size).unwrap();
            if size == 0 { continue; }
            let mut storage = vec![0u64; size.div_ceil(8)];
            let msg = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
            messages.GetMessage(i, Some(msg), &mut size).unwrap();
            if matches!((*msg).Severity, D3D12_MESSAGE_SEVERITY_ERROR | D3D12_MESSAGE_SEVERITY_CORRUPTION) {
                let description = std::ffi::CStr::from_ptr((*msg).pDescription.cast());
                errors.push(description.to_string_lossy().into_owned());
            }
        }
        assert!(errors.is_empty(), "{errors:?}");
        eprintln!("{} BC footprints matched CPU bytes", checks.len());
    }
}
