//! GPU detiling of streamed BC mips, adapted from VODKA 682ed12c (GPL-3.0-or-later).

use larp_formats::texture::{Dimension, Layout, Swizzle, format};
use std::sync::OnceLock;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

const MIN_MIP_BYTES: u64 = 64 * 1024;
// One buffer on the graphics queue, large enough for a 4096x4096 BC7 mip.
const SCRATCH_BYTES: u64 = 16 * 1024 * 1024;
const THREADS_X: u32 = 64;
const PARAM_WORDS: usize = 24;

const SHADER: &str = r#"
cbuffer Params : register(b0) {
    uint width, height, row_pitch, bpe;
    uint block_w_log2, block_h_log2, blocks_per_row, block_bytes;
    uint x0, x1, x2, x3, x4, x5, x6, x7;
    uint y0, y1, y2, y3, y4, y5, y6, y7;
};
ByteAddressBuffer tiled : register(t0);
RWByteAddressBuffer out_bytes : register(u0);
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint x = id.x, y = id.y;
    if (x >= width || y >= height) return;
    uint src = (((y >> block_h_log2) * blocks_per_row) + (x >> block_w_log2)) * block_bytes;
    src |= ((x & 1) != 0 ? x0 : 0) | ((x & 2) != 0 ? x1 : 0);
    src |= ((x & 4) != 0 ? x2 : 0) | ((x & 8) != 0 ? x3 : 0);
    src |= ((x & 16) != 0 ? x4 : 0) | ((x & 32) != 0 ? x5 : 0);
    src |= ((x & 64) != 0 ? x6 : 0) | ((x & 128) != 0 ? x7 : 0);
    src |= ((y & 1) != 0 ? y0 : 0) | ((y & 2) != 0 ? y1 : 0);
    src |= ((y & 4) != 0 ? y2 : 0) | ((y & 8) != 0 ? y3 : 0);
    src |= ((y & 16) != 0 ? y4 : 0) | ((y & 32) != 0 ? y5 : 0);
    src |= ((y & 64) != 0 ? y6 : 0) | ((y & 128) != 0 ? y7 : 0);
    uint dst = y * row_pitch + x * bpe;
    if (bpe == 8) out_bytes.Store2(dst, tiled.Load2(src));
    else out_bytes.Store4(dst, tiled.Load4(src));
}
"#;

struct Pass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    scratch: ID3D12Resource,
}

/// A runtime opt-in. P17's CPU path remains the default.
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LARP_GPU_DETILE").is_some_and(|v| v == "1"))
}

fn pass() -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    let host = crate::host::host()?;
    PASS.get_or_init(|| {
        let scratch = host.uav_buffer(crate::hostmem::Pool::Streamed, SCRATCH_BYTES)?;
        match make_pass(&host.device, scratch) {
            Ok(pass) => Some(pass),
            Err(e) => {
                tracing::warn!(error = %e, "GPU mip detile unavailable; using CPU detile");
                None
            }
        }
    })
    .as_ref()
}

fn make_pass(device: &ID3D12Device, scratch: ID3D12Resource) -> windows::core::Result<Pass> {
    let params = [
        crate::host::root_param_constants(0, PARAM_WORDS as u32),
        crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
        crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
    ];
    let root = crate::host::root_signature_from_params(device, &params)?;
    let code = crate::host::compile(SHADER, s!("main"), s!("cs_5_1"))?;
    // SAFETY: root and shader bytes live through pipeline creation.
    let pipeline = unsafe {
        device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        })?
    };
    Ok(Pass { root, pipeline, scratch })
}

struct Plan {
    params: [u32; PARAM_WORDS],
    input_bytes: usize,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
}

impl Plan {
    fn new(
        layout: &Layout,
        mip: u32,
        mut footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
        source_len: usize,
    ) -> Option<Self> {
        let d = &layout.desc;
        let m = layout.mips.get(mip as usize)?;
        let f = &footprint.Footprint;
        let output_format = format(f.Format.0 as u32)?;
        if d.dimension != Dimension::Tex2d
            || d.depth != 1
            || layout.slices != 1
            || layout.thick
            || d.samples != 1
            || d.block != 4
            || !matches!(d.element_bytes, 8 | 16)
            || !matches!(
                d.swizzle,
                Swizzle::SW_256B_S | Swizzle::SW_256B_D | Swizzle::SW_4KB_S
                    | Swizzle::SW_4KB_D | Swizzle::SW_64KB_S | Swizzle::SW_64KB_D
            )
            || !layout.addressable()
            || m.tail.is_some()
            || m.depth != 1
            || f.Depth != 1
            || f.Width.div_ceil(4) != m.width
            || f.Height.div_ceil(4) != m.height
            || output_format.block != 4
            || output_format.bytes != d.element_bytes
        {
            return None;
        }

        let [bw, bh, bd] = layout.block;
        let element_bytes = u64::from(d.element_bytes);
        if !bw.is_power_of_two() || !bh.is_power_of_two() || bw > 256 || bh > 256 || bd != 1
            || u64::from(bw) * u64::from(bh) * element_bytes != layout.alignment
            || m.width > m.pitch || m.height > m.rows
            || !m.pitch.is_multiple_of(bw) || !m.rows.is_multiple_of(bh)
            || !(1..=65_535).contains(&m.width.div_ceil(THREADS_X))
            || !(1..=65_535).contains(&m.height)
        {
            return None;
        }
        let row_bytes = u64::from(m.width) * element_bytes;
        let pitch = u64::from(f.RowPitch);
        let output_bytes = u64::from(m.height - 1).checked_mul(pitch)?.checked_add(row_bytes)?;
        let input_bytes = u64::from(m.pitch).checked_mul(u64::from(m.rows))?.checked_mul(element_bytes)?;
        if row_bytes * u64::from(m.height) < MIN_MIP_BYTES
            || pitch < row_bytes
            || !f.RowPitch.is_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT)
            || output_bytes > SCRATCH_BYTES
            || input_bytes > u64::from(u32::MAX)
            || input_bytes > source_len as u64
        {
            return None;
        }

