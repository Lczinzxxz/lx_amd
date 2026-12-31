//! Direct3D 12 overlay drawing, with every COM vtable, GUID and struct defined by hand (no `windows` crate).
//!
//! Layout of this file:
//!  1. the pure section (no Windows dependency, host-tested): `Mode`, `RenderError`, pitch/alignment math,
//!     dirty-rect to box conversion, the upload decision, `FrameRing`, backbuffer format mapping;
//!  2. `#[cfg(windows)] mod win`: the `Overlay` itself (all D3D12/DXGI calls).
//!
//! Threading: `Overlay` is `Send` (it holds raw COM pointers) but not `Sync`. It must only be used from the
//! Present thread, behind the hook's own guard (one process-wide try_lock: a second concurrent Present skips the
//! overlay for that frame). Nothing here is global; the host owns the struct.
//!
//! Colour choice: the pixel shader outputs the canvas texel unchanged (premultiplied, no sRGB conversion in or
//! out) and the render target view is always the plain UNORM view of the backbuffer (R8G8B8A8_UNORM,
//! B8G8R8A8_UNORM, R10G10B10A2_UNORM, or their TYPELESS parents). The UI canvas is authored in display (gamma
//! encoded) values and the game's own composited image is in the same space, so blending in the raw encoded
//! values is what the game's other overlays do. _SRGB views are not used and _SRGB backbuffers are refused.
//! HDR (float or PQ) backbuffers are refused too: an SDR UI would be shown wrongly.
//!
//! Upload design: one persistently mapped UPLOAD buffer that mirrors the texture layout (row pitch aligned to
//! 256, size aligned to 512, footprint offset 0), so `CopyTextureRegion` with a `D3D12_BOX` copies exactly the
//! dirty rectangles and the destination x/y equal the box left/top. The buffer is rewritten only after the
//! fence of its previous copy completed; if it is still in flight the frame is not uploaded and the overlay asks
//! (`take_full_request`) for a full re-publication, so no pixel is ever lost.
#![cfg_attr(not(windows), allow(dead_code))]

pub use pure::*;

// ======================================================================================================
// 1. Pure section
// ======================================================================================================
mod pure {
    use cac_render::{DirtySet, Rect, MAX_RECTS};
    use core::fmt;

    pub use cac_render::Mode;

    #[derive(Debug)]
    pub enum RenderError {
        /// A COM call returned a failing HRESULT (`what` names the call).
        Call { what: &'static str, hr: i32 },
        /// DXGI_ERROR_DEVICE_REMOVED / RESET / HUNG: fatal, the overlay disables itself.
        DeviceLost { what: &'static str, hr: i32 },
        /// Backbuffer format (DXGI_FORMAT value) is not one of the supported UNORM formats: fatal.
        UnsupportedFormat(u32),
        /// d3dcompiler_47 / d3d12 entry points missing or HLSL compile / root signature serialisation failed: fatal.
        Shader(String),
        /// A null or unusable argument or a missing interface (`what` names it).
        Unavailable(&'static str),
    }

    impl RenderError {
        /// Fatal errors disable the overlay permanently (it logs once and later calls return Ok without drawing).
        pub fn is_fatal(&self) -> bool {
            matches!(self, RenderError::DeviceLost { .. } | RenderError::UnsupportedFormat(_) | RenderError::Shader(_))
        }
    }

    impl fmt::Display for RenderError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                RenderError::Call { what, hr } => write!(f, "{what} failed (hr={:#010x})", *hr as u32),
                RenderError::DeviceLost { what, hr } => write!(f, "device lost in {what} (hr={:#010x})", *hr as u32),
                RenderError::UnsupportedFormat(x) => write!(f, "unsupported backbuffer format {x}"),
                RenderError::Shader(s) => write!(f, "shader: {s}"),
                RenderError::Unavailable(w) => write!(f, "unavailable: {w}"),
            }
        }
    }

    impl std::error::Error for RenderError {}

    /// DXGI_FORMAT values.
    pub const FMT_R10G10B10A2_TYPELESS: u32 = 23;
    pub const FMT_R10G10B10A2_UNORM: u32 = 24;
    pub const FMT_R8G8B8A8_TYPELESS: u32 = 27;
    pub const FMT_R8G8B8A8_UNORM: u32 = 28;
    pub const FMT_B8G8R8A8_UNORM: u32 = 87;
    pub const FMT_B8G8R8A8_TYPELESS: u32 = 90;

    /// The UNORM view format to render with for a backbuffer format, or None when unsupported.
    pub fn rtv_format_for(backbuffer_format: u32) -> Option<u32> {
        match backbuffer_format {
            FMT_R8G8B8A8_UNORM | FMT_R8G8B8A8_TYPELESS => Some(FMT_R8G8B8A8_UNORM),
            FMT_B8G8R8A8_UNORM | FMT_B8G8R8A8_TYPELESS => Some(FMT_B8G8R8A8_UNORM),
            FMT_R10G10B10A2_UNORM | FMT_R10G10B10A2_TYPELESS => Some(FMT_R10G10B10A2_UNORM),
            _ => None,
        }
    }

    /// D3D12_TEXTURE_DATA_PITCH_ALIGNMENT and D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT.
    pub const PITCH_ALIGN: u64 = 256;
    pub const PLACEMENT_ALIGN: u64 = 512;
    pub const BYTES_PER_PIXEL: u64 = 4;

    /// Rounds `v` up to a multiple of `a` (`a` a power of two).
    pub const fn align_up(v: u64, a: u64) -> u64 {
        (v + a - 1) & !(a - 1)
    }

    /// Row pitch of the upload buffer for a texture `w` pixels wide (RGBA8).
    pub fn row_pitch(w: u32) -> u32 {
        align_up(w as u64 * BYTES_PER_PIXEL, PITCH_ALIGN) as u32
    }

    /// Size in bytes of the upload buffer mirroring a `w` x `h` RGBA8 texture.
    pub fn upload_buffer_size(w: u32, h: u32) -> u64 {
        align_up(row_pitch(w) as u64 * h as u64, PLACEMENT_ALIGN)
    }

    /// D3D12_BOX layout (front 0, back 1 for 2D).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[repr(C)]
    pub struct Box3 {
        pub left: u32,
        pub top: u32,
        pub front: u32,
        pub right: u32,
        pub bottom: u32,
        pub back: u32,
    }

    impl Box3 {
        pub const ZERO: Box3 = Box3 { left: 0, top: 0, front: 0, right: 0, bottom: 0, back: 1 };
        pub fn width(&self) -> u32 {
            self.right - self.left
        }
        pub fn height(&self) -> u32 {
            self.bottom - self.top
        }
    }

    /// A dirty rectangle as a box clamped to the `w` x `h` texture; None when nothing is left of it.
    pub fn rect_to_box(r: &Rect, w: u32, h: u32) -> Option<Box3> {
        let r = r.clamp_to(w, h);
        if r.is_empty() {
            return None;
        }
        Some(Box3 { left: r.x, top: r.y, front: 0, right: r.right(), bottom: r.bottom(), back: 1 })
    }

    pub fn full_box(w: u32, h: u32) -> Box3 {
        Box3 { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 }
    }

    /// Boxes to copy for a dirty set: the whole texture when `dirty.is_full()`, else each non-empty clamped
    /// rect. Returns how many entries of `out` are valid.
    pub fn dirty_boxes(dirty: &DirtySet, w: u32, h: u32, out: &mut [Box3; MAX_RECTS]) -> usize {
        if w == 0 || h == 0 {
            return 0;
        }
        if dirty.is_full() {
            out[0] = full_box(w, h);
            return 1;
        }
        let mut n = 0;
        for r in dirty.rects() {
            if let Some(b) = rect_to_box(r, w, h) {
                if n < MAX_RECTS {
                    out[n] = b;
                    n += 1;
                }
            }
        }
        n
    }