        let base = layout.offset(mip, 0, 0, 0).ok()?;
        let mut params = [0; PARAM_WORDS];
        params[..8].copy_from_slice(&[
            m.width,
            m.height,
            f.RowPitch,
            d.element_bytes,
            bw.trailing_zeros(),
            bh.trailing_zeros(),
            m.pitch / bw,
            u32::try_from(layout.alignment).ok()?,
        ]);
        // Non-XOR thin modes use separate address bits for each axis. The SRV
        // starts at this mip, so its relative address is tile base OR axis bits.
        let mut used = element_bytes - 1;
        for (axis, limit) in [m.width.min(bw), m.height.min(bh)].into_iter().enumerate() {
            for bit in 0..8 {
                let at = 1 << bit;
                if at >= limit {
                    break;
                }
                let (x, y) = if axis == 0 { (at, 0) } else { (0, at) };
                let offset = layout.offset(mip, x, y, 0).ok()?.checked_sub(base)?;
                if !offset.is_power_of_two() || offset >= layout.alignment || offset & used != 0 {
                    return None;
                }
                used |= offset;
                params[8 + axis * 8 + bit] = u32::try_from(offset).ok()?;
            }
        }
        footprint.Offset = 0;
        Some(Self { params, input_bytes: input_bytes as usize, footprint })
    }
}

/// The tiled mip in upload memory. Its buffer is retired by the graphics
/// drain at the same submission boundary as the existing CPU uploads.
pub(crate) struct Prepared {
    pub(crate) raw: ID3D12Resource,
    raw_at: u64,
    plan: Plan,
    pass: &'static Pass,
}

pub(crate) fn prepare(
    layout: &Layout,
    mip: u32,
    source: &[u8],
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) -> Option<Prepared> {
    let plan = Plan::new(layout, mip, footprint, source.len())?;
    let pass = pass()?;
    let (raw, raw_at, data) = crate::texevents::upload_memory(plan.input_bytes as u64)?;
    if !raw_at.is_multiple_of(D3D12_RAW_UAV_SRV_BYTE_ALIGNMENT as u64) {
        return None;
    }
    // SAFETY: the staging reservation has input_bytes writable bytes.
    unsafe { std::ptr::copy_nonoverlapping(source.as_ptr(), data, plan.input_bytes) };
    // At info, so a release build's log shows whether the pass runs (Clancy 1.9.2): the first
    // read, then one in 4096.
    static DONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let done = DONE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if done == 1 || done.is_multiple_of(4096) {
        tracing::info!(reads = done, "mip detiling on the card (LARP_GPU_DETILE): reads sent to the pass since the start");
    }
    Some(Prepared { raw, raw_at, plan, pass })
}

impl Prepared {
    /// # Safety
    /// The list is open and will execute on the host's graphics queue.
    /// The destination is in COPY_DEST and both resources outlive the fence.
    pub(crate) unsafe fn record(
        &self,
        list: &ID3D12GraphicsCommandList,
        texture: &ID3D12Resource,
        subresource: u32,
    ) {
        // SAFETY: the caller serializes this work on the graphics queue.
        unsafe { self.pass.record(list, &self.plan, &self.raw, self.raw_at, texture, subresource) };
    }
}

impl Pass {
    /// Every invocation returns the scratch resource to COMMON after its
    /// texture copy. The single graphics queue orders these uses and all
    /// submissions share the same process-lifetime scratch buffer.
    unsafe fn record(
        &self,
        list: &ID3D12GraphicsCommandList,
        plan: &Plan,
        raw: &ID3D12Resource,
        raw_at: u64,
        texture: &ID3D12Resource,
        subresource: u32,
    ) {
        use crate::host::transition;
        // SAFETY: the plan bounds both raw views, and the caller is recording
        // on the graphics queue with the destination in COPY_DEST.
        unsafe {
            list.ResourceBarrier(&[transition(
                &self.scratch,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )]);
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(&self.pipeline);
            list.SetComputeRoot32BitConstants(0, PARAM_WORDS as u32, plan.params.as_ptr().cast(), 0);
            list.SetComputeRootShaderResourceView(1, raw.GetGPUVirtualAddress() + raw_at);
            list.SetComputeRootUnorderedAccessView(2, self.scratch.GetGPUVirtualAddress());
            list.Dispatch(plan.params[0].div_ceil(THREADS_X), plan.params[1], 1);
            list.ResourceBarrier(&[transition(
                &self.scratch,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: subresource },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.scratch),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: plan.footprint },
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.ResourceBarrier(&[transition(
                &self.scratch,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_COMMON,
            )]);
        }
    }
}

#[cfg(test)]
mod tests;