    /// What to do with the frame handed to `present` this time.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Upload {
        /// Frame size is not the texture/backbuffer size: ignore the frame (the UI is told the target size).
        Unusable,
        /// No pixels to copy (no frame, or an empty dirty set).
        Nothing,
        /// Copy the whole canvas: the texture is new / holds no complete image yet, or the frame says full.
        Full,
        /// Copy only the dirty rects.
        Partial,
    }

    /// The facts `plan_upload` decides on.
    #[derive(Clone, Copy, Debug)]
    pub struct UploadInputs {
        /// The texture holds a complete valid image already (false right after creation).
        pub tex_valid: bool,
        pub tex_size: (u32, u32),
        /// (w, h, dirty.is_full(), dirty.is_empty()) of the frame, None when `present` got no frame.
        pub frame: Option<(u32, u32, bool, bool)>,
    }

    /// When a full upload is needed: new/never-filled texture, texture and frame size differ is `Unusable`
    /// (the texture always has the backbuffer size, so a frame of another size is stale), frame dirty full.
    pub fn plan_upload(i: &UploadInputs) -> Upload {
        let Some((fw, fh, full, empty)) = i.frame else { return Upload::Nothing };
        if (fw, fh) != i.tex_size || fw == 0 || fh == 0 {
            return Upload::Unusable;
        }
        if !i.tex_valid || full {
            return Upload::Full;
        }
        if empty {
            return Upload::Nothing;
        }
        Upload::Partial
    }

    /// A ClearRenderTargetView rectangle (left, top, right, bottom) clamped to the backbuffer; None if empty.
    pub fn clamp_clear_rect(x: u32, y: u32, w: u32, h: u32, bw: u32, bh: u32) -> Option<[i32; 4]> {
        let l = x.min(bw);
        let t = y.min(bh);
        let r = x.saturating_add(w).min(bw);
        let b = y.saturating_add(h).min(bh);
        if r <= l || b <= t {
            return None;
        }
        Some([l as i32, t as i32, r as i32, b as i32])
    }

    /// Copies the pixels of `b` from a tightly packed RGBA source (`src_w` pixels per row) into a row-pitched
    /// destination. Rows outside either slice are skipped (never panics, never writes out of `dst`).
    pub fn copy_box_rows(src: &[u8], src_w: u32, dst: &mut [u8], pitch: u32, b: &Box3) {
        let bytes = b.width() as usize * 4;
        for y in b.top..b.bottom {
            let s = (y as usize * src_w as usize + b.left as usize) * 4;
            let d = y as usize * pitch as usize + b.left as usize * 4;
            if let (Some(sr), Some(dr)) = (src.get(s..s + bytes), dst.get_mut(d..d + bytes)) {
                dr.copy_from_slice(sr);
            }
        }
    }

    /// Ring bookkeeping for the per-frame command allocators. Each slot remembers the fence value its last
    /// submission signals; a slot may be reused only when the GPU's completed value reached it. `acquire` never
    /// waits: it returns None when the next slot is still in flight; the caller then waits (bounded) for `due`.
    #[derive(Clone, Copy, Debug)]
    pub struct FrameRing<const N: usize> {
        fence: [u64; N],
        next: usize,
    }

    impl<const N: usize> FrameRing<N> {
        pub const fn new() -> Self {
            FrameRing { fence: [0; N], next: 0 }
        }
        /// The slot to record into next, if the GPU is done with it. Does not advance (a skipped frame costs nothing).
        pub fn acquire(&self, fence_completed: u64) -> Option<usize> {
            (self.fence[self.next] <= fence_completed).then_some(self.next)
        }
        /// The fence value the next slot waits for.
        pub fn due(&self) -> u64 {
            self.fence[self.next]
        }
        /// Marks `slot` as submitted with `fence_value` and advances.
        pub fn commit(&mut self, slot: usize, fence_value: u64) {
            debug_assert!(slot == self.next && fence_value >= self.fence[slot]);
            self.fence[slot] = fence_value;
            self.next = (slot + 1) % N;
        }
        /// How many slots are still in flight.
        pub fn in_flight(&self, fence_completed: u64) -> usize {
            self.fence.iter().filter(|&&f| f > fence_completed).count()
        }
    }

    impl<const N: usize> Default for FrameRing<N> {
        fn default() -> Self {
            Self::new()
        }
    }

    /// Counters for logging.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct Stats {
        pub drawn: u64,
        pub skipped_ring_busy: u64,
        /// Presents that found the ring busy and waited for it (drawn afterwards unless `skipped_ring_busy` grew).
        pub ring_waits: u64,
        pub skipped_upload_busy: u64,
        pub full_uploads: u64,
        pub partial_uploads: u64,
        pub upload_bytes: u64,
        pub ignored_size_mismatch: u64,
    }
}

// ======================================================================================================
// 2. Direct3D 12 (Windows only)
// ======================================================================================================
#[cfg(windows)]
pub use win::Overlay;

#[cfg(windows)]
mod win {
    use super::pure::*;
    use cac_render::{Frame, MAX_RECTS};
    use core::ffi::c_void;
    use core::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    /// Frames in flight: allocators and RTV descriptors. DLSS frame generation (2x) presents twice per title frame and
    /// keeps more frames queued than the title alone: with 3 the ring was often still busy, and a busy ring was a frame
    /// shown without the menu (staxx 12-19: menu flashing with DLSS frame generation on, steady with it off).
    const N: usize = 8;
    /// How long a present waits for the oldest slot before it gives up and shows the frame without the menu.
    const RING_WAIT_MS: u32 = 8;
    /// Consecutive transient failures after which the overlay disables itself.
    const MAX_FAILS: u32 = 8;

    // ---- GUIDs (checked against the Windows SDK interface definitions) ----------------------------------
    #[repr(C)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }
    const fn g(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> Guid {
        Guid { d1, d2, d3, d4 }
    }
    static IID_DEVICE: Guid = g(0x189819f1, 0x1db6, 0x4b57, [0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7]);
    static IID_SWAPCHAIN3: Guid = g(0x94d99bdb, 0xf1f8, 0x4ab0, [0xb2, 0x36, 0x7d, 0xa0, 0x17, 0x0e, 0xda, 0xb1]);
    static IID_RESOURCE: Guid = g(0x696442be, 0xa72e, 0x4059, [0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad]);
    static IID_ALLOCATOR: Guid = g(0x6102dee4, 0xaf59, 0x4b09, [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24]);
    static IID_LIST: Guid = g(0x5b160d0f, 0xac1b, 0x4185, [0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55]);
    static IID_FENCE: Guid = g(0x0a753dcf, 0xc4d8, 0x4b91, [0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76]);
    static IID_HEAP: Guid = g(0x8efb471d, 0x616c, 0x4f49, [0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51]);
    static IID_ROOTSIG: Guid = g(0xc54a6b66, 0x72df, 0x4ee8, [0x8b, 0xe5, 0xa9, 0x46, 0xa1, 0x42, 0x92, 0x14]);
    static IID_PSO: Guid = g(0x765a30f3, 0xf624, 0x4c6f, [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45]);

    // ---- vtable slots (index = position in the full vtable incl. IUnknown, ID3D12Object, DeviceChild) ------
    const QI: usize = 0;
    const RELEASE: usize = 2;
    // IDXGISwapChain
    const SC_GETDEVICE: usize = 7;
    const SC_GETBUFFER: usize = 9;
    const SC_GETDESC: usize = 12;
    const SC3_GETCURRENTBACKBUFFERINDEX: usize = 36;
    // ID3D12Device
    const DEV_CREATE_ALLOCATOR: usize = 9;
    const DEV_CREATE_PSO: usize = 10;
    const DEV_CREATE_LIST: usize = 12;
    const DEV_CREATE_HEAP: usize = 14;
    const DEV_HANDLE_INCREMENT: usize = 15;
    const DEV_CREATE_ROOTSIG: usize = 16;
    const DEV_CREATE_SRV: usize = 18;
    const DEV_CREATE_RTV: usize = 20;
    const DEV_CREATE_COMMITTED: usize = 27;
    const DEV_CREATE_FENCE: usize = 36;
    // ID3D12CommandQueue
    const Q_EXECUTE: usize = 10;
    const Q_SIGNAL: usize = 14;
    // ID3D12CommandAllocator
    const ALLOC_RESET: usize = 8;
    // ID3D12Fence
    const FENCE_GETCOMPLETED: usize = 8;
    const FENCE_SETEVENT: usize = 9;
    // ID3D12Resource
    const RES_MAP: usize = 8;
    const RES_UNMAP: usize = 9;
    const RES_GETDESC: usize = 10;
    // ID3D12DescriptorHeap
    const HEAP_CPU_START: usize = 9;
    const HEAP_GPU_START: usize = 10;
    // ID3D12GraphicsCommandList
    const L_CLOSE: usize = 9;
    const L_RESET: usize = 10;
    const L_DRAW: usize = 12;
    const L_COPYTEX: usize = 16;
    const L_TOPOLOGY: usize = 20;
    const L_VIEWPORTS: usize = 21;
    const L_SCISSOR: usize = 22;
    const L_SETPSO: usize = 25;
    const L_BARRIER: usize = 26;
    const L_SETHEAPS: usize = 28;
    const L_SETROOTSIG: usize = 30;
    const L_SETROOTTABLE: usize = 32;
    const L_SETRT: usize = 46;
    const L_CLEARRTV: usize = 48;
    // ID3DBlob
    const BLOB_PTR: usize = 3;
    const BLOB_SIZE: usize = 4;

    // ---- enum values ------------------------------------------------------------------------------------
    const STATE_PRESENT: u32 = 0;
    const STATE_RENDER_TARGET: u32 = 4;
    const STATE_PIXEL_SHADER_RESOURCE: u32 = 0x80;
    const STATE_COPY_DEST: u32 = 0x400;
    const STATE_GENERIC_READ: u32 = 0xAC3;
    const HEAP_DEFAULT: u32 = 1;
    const HEAP_UPLOAD: u32 = 2;
    const DIM_BUFFER: u32 = 1;
    const DIM_TEXTURE2D: u32 = 3;
    const LAYOUT_ROW_MAJOR: u32 = 1;
    const ALL_SUBRESOURCES: u32 = 0xFFFF_FFFF;
    const COPY_SUBRESOURCE_INDEX: u32 = 0;
    const COPY_PLACED_FOOTPRINT: u32 = 1;
    const HRESULT_DEVICE_REMOVED: u32 = 0x887A_0005;
    const HRESULT_DEVICE_HUNG: u32 = 0x887A_0006;
    const HRESULT_DEVICE_RESET: u32 = 0x887A_0007;

    // ---- structs (C layout) ----------------------------------------------------------------------------
    #[repr(C)]
    struct HeapProps {
        ty: u32,
        cpu_page: u32,
        pool: u32,
        creation_node: u32,
        visible_node: u32,
    }
    #[repr(C)]
    struct ResDesc {
        dimension: u32,
        alignment: u64,
        width: u64,
        height: u32,
        depth_or_array: u16,
        mips: u16,
        format: u32,
        sample_count: u32,
        sample_quality: u32,
        layout: u32,
        flags: u32,
    }
    #[repr(C)]
    struct Range {
        begin: usize,
        end: usize,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Barrier {
        ty: u32, // 0 = transition
        flags: u32,
        resource: *mut c_void,
        subresource: u32,
        before: u32,
        after: u32,
    }
    #[repr(C)]
    struct CopyLoc {
        resource: *mut c_void,
        ty: u32,
        /// placed footprint offset, or the subresource index in the low 32 bits
        offset: u64,
        format: u32,
        width: u32,
        height: u32,
        depth: u32,
        row_pitch: u32,
    }
    #[repr(C)]
    struct RtvDesc {
        format: u32,
        view_dimension: u32, // 4 = TEXTURE2D
        mip_slice: u32,
        plane_slice: u32,
        _union_pad: [u32; 2], // the union is 16 bytes (D3D12_BUFFER_RTV is the largest)
    }
    #[repr(C)]
    struct HeapDesc {
        ty: u32,
        num: u32,
        flags: u32,
        node_mask: u32,
    }
    #[repr(C)]
    struct Viewport {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        min_depth: f32,
        max_depth: f32,
    }
    #[repr(C)]
    struct RectI {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[repr(C)]
    struct DescRange {
        ty: u32,
        num: u32,
        base_register: u32,
        space: u32,
        offset: u32,
    }
    #[repr(C)]
    struct TableParam {
        num_ranges: u32,
        ranges: *const DescRange,
    }
    #[repr(C)]
    struct RootParam {
        ty: u32,
        table: TableParam,
        visibility: u32,
    }
    #[repr(C)]
    struct StaticSampler {
        filter: u32,
        address_u: u32,
        address_v: u32,
        address_w: u32,
        mip_lod_bias: f32,
        max_anisotropy: u32,
        comparison: u32,
        border: u32,
        min_lod: f32,
        max_lod: f32,
        shader_register: u32,
        space: u32,
        visibility: u32,
    }
    #[repr(C)]
    struct RootSigDesc {
        num_params: u32,
        params: *const RootParam,
        num_samplers: u32,
        samplers: *const StaticSampler,
        flags: u32,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Bytecode {
        ptr: *const c_void,
        len: usize,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct StreamOutput {
        decl: *const c_void,
        num_entries: u32,
        strides: *const u32,
        num_strides: u32,
        rasterized: u32,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RtBlend {
        enable: i32,
        logic_enable: i32,
        src: u32,
        dst: u32,
        op: u32,
        src_alpha: u32,
        dst_alpha: u32,
        op_alpha: u32,
        logic_op: u32,
        write_mask: u8,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct BlendDesc {
        alpha_to_coverage: i32,
        independent: i32,
        rt: [RtBlend; 8],
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RasterDesc {
        fill: u32,
        cull: u32,
        front_ccw: i32,
        depth_bias: i32,
        depth_bias_clamp: f32,
        slope_bias: f32,
        depth_clip: i32,
        multisample: i32,
        aa_line: i32,
        forced_samples: u32,
        conservative: u32,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct StencilOp {
        fail: u32,
        depth_fail: u32,
        pass: u32,
        func: u32,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DepthDesc {
        depth_enable: i32,
        write_mask: u32,
        func: u32,
        stencil_enable: i32,
        stencil_read: u8,
        stencil_write: u8,
        front: StencilOp,
        back: StencilOp,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct InputLayout {
        elements: *const c_void,
        num: u32,
    }
    #[repr(C)]
    struct PsoDesc {
        root_sig: *mut c_void,
        vs: Bytecode,
        ps: Bytecode,
        ds: Bytecode,
        hs: Bytecode,
        gs: Bytecode,
        stream_output: StreamOutput,
        blend: BlendDesc,
        sample_mask: u32,
        raster: RasterDesc,
        depth: DepthDesc,
        input_layout: InputLayout,
        strip_cut: u32,
        topology_type: u32,
        num_rt: u32,
        rtv_formats: [u32; 8],
        dsv_format: u32,
        sample_count: u32,
        sample_quality: u32,
        node_mask: u32,
        cached: Bytecode,
        flags: u32,
    }

    // ---- vtable call helper ------------------------------------------------------------------------------
    #[inline(always)]
    unsafe fn slot(obj: *mut c_void, idx: usize) -> *const c_void {
        // SAFETY (callers): `obj` is a live COM interface pointer; its first word is the vtable pointer.
        *(*(obj as *const *const *const c_void)).add(idx)
    }

    /// `vcall!(obj, SLOT, (ArgTypes..) -> Ret; args..)`: calls a COM method through its vtable slot.
    macro_rules! vcall {
        ($obj:expr, $idx:expr, ($($t:ty),*) $(-> $r:ty)?; $($a:expr),*) => {{
            let o: *mut c_void = $obj;
            let f: unsafe extern "system" fn(*mut c_void $(, $t)*) $(-> $r)? = core::mem::transmute(slot(o, $idx));
            f(o $(, $a)*)
        }};
    }

    /// Owned COM reference (Release on drop). Null is allowed and ignored.
    struct Com(*mut c_void);
    impl Com {
        const fn null() -> Com {
            Com(null_mut())
        }
        fn ptr(&self) -> *mut c_void {
            self.0
        }
        fn is_null(&self) -> bool {
            self.0.is_null()
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: we own one reference to this interface.
                unsafe { vcall!(self.0, RELEASE, () -> u32;) };
                self.0 = null_mut();
            }
        }
    }

    fn check(hr: i32, what: &'static str) -> Result<(), RenderError> {
        if hr >= 0 {
            return Ok(());
        }
        match hr as u32 {
            HRESULT_DEVICE_REMOVED | HRESULT_DEVICE_HUNG | HRESULT_DEVICE_RESET => Err(RenderError::DeviceLost { what, hr }),
            _ => Err(RenderError::Call { what, hr }),
        }
    }

    unsafe fn create_com(what: &'static str, f: impl FnOnce(*mut *mut c_void) -> i32) -> Result<Com, RenderError> {
        let mut p: *mut c_void = null_mut();
        let hr = f(&mut p);
        let c = Com(p);
        check(hr, what)?;
        if c.is_null() {
            return Err(RenderError::Call { what, hr: 0 });
        }
        Ok(c)
    }

    // ---- shaders -----------------------------------------------------------------------------------------
    /// Fullscreen triangle from SV_VertexID (uv top-left origin), pixel shader = one point-sampled texel.
    /// The output is the texel as is: premultiplied, no colour space conversion.
    const HLSL: &str = "\
struct VSOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
VSOut vs_main(uint id : SV_VertexID) {
    VSOut o;
    float2 p = float2((id << 1) & 2, id & 2);
    o.pos = float4(p * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    o.uv = p;
    return o;
}
Texture2D tex : register(t0);
SamplerState smp : register(s0);
float4 ps_main(VSOut i) : SV_Target {
    return tex.Sample(smp, i.uv);
}
";

    type D3DCompileFn = unsafe extern "system" fn(
        *const c_void, usize, *const u8, *const c_void, *mut c_void, *const u8, *const u8, u32, u32, *mut *mut c_void, *mut *mut c_void,
    ) -> i32;
    type SerializeRootSigFn = unsafe extern "system" fn(*const RootSigDesc, u32, *mut *mut c_void, *mut *mut c_void) -> i32;

    struct ShaderSet {
        vs: Com,
        ps: Com,
        serialize: SerializeRootSigFn,
    }

    enum Shaders {
        NotTried,
        Ready(ShaderSet),
        Failed,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    unsafe fn blob_text(blob: &Com) -> String {
        if blob.is_null() {
            return String::new();
        }
        let p = vcall!(blob.ptr(), BLOB_PTR, () -> *const u8;);
        let n = vcall!(blob.ptr(), BLOB_SIZE, () -> usize;);
        if p.is_null() {
            return String::new();
        }
        String::from_utf8_lossy(core::slice::from_raw_parts(p, n)).trim().to_string()
    }

    /// Loads d3dcompiler_47.dll (LoadLibraryW + GetProcAddress, once) and compiles both shaders.
    unsafe fn compile_shaders() -> Result<ShaderSet, RenderError> {
        let d3dc = LoadLibraryW(wide("d3dcompiler_47.dll").as_ptr());
        if d3dc.is_null() {
            return Err(RenderError::Shader("d3dcompiler_47.dll could not be loaded".into()));
        }
        let Some(compile) = GetProcAddress(d3dc, b"D3DCompile\0".as_ptr()) else {
            return Err(RenderError::Shader("D3DCompile not exported".into()));
        };
        let compile: D3DCompileFn = core::mem::transmute(compile);
        let d3d12 = LoadLibraryW(wide("d3d12.dll").as_ptr());
        if d3d12.is_null() {
            return Err(RenderError::Shader("d3d12.dll could not be loaded".into()));
        }
        let Some(ser) = GetProcAddress(d3d12, b"D3D12SerializeRootSignature\0".as_ptr()) else {
            return Err(RenderError::Shader("D3D12SerializeRootSignature not exported".into()));
        };
        let serialize: SerializeRootSigFn = core::mem::transmute(ser);
        let one = |entry: &[u8], target: &[u8]| -> Result<Com, RenderError> {
            let mut code: *mut c_void = null_mut();
            let mut err: *mut c_void = null_mut();
            let hr = compile(HLSL.as_ptr() as *const c_void, HLSL.len(), b"cac-overlay.hlsl\0".as_ptr(), null(), null_mut(), entry.as_ptr(), target.as_ptr(), 0, 0, &mut code, &mut err);
            let code = Com(code);
            let err = Com(err);
            if hr < 0 || code.is_null() {
                let t = blob_text(&err);
                return Err(RenderError::Shader(format!("D3DCompile {} failed (hr={:#010x}): {t}", String::from_utf8_lossy(&entry[..entry.len() - 1]), hr as u32)));
            }
            Ok(code)
        };
        let vs = one(b"vs_main\0", b"vs_5_0\0")?;
        let ps = one(b"ps_main\0", b"ps_5_0\0")?;
        Ok(ShaderSet { vs, ps, serialize })
    }

    // ---- per-device GPU state ---------------------------------------------------------------------------
    struct Tex {
        res: Com,
        upload: Com,
        mapped: *mut u8,
        upload_len: usize,
        w: u32,
        h: u32,
        pitch: u32,
        /// the texture holds a complete image (some full upload happened)
        valid: bool,
    }
    impl Drop for Tex {
        fn drop(&mut self) {
            if !self.mapped.is_null() {
                // SAFETY: mapped in create_tex with subresource 0; unmapped once.
                unsafe { vcall!(self.upload.ptr(), RES_UNMAP, (u32, *const Range); 0, null()) };
            }
        }
    }

    struct Pipe {
        root: Com,
        pso: Com,
        fmt: u32,
    }
    struct Srv {
        heap: Com,
        cpu: usize,
        gpu: u64,
    }

    struct Gpu {
        device: Com,
        fence: Com,
        list: Com,
        allocs: [Com; N],
        event: HANDLE,
        _rtv_heap: Com,
        rtv_base: usize,
        rtv_inc: usize,
        fence_value: u64,
        ring: FrameRing<N>,
        /// fence value of the last submission that read the upload buffer
        upload_fence: u64,
        srv: Option<Srv>,
        pipe: Option<Pipe>,
        tex: Option<Tex>,
    }

    impl Drop for Gpu {
        fn drop(&mut self) {
            if !self.event.is_null() {
                // SAFETY: event created in Gpu::new, closed once.
                unsafe { CloseHandle(self.event) };
            }
        }
    }

    /// Everything `Gpu::submit` needs about one frame.
    struct Job {
        queue: *mut c_void,
        backbuffer: *mut c_void,
        rtv_fmt: u32,
        size: (u32, u32),
        slot: usize,
        clear: Option<([i32; 4], [f32; 4])>,
        canvas: bool,
        copies: usize,
    }

    impl Gpu {
        unsafe fn new(device: Com) -> Result<Gpu, RenderError> {
            let dev = device.ptr();
            let fence = create_com("CreateFence", |o| vcall!(dev, DEV_CREATE_FENCE, (u64, u32, *const Guid, *mut *mut c_void) -> i32; 0, 0, &IID_FENCE, o))?;
            let mut allocs: [Com; N] = core::array::from_fn(|_| Com::null());
            for a in allocs.iter_mut() {
                *a = create_com("CreateCommandAllocator", |o| vcall!(dev, DEV_CREATE_ALLOCATOR, (u32, *const Guid, *mut *mut c_void) -> i32; 0, &IID_ALLOCATOR, o))?;
            }
            let a0 = allocs[0].ptr();
            let list = create_com("CreateCommandList", |o| {
                vcall!(dev, DEV_CREATE_LIST, (u32, u32, *mut c_void, *mut c_void, *const Guid, *mut *mut c_void) -> i32; 0, 0, a0, null_mut(), &IID_LIST, o)
            })?;
            check(vcall!(list.ptr(), L_CLOSE, () -> i32;), "list Close")?;
            let event = CreateEventW(null(), 0, 0, null());
            if event.is_null() {
                return Err(RenderError::Unavailable("CreateEventW"));
            }
            let hd = HeapDesc { ty: 2, num: N as u32, flags: 0, node_mask: 0 };
            let rtv_heap = match create_com("CreateDescriptorHeap(rtv)", |o| vcall!(dev, DEV_CREATE_HEAP, (*const HeapDesc, *const Guid, *mut *mut c_void) -> i32; &hd, &IID_HEAP, o)) {
                Ok(h) => h,
                Err(e) => {
                    CloseHandle(event);
                    return Err(e);
                }
            };
            let mut rtv_base: usize = 0;
            vcall!(rtv_heap.ptr(), HEAP_CPU_START, (*mut usize) -> *mut usize; &mut rtv_base);
            let rtv_inc = vcall!(dev, DEV_HANDLE_INCREMENT, (u32) -> u32; 2) as usize;
            Ok(Gpu {
                device,
                fence,
                list,
                allocs,
                event,
                _rtv_heap: rtv_heap,
                rtv_base,
                rtv_inc,
                fence_value: 0,
                ring: FrameRing::new(),
                upload_fence: 0,
                srv: None,
                pipe: None,
                tex: None,
            })
        }

        unsafe fn completed(&self) -> u64 {
            vcall!(self.fence.ptr(), FENCE_GETCOMPLETED, () -> u64;)
        }

        /// Waits (bounded) until everything submitted so far finished. False on timeout or failure.
        unsafe fn wait_idle(&self, timeout_ms: u32) -> bool {
            self.wait_for(self.fence_value, timeout_ms)
        }

        /// Waits (bounded) until the fence reached `target`. False on timeout or failure.
        unsafe fn wait_for(&self, target: u64, timeout_ms: u32) -> bool {
            if self.completed() >= target {
                return true;
            }
            if vcall!(self.fence.ptr(), FENCE_SETEVENT, (u64, HANDLE) -> i32; target, self.event) < 0 {
                return false;
            }
            WaitForSingleObject(self.event, timeout_ms) == 0
        }

        /// Drops everything that depends on the backbuffer size or format. The caller has waited for idle.
        fn drop_surface_deps(&mut self) {
            self.tex = None;
            self.pipe = None;
        }

        unsafe fn ensure_srv(&mut self) -> Result<(), RenderError> {
            if self.srv.is_some() {
                return Ok(());
            }
            let dev = self.device.ptr();
            let hd = HeapDesc { ty: 0, num: 1, flags: 1, node_mask: 0 };
            let heap = create_com("CreateDescriptorHeap(srv)", |o| vcall!(dev, DEV_CREATE_HEAP, (*const HeapDesc, *const Guid, *mut *mut c_void) -> i32; &hd, &IID_HEAP, o))?;
            let mut cpu: usize = 0;
            let mut gpu: u64 = 0;
            vcall!(heap.ptr(), HEAP_CPU_START, (*mut usize) -> *mut usize; &mut cpu);
            vcall!(heap.ptr(), HEAP_GPU_START, (*mut u64) -> *mut u64; &mut gpu);
            self.srv = Some(Srv { heap, cpu, gpu });
            Ok(())
        }

        unsafe fn ensure_pipe(&mut self, sh: &ShaderSet, fmt: u32) -> Result<(), RenderError> {
            if self.pipe.is_some() {
                return Ok(());
            }
            let dev = self.device.ptr();
            // one SRV descriptor table (pixel stage) + one static point sampler (the canvas is 1:1 with the backbuffer)
            let range = DescRange { ty: 0, num: 1, base_register: 0, space: 0, offset: 0xFFFF_FFFF };
            let param = RootParam { ty: 0, table: TableParam { num_ranges: 1, ranges: &range }, visibility: 5 };
            let samp = StaticSampler {
                filter: 0, // MIN_MAG_MIP_POINT
                address_u: 3,
                address_v: 3,
                address_w: 3, // CLAMP
                mip_lod_bias: 0.0,
                max_anisotropy: 1,
                comparison: 8, // ALWAYS
                border: 0,
                min_lod: 0.0,
                max_lod: f32::MAX,
                shader_register: 0,
                space: 0,
                visibility: 5, // PIXEL
            };
            let rs = RootSigDesc { num_params: 1, params: &param, num_samplers: 1, samplers: &samp, flags: 0 };
            let mut blob: *mut c_void = null_mut();
            let mut err: *mut c_void = null_mut();
            let hr = (sh.serialize)(&rs, 1, &mut blob, &mut err);
            let blob = Com(blob);
            let err = Com(err);
            if hr < 0 || blob.is_null() {
                return Err(RenderError::Shader(format!("D3D12SerializeRootSignature failed (hr={:#010x}): {}", hr as u32, blob_text(&err))));
            }
            let bp = vcall!(blob.ptr(), BLOB_PTR, () -> *const c_void;);
            let bn = vcall!(blob.ptr(), BLOB_SIZE, () -> usize;);
            let root = create_com("CreateRootSignature", |o| vcall!(dev, DEV_CREATE_ROOTSIG, (u32, *const c_void, usize, *const Guid, *mut *mut c_void) -> i32; 0, bp, bn, &IID_ROOTSIG, o))?;

            let zero_bc = Bytecode { ptr: null(), len: 0 };
            // premultiplied source-over: colour = src + dst * (1 - src.a), alpha the same
            let rt = RtBlend { enable: 1, logic_enable: 0, src: 2, dst: 6, op: 1, src_alpha: 2, dst_alpha: 6, op_alpha: 1, logic_op: 4, write_mask: 0xF };
            let rt_off = RtBlend { enable: 0, ..rt };
            let mut blend = BlendDesc { alpha_to_coverage: 0, independent: 0, rt: [rt_off; 8] };
            blend.rt[0] = rt;
            let keep = StencilOp { fail: 1, depth_fail: 1, pass: 1, func: 8 };
            let mut rtv_formats = [0u32; 8];
            rtv_formats[0] = fmt;
            let desc = PsoDesc {
                root_sig: root.ptr(),
                vs: Bytecode { ptr: vcall!(sh.vs.ptr(), BLOB_PTR, () -> *const c_void;), len: vcall!(sh.vs.ptr(), BLOB_SIZE, () -> usize;) },
                ps: Bytecode { ptr: vcall!(sh.ps.ptr(), BLOB_PTR, () -> *const c_void;), len: vcall!(sh.ps.ptr(), BLOB_SIZE, () -> usize;) },
                ds: zero_bc,
                hs: zero_bc,
                gs: zero_bc,
                stream_output: StreamOutput { decl: null(), num_entries: 0, strides: null(), num_strides: 0, rasterized: 0 },
                blend,
                sample_mask: 0xFFFF_FFFF,
                raster: RasterDesc { fill: 3, cull: 1, front_ccw: 0, depth_bias: 0, depth_bias_clamp: 0.0, slope_bias: 0.0, depth_clip: 1, multisample: 0, aa_line: 0, forced_samples: 0, conservative: 0 },
                depth: DepthDesc { depth_enable: 0, write_mask: 0, func: 8, stencil_enable: 0, stencil_read: 0xFF, stencil_write: 0xFF, front: keep, back: keep },
                input_layout: InputLayout { elements: null(), num: 0 },
                strip_cut: 0,
                topology_type: 3, // TRIANGLE
                num_rt: 1,
                rtv_formats,
                dsv_format: 0,
                sample_count: 1,
                sample_quality: 0,
                node_mask: 0,
                cached: zero_bc,
                flags: 0,
            };
            let pso = create_com("CreateGraphicsPipelineState", |o| vcall!(dev, DEV_CREATE_PSO, (*const PsoDesc, *const Guid, *mut *mut c_void) -> i32; &desc, &IID_PSO, o))?;
            self.pipe = Some(Pipe { root, pso, fmt });
            Ok(())
        }

        unsafe fn create_tex(&mut self, w: u32, h: u32) -> Result<(), RenderError> {
            let dev = self.device.ptr();
            let srv_cpu = self.srv.as_ref().map(|s| s.cpu).ok_or(RenderError::Unavailable("srv heap"))?;
            let hp_default = HeapProps { ty: HEAP_DEFAULT, cpu_page: 0, pool: 0, creation_node: 1, visible_node: 1 };
            let td = ResDesc { dimension: DIM_TEXTURE2D, alignment: 0, width: w as u64, height: h, depth_or_array: 1, mips: 1, format: FMT_R8G8B8A8_UNORM, sample_count: 1, sample_quality: 0, layout: 0, flags: 0 };
            let res = create_com("CreateCommittedResource(texture)", |o| {
                vcall!(dev, DEV_CREATE_COMMITTED, (*const HeapProps, u32, *const ResDesc, u32, *const c_void, *const Guid, *mut *mut c_void) -> i32; &hp_default, 0, &td, STATE_PIXEL_SHADER_RESOURCE, null(), &IID_RESOURCE, o)
            })?;
            let pitch = row_pitch(w);
            let len = upload_buffer_size(w, h);
            let hp_upload = HeapProps { ty: HEAP_UPLOAD, cpu_page: 0, pool: 0, creation_node: 1, visible_node: 1 };
            let bd = ResDesc { dimension: DIM_BUFFER, alignment: 0, width: len, height: 1, depth_or_array: 1, mips: 1, format: 0, sample_count: 1, sample_quality: 0, layout: LAYOUT_ROW_MAJOR, flags: 0 };
            let upload = create_com("CreateCommittedResource(upload)", |o| {
                vcall!(dev, DEV_CREATE_COMMITTED, (*const HeapProps, u32, *const ResDesc, u32, *const c_void, *const Guid, *mut *mut c_void) -> i32; &hp_upload, 0, &bd, STATE_GENERIC_READ, null(), &IID_RESOURCE, o)
            })?;
            let mut mapped: *mut c_void = null_mut();
            let no_read = Range { begin: 0, end: 0 };
            check(vcall!(upload.ptr(), RES_MAP, (u32, *const Range, *mut *mut c_void) -> i32; 0, &no_read, &mut mapped), "Map(upload)")?;
            if mapped.is_null() {
                return Err(RenderError::Call { what: "Map(upload)", hr: 0 });
            }
            vcall!(dev, DEV_CREATE_SRV, (*mut c_void, *const c_void, usize); res.ptr(), null(), srv_cpu);
            self.tex = Some(Tex { res, upload, mapped: mapped as *mut u8, upload_len: len as usize, w, h, pitch, valid: false });
            Ok(())
        }

        /// Records, closes, executes and signals one frame; commits the ring slot. See `Overlay::present`.
        unsafe fn submit(&mut self, j: &Job, boxes: &[Box3]) -> Result<(), RenderError> {
            let list = self.list.ptr();
            let dev = self.device.ptr();
            let bb = j.backbuffer;
            // RTV for this ring slot (a per-slot descriptor, so a recorded list never sees it rewritten)
            let rtv = self.rtv_base + j.slot * self.rtv_inc;
            let rd = RtvDesc { format: j.rtv_fmt, view_dimension: 4, mip_slice: 0, plane_slice: 0, _union_pad: [0; 2] };
            vcall!(dev, DEV_CREATE_RTV, (*mut c_void, *const RtvDesc, usize); bb, &rd, rtv);

            let tr = |res: *mut c_void, before: u32, after: u32| Barrier { ty: 0, flags: 0, resource: res, subresource: ALL_SUBRESOURCES, before, after };
            let mut tex_ptr = null_mut();
            if j.canvas {
                let tex = match self.tex.as_ref() {
                    Some(t) => t,
                    None => {
                        let _ = vcall!(list, L_CLOSE, () -> i32;);
                        return Err(RenderError::Unavailable("texture"));
                    }
                };
                tex_ptr = tex.res.ptr();
                if j.copies > 0 {
                    let b = [tr(tex_ptr, STATE_PIXEL_SHADER_RESOURCE, STATE_COPY_DEST)];
                    vcall!(list, L_BARRIER, (u32, *const Barrier); 1, b.as_ptr());
                    let dst = CopyLoc { resource: tex_ptr, ty: COPY_SUBRESOURCE_INDEX, offset: 0, format: 0, width: 0, height: 0, depth: 0, row_pitch: 0 };
                    let src = CopyLoc { resource: tex.upload.ptr(), ty: COPY_PLACED_FOOTPRINT, offset: 0, format: FMT_R8G8B8A8_UNORM, width: tex.w, height: tex.h, depth: 1, row_pitch: tex.pitch };
                    for bx in boxes {
                        vcall!(list, L_COPYTEX, (*const CopyLoc, u32, u32, u32, *const CopyLoc, *const Box3); &dst, bx.left, bx.top, 0, &src, bx);
                    }
                }
            }
            // barriers: texture back to shader resource (if it was a copy target), backbuffer PRESENT -> RENDER_TARGET
            let mut bar = [tr(bb, STATE_PRESENT, STATE_RENDER_TARGET); 2];
            let mut nb = 1;
            if j.canvas && j.copies > 0 {
                bar[0] = tr(tex_ptr, STATE_COPY_DEST, STATE_PIXEL_SHADER_RESOURCE);
                bar[1] = tr(bb, STATE_PRESENT, STATE_RENDER_TARGET);
                nb = 2;
            }
            vcall!(list, L_BARRIER, (u32, *const Barrier); nb as u32, bar.as_ptr());

            if let Some((r, color)) = j.clear {
                let rect = RectI { left: r[0], top: r[1], right: r[2], bottom: r[3] };
                vcall!(list, L_CLEARRTV, (usize, *const f32, u32, *const RectI); rtv, color.as_ptr(), 1, &rect);
            }
            if j.canvas {
                let (pipe, srv) = match (self.pipe.as_ref(), self.srv.as_ref()) {
                    (Some(p), Some(s)) => (p, s),
                    (None, _) => {
                        let _ = vcall!(list, L_CLOSE, () -> i32;);
                        return Err(RenderError::Unavailable("pipeline"));
                    }
                    (_, None) => {
                        let _ = vcall!(list, L_CLOSE, () -> i32;);
                        return Err(RenderError::Unavailable("srv heap"));
                    }
                };
                let vp = Viewport { x: 0.0, y: 0.0, w: j.size.0 as f32, h: j.size.1 as f32, min_depth: 0.0, max_depth: 1.0 };
                let sc = RectI { left: 0, top: 0, right: j.size.0 as i32, bottom: j.size.1 as i32 };
                let heaps = [srv.heap.ptr()];
                vcall!(list, L_SETROOTSIG, (*mut c_void); pipe.root.ptr());
                vcall!(list, L_SETPSO, (*mut c_void); pipe.pso.ptr());
                vcall!(list, L_SETHEAPS, (u32, *const *mut c_void); 1, heaps.as_ptr());
                vcall!(list, L_SETROOTTABLE, (u32, u64); 0, srv.gpu);
                vcall!(list, L_SETRT, (u32, *const usize, i32, *const usize); 1, &rtv, 0, null());
                vcall!(list, L_VIEWPORTS, (u32, *const Viewport); 1, &vp);
                vcall!(list, L_SCISSOR, (u32, *const RectI); 1, &sc);
                vcall!(list, L_TOPOLOGY, (u32); 4);
                vcall!(list, L_DRAW, (u32, u32, u32, u32); 3, 1, 0, 0);
            }
            let back = [tr(bb, STATE_RENDER_TARGET, STATE_PRESENT)];
            vcall!(list, L_BARRIER, (u32, *const Barrier); 1, back.as_ptr());
            check(vcall!(list, L_CLOSE, () -> i32;), "list Close")?;
            let lists = [list];
            vcall!(j.queue, Q_EXECUTE, (u32, *const *mut c_void); 1, lists.as_ptr());
            let value = self.fence_value + 1;
            // If Signal fails the slot cannot be tracked: that only happens on a lost device, which is fatal.
            let hr = vcall!(j.queue, Q_SIGNAL, (*mut c_void, u64) -> i32; self.fence.ptr(), value);
            if hr < 0 {
                return Err(match check(hr, "Signal") {
                    Err(e @ RenderError::DeviceLost { .. }) => e,
                    _ => RenderError::DeviceLost { what: "Signal", hr },
                });
            }
            self.fence_value = value;
            self.ring.commit(j.slot, value);
            if j.copies > 0 {
                self.upload_fence = value;
            }
            Ok(())
        }
    }

    /// The overlay renderer. Keep one per process (owned by the host). `Send`, used only from the Present thread.
    pub struct Overlay {
        /// Address of Streamline's `slGetNativeInterface` while the swapchain being drawn is Streamline's wrapper (device and
        /// queue are then unwrapped to the native objects before use); 0 = draw with the objects as given.
        unwrap: usize,
        gpu: Option<Box<Gpu>>,
        shaders: Shaders,
        size: Option<(u32, u32)>,
        disabled: bool,
        present_count: u64,
        no_sc3: bool,
        want_full: bool,
        had_canvas: bool,
        fails: u32,
        stats: Stats,
    }

    // SAFETY: the raw COM pointers inside are only ever used from the Present thread, behind the hook's own
    // guard (one try_lock); the struct is moved between threads only while not in use (e.g. into a static
    // Mutex/OnceLock), never shared.
    unsafe impl Send for Overlay {}

    impl Default for Overlay {
        fn default() -> Self {
            Self::new()
        }
    }

    unsafe fn query_sc3(sc: *mut c_void) -> Option<Com> {
        let mut p: *mut c_void = null_mut();
        let hr = vcall!(sc, QI, (*const Guid, *mut *mut c_void) -> i32; &IID_SWAPCHAIN3, &mut p);
        (hr >= 0 && !p.is_null()).then(|| Com(p))
    }

    /// Reads (width, height, DXGI format) of a backbuffer resource.
    unsafe fn resource_info(res: *mut c_void) -> (u32, u32, u32) {
        let mut d: ResDesc = core::mem::zeroed();
        vcall!(res, RES_GETDESC, (*mut ResDesc) -> *mut ResDesc; &mut d);
        (d.width as u32, d.height, d.format)
    }

    impl Overlay {
        /// No D3D calls.
        pub fn new() -> Overlay {
            Overlay { gpu: None, shaders: Shaders::NotTried, unwrap: 0, size: None, disabled: false, present_count: 0, no_sc3: false, want_full: false, had_canvas: false, fails: 0, stats: Stats::default() }
        }

        pub fn backbuffer_size(&self) -> Option<(u32, u32)> {
            self.size
        }

        pub fn stats(&self) -> Stats {
            self.stats
        }

        /// True once the overlay disabled itself (fatal error or repeated failures): present() is a no-op.
        pub fn is_disabled(&self) -> bool {
            self.disabled
        }

        /// Interface addition: true (once) when the overlay could not upload a frame it was handed (upload buffer or
        /// allocator still in flight, no texture yet, size mismatch), so the hook should call `Reader::request_full()`.
        /// Poll after every `present`.
        pub fn take_full_request(&mut self) -> bool {
            core::mem::take(&mut self.want_full)
        }

        /// Called on the presenting thread inside the Present hook. `frame` is the newest published canvas (or None to
        /// redraw the previous texture contents). Never blocks (no waiting on the GPU), no allocation in steady state.
        /// Fatal errors are returned once and disable the overlay (later calls return Ok). Transient errors are
        /// returned each time; after 8 in a row the overlay disables itself too.
        ///
        /// # Safety
        /// `swapchain` must be the live `IDXGISwapChain*` being presented and `queue` a live direct
        /// `ID3D12CommandQueue*` of the same device, both valid for the duration of the call.
        pub unsafe fn present(&mut self, swapchain: *mut c_void, queue: *mut c_void, frame: Option<&Frame<'_>>, mode: Mode) -> Result<(), RenderError> {
            if self.disabled {
                return Ok(());
            }
            if swapchain.is_null() {
                return Err(RenderError::Unavailable("swapchain is null"));
            }
            self.present_count = self.present_count.wrapping_add(1);
            if mode == Mode::Off {
                if self.size.is_none() {
                    self.probe_size(swapchain);
                }
                return Ok(());
            }
            if queue.is_null() {
                return Err(RenderError::Unavailable("queue is null"));
            }
            match self.present_inner(swapchain, queue, frame, mode) {
                Ok(()) => {
                    self.fails = 0;
                    Ok(())
                }
                Err(e) => {
                    self.fails += 1;
                    if e.is_fatal() || self.fails >= MAX_FAILS {
                        self.disable(&e);
                    }
                    Err(e)
                }
            }
        }

        /// Sets the unwrap function for the following `present` calls (see the `unwrap` field); 0 turns it off.
        pub fn set_unwrap(&mut self, f: usize) {
            self.unwrap = f;
        }

        /// The native object behind a Streamline proxy: `slGetNativeInterface(proxy, &native)` returns a new reference.
        /// Anything it does not accept (or no unwrap function set) leaves `obj` as it is.
        unsafe fn unwrapped(&self, obj: Com) -> Com {
            if self.unwrap == 0 || obj.is_null() {
                return obj;
            }
            let f: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32 = core::mem::transmute(self.unwrap);
            let mut native: *mut c_void = null_mut();
            let r = f(obj.ptr(), &mut native);
            if r == 0 && !native.is_null() {
                drop(obj);
                Com(native)
            } else {
                obj
            }
        }

        /// The native object behind the borrowed `obj` when it is a Streamline proxy (new reference), else a null `Com`.
        unsafe fn native_of(&self, obj: *mut c_void) -> Com {
            if self.unwrap == 0 || obj.is_null() {
                return Com::null();
            }
            let f: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32 = core::mem::transmute(self.unwrap);
            let mut native: *mut c_void = null_mut();
            if f(obj, &mut native) == 0 && !native.is_null() {
                Com(native)
            } else {
                Com::null()
            }
        }

        /// Called before the host's ResizeBuffers: waits (bounded) for our own GPU work, drops everything that
        /// depends on the backbuffer size or format; the next `present` rebuilds. Returns true when the texture must
        /// be re-uploaded in full (the hook then calls `Reader::request_full()`).
        ///
        /// # Safety
        /// Same thread and guard as `present`.
        pub unsafe fn before_resize(&mut self) -> bool {
            if let Some(g) = self.gpu.as_mut() {
                if g.wait_idle(300) {
                    g.drop_surface_deps();
                } else {
                    crate::log("d3d12: GPU did not finish before ResizeBuffers; leaking the overlay's D3D objects");
                    core::mem::forget(self.gpu.take());
                }
            }
            self.size = None;
            self.had_canvas
        }

        /// Drops GPU resources, shaders, and cached surface state without permanently disabling the
        /// overlay (used on swapchain switches or recoverable strike disables).
        ///
        /// # Safety
        /// Same thread and guard as `present`.
        pub unsafe fn reset(&mut self) {
            self.release_gpu(500);
            self.shaders = Shaders::NotTried;
            self.size = None;
            self.no_sc3 = false;
            self.want_full = false;
            self.had_canvas = false;
            self.fails = 0;
        }

        /// Shutdown: waits for the fence (bounded 500 ms, then leaks rather than block) and releases everything.
        ///
        /// # Safety
        /// Same thread and guard as `present`; the overlay must not be used for drawing afterwards.
        pub unsafe fn release(&mut self) {
            self.reset();
            self.disabled = true;
        }

        unsafe fn release_gpu(&mut self, timeout_ms: u32) {
            if let Some(g) = self.gpu.take() {
                if g.wait_idle(timeout_ms) {
                    drop(g);
                } else {
                    crate::log("d3d12: GPU did not finish in time; leaking the overlay's D3D objects");
                    core::mem::forget(g);
                }
            }
        }

        unsafe fn disable(&mut self, e: &RenderError) {
            crate::log(&format!("d3d12: overlay disabled permanently: {e}"));
            self.release_gpu(300);
            self.disabled = true;
        }

        /// Reads backbuffer 0's size without a device (Off mode, first present only).
        unsafe fn probe_size(&mut self, sc: *mut c_void) {
            let mut p: *mut c_void = null_mut();
            let hr = vcall!(sc, SC_GETBUFFER, (u32, *const Guid, *mut *mut c_void) -> i32; 0, &IID_RESOURCE, &mut p);
            let buf = Com(p);
            if hr >= 0 && !buf.is_null() {
                let (w, h, _) = resource_info(buf.ptr());
                self.size = Some((w, h));
            }
        }

        unsafe fn back_index(&mut self, sc: *mut c_void) -> u32 {
            if !self.no_sc3 {
                if let Some(s3) = query_sc3(sc) {
                    return vcall!(s3.ptr(), SC3_GETCURRENTBACKBUFFERINDEX, () -> u32;);
                }
                self.no_sc3 = true;
            }
            // Fallback: flip-model swapchains cycle through BufferCount buffers once per Present. BufferCount sits at
            // offset 40 of DXGI_SWAP_CHAIN_DESC (BufferDesc 28 bytes, SampleDesc 8, BufferUsage 4).
            let mut desc = [0u8; 72];
            let count = if vcall!(sc, SC_GETDESC, (*mut u8) -> i32; desc.as_mut_ptr()) >= 0 { u32::from_le_bytes([desc[40], desc[41], desc[42], desc[43]]).max(1) } else { 2 };
            (self.present_count.wrapping_sub(1) % count as u64) as u32
        }

        unsafe fn ensure_shaders(&mut self) -> Result<(), RenderError> {
            match self.shaders {
                Shaders::Ready(_) => Ok(()),
                Shaders::Failed => Err(RenderError::Shader("shader compilation failed earlier".into())),
                Shaders::NotTried => match compile_shaders() {
                    Ok(s) => {
                        self.shaders = Shaders::Ready(s);
                        Ok(())
                    }
                    Err(e) => {
                        self.shaders = Shaders::Failed;
                        Err(e)
                    }
                },
            }
        }

        unsafe fn present_inner(&mut self, sc: *mut c_void, queue: *mut c_void, frame: Option<&Frame<'_>>, mode: Mode) -> Result<(), RenderError> {
            let canvas = mode == Mode::Canvas;
            if canvas {
                self.had_canvas = true;
                self.ensure_shaders()?;
            }
            // device from the swapchain
            let device = create_com("swapchain GetDevice", |o| vcall!(sc, SC_GETDEVICE, (*const Guid, *mut *mut c_void) -> i32; &IID_DEVICE, o))?;
            let device = self.unwrapped(device);
            if let Some(g) = &self.gpu {
                if g.device.ptr() != device.ptr() {
                    // another device (the game recreated it): the old objects belong to a dead device, leak them
                    crate::log("d3d12: the swapchain's device changed; rebuilding");
                    core::mem::forget(self.gpu.take());
                }
            }
            if self.gpu.is_none() {
                self.gpu = Some(Box::new(Gpu::new(device)?));
            } else {
                drop(device);
            }
            let idx = self.back_index(sc);
            let mut p: *mut c_void = null_mut();
            let hr = vcall!(sc, SC_GETBUFFER, (u32, *const Guid, *mut *mut c_void) -> i32; idx, &IID_RESOURCE, &mut p);
            let buf = Com(p);
            check(hr, "swapchain GetBuffer")?;
            if buf.is_null() {
                return Err(RenderError::Unavailable("backbuffer"));
            }
            let (w, h, fmt) = resource_info(buf.ptr());
            let rtv_fmt = rtv_format_for(fmt).ok_or(RenderError::UnsupportedFormat(fmt))?;
            self.size = Some((w, h));
            let native_queue = self.native_of(queue);

            let gpu = self.gpu.as_mut().unwrap();
            // size or format changed without before_resize: drop the dependants after a bounded wait, else leak
            let stale = gpu.tex.as_ref().is_some_and(|t| (t.w, t.h) != (w, h)) || gpu.pipe.as_ref().is_some_and(|p| p.fmt != rtv_fmt);
            if stale {
                if gpu.wait_idle(100) {
                    gpu.drop_surface_deps();
                } else {
                    core::mem::forget(self.gpu.take());
                    self.want_full = true;
                    return Ok(());
                }
            }
            let gpu = self.gpu.as_mut().unwrap();

            let mut completed = gpu.completed();
            if gpu.ring.acquire(completed).is_none() {
                // the GPU is behind (frame generation queues more frames): wait a little rather than show a frame with no menu
                self.stats.ring_waits += 1;
                if gpu.wait_for(gpu.ring.due(), RING_WAIT_MS) {
                    completed = gpu.completed();
                }
            }
            let Some(slot) = gpu.ring.acquire(completed) else {
                self.stats.skipped_ring_busy += 1;
                if canvas {
                    self.want_full |= frame.is_some();
                }
                return Ok(());
            };

            let mut boxes = [Box3::ZERO; MAX_RECTS];
            let mut nbox = 0usize;
            let mut clear = None;
            let mut plan = Upload::Nothing;
            if canvas {
                let Shaders::Ready(sh) = &self.shaders else { return Err(RenderError::Unavailable("shaders")) };
                gpu.ensure_pipe(sh, rtv_fmt)?;
                gpu.ensure_srv()?;
                if gpu.tex.is_none() {
                    gpu.create_tex(w, h)?;
                }
                let tex = gpu.tex.as_ref().unwrap();
                let usable = frame.filter(|f| f.pixels.len() >= f.w as usize * f.h as usize * 4);
                plan = plan_upload(&UploadInputs { tex_valid: tex.valid, tex_size: (tex.w, tex.h), frame: usable.map(|f| (f.w, f.h, f.dirty.is_full(), f.dirty.is_empty())) });
                if frame.is_some() && usable.is_none() {
                    plan = Upload::Unusable;
                }
                if plan == Upload::Unusable {
                    self.stats.ignored_size_mismatch += 1;
                    self.want_full = true;
                }
                if matches!(plan, Upload::Full | Upload::Partial) && completed < gpu.upload_fence {
                    // upload buffer still being read by the GPU: never overwrite it, ask for a re-publication
                    self.stats.skipped_upload_busy += 1;
                    self.want_full = true;
                    plan = Upload::Nothing;
                }
                if !tex.valid && plan != Upload::Full {
                    self.want_full = true;
                    return Ok(()); // nothing valid to draw yet
                }
            } else if let Mode::SolidRect { x, y, w: rw, h: rh, rgba } = mode {
                match clamp_clear_rect(x, y, rw, rh, w, h) {
                    Some(r) => clear = Some((r, rgba)),
                    None => return Ok(()),
                }
            }

            // allocator + list
            let alloc = gpu.allocs[slot].ptr();
            check(vcall!(alloc, ALLOC_RESET, () -> i32;), "allocator Reset")?;
            let hr = vcall!(gpu.list.ptr(), L_RESET, (*mut c_void, *mut c_void) -> i32; alloc, null_mut());
            if hr < 0 {
                self.want_full |= canvas;
                return check(hr, "list Reset");
            }

            // CPU copy of the dirty rows into the persistently mapped upload buffer
            if let (true, Some(f)) = (matches!(plan, Upload::Full | Upload::Partial), frame) {
                let tex = gpu.tex.as_ref().unwrap();
                nbox = if plan == Upload::Full { boxes[0] = full_box(tex.w, tex.h); 1 } else { dirty_boxes(&f.dirty, tex.w, tex.h, &mut boxes) };
                // SAFETY: `mapped` points at `upload_len` bytes of the persistently mapped upload buffer; its last
                // GPU use completed (checked against upload_fence above), and we are its only CPU writer.
                let dst = core::slice::from_raw_parts_mut(tex.mapped, tex.upload_len);
                let mut bytes = 0u64;
                for b in &boxes[..nbox] {
                    copy_box_rows(f.pixels, f.w, dst, tex.pitch, b);
                    bytes += b.width() as u64 * b.height() as u64 * 4;
                }
                self.stats.upload_bytes += bytes;
                if plan == Upload::Full {
                    self.stats.full_uploads += 1;
                } else {
                    self.stats.partial_uploads += 1;
                }
            }

            let queue = if native_queue.is_null() { queue } else { native_queue.ptr() };
            let job = Job { queue, backbuffer: buf.ptr(), rtv_fmt, size: (w, h), slot, clear, canvas, copies: nbox };
            match gpu.submit(&job, &boxes[..nbox]) {
                Ok(()) => {
                    if nbox > 0 {
                        if let Some(t) = gpu.tex.as_mut() {
                            if plan == Upload::Full {
                                t.valid = true;
                            }
                        }
                    }
                    self.stats.drawn += 1;
                    Ok(())
                }
                Err(e) => {
                    // `L_RESET` succeeded before `submit`; drop `gpu` cleanly so `gpu.list` is never left open on the next frame.
                    self.release_gpu(100);
                    // the copy (if any) never reached the GPU: the texture lags behind the canvas
                    self.want_full |= canvas;
                    Err(e)
                }
            }
        }
    }
}

// ======================================================================================================
// Host tests (pure section only)
// ======================================================================================================
#[cfg(test)]
mod tests {
    use super::*;
    use cac_render::{DirtySet, Rect, MAX_RECTS};

    #[test]
    fn pitch_and_size() {
        assert_eq!(row_pitch(1), 256);
        assert_eq!(row_pitch(64), 256);
        assert_eq!(row_pitch(65), 512);
        assert_eq!(row_pitch(1920), 7680);
        assert_eq!(row_pitch(2560), 10240);
        assert_eq!(row_pitch(1366), 5632); // 5464 rounded up to a multiple of 256
        assert_eq!(upload_buffer_size(2560, 1440), 10240 * 1440);
        assert_eq!(upload_buffer_size(1, 1), 512); // 256 rounded up to the 512 placement alignment
        assert_eq!(upload_buffer_size(64, 3), 768 + 256); // 768 -> 1024
        assert_eq!(align_up(0, 512), 0);
        assert_eq!(align_up(513, 512), 1024);
    }

    #[test]
    fn rect_boxes_clamp() {
        let r = Rect::new(10, 20, 30, 40);
        assert_eq!(rect_to_box(&r, 100, 100), Some(Box3 { left: 10, top: 20, front: 0, right: 40, bottom: 60, back: 1 }));
        // partly outside
        assert_eq!(rect_to_box(&Rect::new(90, 90, 50, 50), 100, 100), Some(Box3 { left: 90, top: 90, front: 0, right: 100, bottom: 100, back: 1 }));
        // fully outside / empty
        assert_eq!(rect_to_box(&Rect::new(100, 0, 5, 5), 100, 100), None);
        assert_eq!(rect_to_box(&Rect::new(5, 5, 0, 9), 100, 100), None);
        assert_eq!(rect_to_box(&Rect::new(u32::MAX - 1, 0, 1, 1), 100, 100), None);
    }

    #[test]
    fn dirty_to_boxes() {
        let mut out = [Box3::ZERO; MAX_RECTS];
        let full = DirtySet::full(200, 100);
        assert_eq!(dirty_boxes(&full, 200, 100, &mut out), 1);
        assert_eq!(out[0], full_box(200, 100));
        let mut d = DirtySet::empty(200, 100);
        d.add(Rect::new(0, 0, 10, 10));
        d.add(Rect::new(100, 50, 20, 20));
        let n = dirty_boxes(&d, 200, 100, &mut out);
        assert_eq!(n, 2);
        assert!(out[..n].contains(&Box3 { left: 100, top: 50, front: 0, right: 120, bottom: 70, back: 1 }));
        assert_eq!(dirty_boxes(&DirtySet::empty(200, 100), 200, 100, &mut out), 0);
        // a set described for another canvas size is clamped to the texture
        let mut d2 = DirtySet::empty(400, 400);
        d2.add(Rect::new(300, 300, 50, 50));
        assert_eq!(dirty_boxes(&d2, 200, 100, &mut out), 0);
    }

    #[test]
    fn upload_decisions() {
        let base = UploadInputs { tex_valid: true, tex_size: (200, 100), frame: Some((200, 100, false, false)) };
        assert_eq!(plan_upload(&base), Upload::Partial);
        assert_eq!(plan_upload(&UploadInputs { frame: Some((200, 100, true, false)), ..base }), Upload::Full);
        assert_eq!(plan_upload(&UploadInputs { frame: Some((200, 100, false, true)), ..base }), Upload::Nothing);
        assert_eq!(plan_upload(&UploadInputs { frame: None, ..base }), Upload::Nothing);
        // new texture: full even when the frame only has a small dirty rect
        assert_eq!(plan_upload(&UploadInputs { tex_valid: false, ..base }), Upload::Full);
        // new texture and an empty dirty set still needs a full upload
        assert_eq!(plan_upload(&UploadInputs { tex_valid: false, frame: Some((200, 100, false, true)), ..base }), Upload::Full);
        // size change: a frame of the old size is unusable
        assert_eq!(plan_upload(&UploadInputs { tex_size: (300, 100), ..base }), Upload::Unusable);
        assert_eq!(plan_upload(&UploadInputs { frame: Some((0, 0, true, false)), tex_size: (0, 0), ..base }), Upload::Unusable);
    }

    #[test]
    fn clear_rect() {
        assert_eq!(clamp_clear_rect(40, 40, 400, 200, 2560, 1440), Some([40, 40, 440, 240]));
        assert_eq!(clamp_clear_rect(2500, 1400, 400, 200, 2560, 1440), Some([2500, 1400, 2560, 1440]));
        assert_eq!(clamp_clear_rect(2560, 0, 10, 10, 2560, 1440), None);
        assert_eq!(clamp_clear_rect(0, 0, 0, 10, 2560, 1440), None);
        assert_eq!(clamp_clear_rect(u32::MAX, 0, u32::MAX, 5, 100, 100), None);
    }

    #[test]
    fn copy_rows() {
        // 4x3 source, pitch 16 bytes (a stand-in for 256), copy a 2x2 box at (1,1)
        let src: Vec<u8> = (0..4 * 3 * 4).map(|i| i as u8).collect();
        let mut dst = vec![0xEEu8; 16 * 3];
        copy_box_rows(&src, 4, &mut dst, 16, &Box3 { left: 1, top: 1, front: 0, right: 3, bottom: 3, back: 1 });
        // row 1: source pixels 5,6 -> dst bytes 16+4 ..
        assert_eq!(&dst[16 + 4..16 + 12], &src[(4 + 1) * 4..(4 + 3) * 4]);
        assert_eq!(&dst[32 + 4..32 + 12], &src[(8 + 1) * 4..(8 + 3) * 4]);
        assert_eq!(dst[0], 0xEE);
        assert_eq!(dst[16 + 12], 0xEE); // nothing written right of the box
        // a box beyond the slices is skipped, not a panic
        copy_box_rows(&src, 4, &mut dst, 16, &Box3 { left: 0, top: 0, front: 0, right: 4, bottom: 50, back: 1 });
    }

    #[test]
    fn formats() {
        assert_eq!(rtv_format_for(28), Some(28));
        assert_eq!(rtv_format_for(27), Some(28));
        assert_eq!(rtv_format_for(87), Some(87));
        assert_eq!(rtv_format_for(90), Some(87));
        assert_eq!(rtv_format_for(24), Some(24));
        assert_eq!(rtv_format_for(23), Some(24));
        assert_eq!(rtv_format_for(29), None); // R8G8B8A8_UNORM_SRGB
        assert_eq!(rtv_format_for(10), None); // R16G16B16A16_FLOAT
        assert_eq!(rtv_format_for(0), None);
    }

    #[test]
    fn ring_acquire_commit() {
        let mut r: FrameRing<3> = FrameRing::new();
        assert_eq!(r.acquire(0), Some(0));
        r.commit(0, 1);
        assert_eq!(r.acquire(0), Some(1));
        r.commit(1, 2);
        assert_eq!(r.acquire(0), Some(2));
        r.commit(2, 3);
        // all three in flight, GPU completed nothing: skip, and skipping does not advance
        assert_eq!(r.acquire(0), None);
        assert_eq!(r.acquire(0), None);
        assert_eq!(r.in_flight(0), 3);
        // the fence to wait for is the oldest slot's
        assert_eq!(r.due(), 1);
        // slot 0 (fence 1) completes
        assert_eq!(r.acquire(1), Some(0));
        assert_eq!(r.in_flight(1), 2);
        r.commit(0, 4);
        // next is slot 1 (fence 2): not done at 1, done at 2
        assert_eq!(r.acquire(1), None);
        assert_eq!(r.acquire(2), Some(1));
        // completion of a higher value releases every older slot
        assert_eq!(r.in_flight(4), 0);
    }

    #[test]
    fn error_classes() {
        assert!(RenderError::UnsupportedFormat(10).is_fatal());
        assert!(RenderError::Shader("x".into()).is_fatal());
        assert!(RenderError::DeviceLost { what: "x", hr: -1 }.is_fatal());
        assert!(!RenderError::Call { what: "x", hr: -1 }.is_fatal());
        assert!(!RenderError::Unavailable("x").is_fatal());
        assert!(format!("{}", RenderError::Call { what: "Map", hr: 0x8007000Eu32 as i32 }).contains("0x8007000e"));
    }
}
