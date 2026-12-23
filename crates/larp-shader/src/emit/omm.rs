//! Opacity micromaps (OMM; DXR 1.2, `D3D12_RAYTRACING_TIER_1_2`) for
//! hardware-accelerated alpha-tested geometry traversal.
//!
//! An OMM gives each of a triangle's 4^level micro-triangles an opacity
//! state, so that the card's traversal skips transparent parts of an
//! alpha-tested triangle on its own and a `RayQuery` needs no software
//! alpha test there. What is here:
//!
//! - the micro-triangle layout (the space-filling "bird" curve over the
//!   triangle's barycentric grid) and the state packing;
//! - [`bake`]: states for a set of triangles from their per-vertex texture
//!   coordinates and an alpha lookup, with uniform triangles given the
//!   special indices instead of an OMM;
//! - the `d3d12.h` structures of Agility SDK 1.620 that the `windows` crate
//!   (0.62) does not have yet, field for field, with their sizes tested.
//!
//! Sources (public only): `d3d12.idl`/`d3d12.h` of the Microsoft.Direct3D.D3D12
//! 1.620.2 package (the structures, enums and constants), and the DirectX
//! Raytracing spec (github.com/microsoft/DirectX-Specs, `d3d/Raytracing.md`:
//! "Opacity micromaps", "Opacity micromap encoding", "RayQuery flags on pre
//! Shader Model 6.9 shaders"). The curve's index-to-barycentric code is the
//! public reference in the Vulkan specification's `VK_EXT_opacity_micromap`
//! chapter ("Micromap" reference code), which the D3D12 spec's figure
//! draws.

use std::sync::atomic::{AtomicU64, Ordering};

/// Micromaps baked and linked at run time, since the start. The translator
/// only replaces alpha-tested loops once this is above zero
/// ([`super::rayquery::rt_omm`]) unless `LARP_RT_OMM=experimental` or
/// `LARP_RT_OMM_REPLACE=1` overrides it.
static LINKED: AtomicU64 = AtomicU64::new(0);

/// Whether runtime OMM baking & BLAS linkage are requested (`LARP_RT_OMM=1|bake|experimental`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum OmmMode {
    Off,
    Bake,
    Experimental,
}

/// Whether the device can take micromaps (ray tracing tier 1.2), told by the host at its start.
static DEVICE_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The host says whether its device has ray tracing tier 1.2: micromaps (when asked for with
/// `LARP_RT_OMM=1`) are used there and never below it.
pub fn set_device_supports(on: bool) {
    DEVICE_OK.store(on, Ordering::Relaxed);
}

fn omm_mode() -> OmmMode {
    static MODE: std::sync::OnceLock<OmmMode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let val = std::env::var("LARP_RT_OMM")
            .ok();
        match val.as_deref() {
            Some("experimental") => OmmMode::Experimental,
            // 1, on or bake: baked and linked on a device that can take micromaps (tier 1.2).
            Some("1" | "on" | "bake") => OmmMode::Bake,
            // Unset (or 0, off): off. Clancy's port is on by default in his build, but it has not been
            // run on a ray tracing tier 1.2 card (RTX 40/50) here, and a wrong micromap link is a
            // device removal: it stays opt-in (`LARP_RT_OMM=1`) until it has been.
            _ => OmmMode::Off,
        }
    })
}

fn omm_replace_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_RT_OMM_REPLACE")
            .is_ok_and(|v| v == "1")
    })
}

/// Whether runtime OMM baking & BLAS linkage are requested (`LARP_RT_OMM=1|bake|experimental`).
pub fn rt_omm_bake_enabled() -> bool {
    omm_mode() != OmmMode::Off && DEVICE_OK.load(Ordering::Relaxed)
}

/// Whether shaders and compute PSOs may skip candidate alpha loops / enable OMM traversal
/// (`LARP_RT_OMM=experimental`, or `LARP_RT_OMM=1|bake` with `LARP_RT_OMM_REPLACE=1`).
pub fn rt_omm() -> bool {
    match omm_mode() {
        OmmMode::Off => false,
        OmmMode::Experimental => true,
        OmmMode::Bake => omm_replace_enabled(),
    }
}

/// Whether `LARP_RT_OMM=1|bake` is active without `LARP_RT_OMM_REPLACE=1`
/// (OMMs are baked & linked, while software alpha loops remain enabled).
pub fn rt_omm_refused() -> bool {
    rt_omm_bake_enabled() && omm_mode() == OmmMode::Bake && !omm_replace_enabled()
}

/// A micromap was baked and linked to a title BLAS geometry.
pub fn note_linked() {
    LINKED.fetch_add(1, Ordering::Relaxed);
}

/// How many micromaps have been baked and linked.
pub fn linked() -> u64 {
    LINKED.load(Ordering::Relaxed)
}

/// `D3D12_RAYTRACING_OPACITY_MICROMAP_OC1_MAX_SUBDIVISION_LEVEL`.
pub const MAX_LEVEL: u32 = 12;
/// `D3D12_RAYTRACING_OPACITY_MICROMAP_ARRAY_BYTE_ALIGNMENT`: the array's
/// destination and its input buffer.
pub const ARRAY_ALIGNMENT: u64 = 128;
/// `D3D12_RAYTRACING_OPACITY_MICROMAP_DESCS_BYTE_ALIGNMENT`.
pub const DESCS_ALIGNMENT: u64 = 4;

/// `D3D12_RAYTRACING_OPACITY_MICROMAP_STATE`.
pub mod state {
    pub const TRANSPARENT: u8 = 0;
    pub const OPAQUE: u8 = 1;
    pub const UNKNOWN_TRANSPARENT: u8 = 2;
    pub const UNKNOWN_OPAQUE: u8 = 3;
}

/// `D3D12_RAYTRACING_OPACITY_MICROMAP_SPECIAL_INDEX`: an index-buffer entry
/// that stands for a whole triangle of one state.
pub mod special {
    pub const FULLY_TRANSPARENT: i32 = -1;
    pub const FULLY_OPAQUE: i32 = -2;
    pub const FULLY_UNKNOWN_TRANSPARENT: i32 = -3;
    pub const FULLY_UNKNOWN_OPAQUE: i32 = -4;
}

/// `D3D12_RAYTRACING_OPACITY_MICROMAP_FORMAT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Format {
    /// `OC1_2_STATE`: one bit a micro-triangle, transparent or opaque.
    TwoState = 1,
    /// `OC1_4_STATE`: two bits, with the two unknown states.
    FourState = 2,
}

impl Format {
    pub fn bits(self) -> u32 {
        self as u32
    }
}

/// The `d3d12.h` (Agility 1.620) values this feature uses that the
/// `windows` crate does not define.
pub mod d3d12 {
    /// `D3D12_RAYTRACING_TIER_1_2`.
    pub const RAYTRACING_TIER_1_2: i32 = 12;
    /// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_OPACITY_MICROMAP_ARRAY`.
    pub const TYPE_OPACITY_MICROMAP_ARRAY: i32 = 2;
    /// `D3D12_RAYTRACING_GEOMETRY_TYPE_OMM_TRIANGLES`.
    pub const GEOMETRY_TYPE_OMM_TRIANGLES: i32 = 2;
    /// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_OMM_UPDATE`.
    pub const BUILD_FLAG_ALLOW_OMM_UPDATE: i32 = 0x40;
    /// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_DISABLE_OMMS`.
    pub const BUILD_FLAG_ALLOW_DISABLE_OMMS: i32 = 0x80;
    /// `D3D12_RAYTRACING_INSTANCE_FLAG_FORCE_OMM_2_STATE`.
    pub const INSTANCE_FLAG_FORCE_OMM_2_STATE: u32 = 0x10;
    /// `D3D12_RAYTRACING_INSTANCE_FLAG_DISABLE_OMMS`.
    pub const INSTANCE_FLAG_DISABLE_OMMS: u32 = 0x20;
    /// `D3D12_RAY_FLAG_FORCE_OMM_2_STATE`.
    pub const RAY_FLAG_FORCE_OMM_2_STATE: u32 = 0x400;
    /// `D3D12_PIPELINE_STATE_FLAG_RAYQUERY_ALLOW_OPACITY_MICROMAPS_ON_PRE_SM69_SHADERS`:
    /// a compute or graphics pipeline whose shaders are below SM 6.9 (ours
    /// are 6.6) lets their `RayQuery` objects see OMMs, as if each had
    /// `RAYQUERY_FLAG_ALLOW_OPACITY_MICROMAPS`. Without it, a query that
    /// meets an OMM is undefined (spec, "Opacity micromaps and TraceRayInline").
    pub const PIPELINE_FLAG_RAYQUERY_ALLOW_OMM_PRE_SM69: i32 = 0x80;
    /// `D3D12_FEATURE_D3D12_OPTIONS22` (`ShaderExecutionReorderingActuallyReorders`).
    pub const FEATURE_OPTIONS22: i32 = 65;

    /// `D3D12_FEATURE_DATA_D3D12_OPTIONS22`.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct Options22 {
        pub shader_execution_reordering_actually_reorders: i32,
        pub create_byte_offset_views_supported: i32,
        pub max_1d_dispatch_size: u32,
        pub max_1d_dispatch_mesh_size: u32,
    }

    /// `D3D12_RAYTRACING_OPACITY_MICROMAP_DESC` (`UINT ByteOffset;
    /// UINT SubdivisionLevel : 16; D3D12_RAYTRACING_OPACITY_MICROMAP_FORMAT
    /// Format : 16;`: the two bit fields share one 32-bit unit, level low).
    #[repr(C)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct OmmDesc {
        pub byte_offset: u32,
        pub level: u16,
        pub format: u16,
    }

    /// `D3D12_RAYTRACING_OPACITY_MICROMAP_HISTOGRAM_ENTRY`.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct HistogramEntry {
        pub count: u32,
        pub level: u32,
        pub format: u32,
    }

    /// `D3D12_RAYTRACING_OPACITY_MICROMAP_ARRAY_DESC`: what an OMM array
    /// build's inputs point at (`pOpacityMicromapArrayDesc`, in the union
    /// where a BLAS build has `pGeometryDescs`).
    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub struct ArrayDesc {
        pub histogram_entries: u32,
        pub histogram: *const HistogramEntry,
        /// 128-byte aligned, `NON_PIXEL_SHADER_RESOURCE`.
        pub input: u64,
        /// One [`OmmDesc`] each; 4-byte aligned address and stride.
        pub per_omm: u64,
        pub per_omm_stride: u64,
    }

    /// `D3D12_RAYTRACING_GEOMETRY_OMM_LINKAGE_DESC`.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Linkage {
        /// One index a triangle (or a special index); 0 is 1:1.
        pub index_buffer: u64,
        pub index_stride: u64,
        /// `DXGI_FORMAT`: R32_UINT, R16_UINT, R8_UINT or UNKNOWN.
        pub index_format: i32,
        pub base_location: u32,
        /// The built array (`RAYTRACING_ACCELERATION_STRUCTURE` state); read
        /// during traversal, so it must stay alive with the BLAS.
        pub array: u64,
    }

    /// `D3D12_RAYTRACING_GEOMETRY_OMM_TRIANGLES_DESC`: two pointers, in the
    /// geometry description's union where `Triangles` is.
    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub struct OmmTriangles {
        /// A `D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC`.
        pub triangles: *const core::ffi::c_void,
        pub linkage: *const Linkage,
    }
}

fn extract_even_bits(mut x: u32) -> u32 {
    x &= 0x5555_5555;
    x = (x | (x >> 1)) & 0x3333_3333;
    x = (x | (x >> 2)) & 0x0f0f_0f0f;
    x = (x | (x >> 4)) & 0x00ff_00ff;
    x = (x | (x >> 8)) & 0x0000_ffff;
    x
}

/// An exclusive prefix XOR.
fn prefix_eor(mut x: u32) -> u32 {
    x ^= x >> 1;
    x ^= x >> 2;
    x ^= x >> 4;
    x ^= x >> 8;
    x
}

/// Distance along the curve to discrete barycentrics.
fn index_to_dbary(index: u32) -> (u32, u32, u32) {
    let b0 = extract_even_bits(index);
    let b1 = extract_even_bits(index >> 1);
    let fx = prefix_eor(b0);
    let fy = prefix_eor(b0 & !b1);
    let t = fy ^ b1;
    let u = (fx & !t) | (b0 & !t) | (!b0 & !fx & t);
    let v = fy ^ b0;
    let w = (!fx & !t) | (b0 & !t) | (!b0 & fx & t);
    (u, v, w)
}

/// The corners of micro-triangle `index` of a triangle subdivided `level`
/// times, in the triangle's barycentric space: (u, v), the weights of its
/// second and third vertices (DXR's barycentrics x and y).
pub fn micro_triangle(index: u32, level: u32) -> [[f32; 2]; 3] {
    if level == 0 {
        return [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    }
    let (u, v, w) = index_to_dbary(index);
    let mask = (1u32 << level) - 1;
    let (mut iu, mut iv, iw) = (u & mask, v & mask, w & mask);
    let upright = (iu & 1) ^ (iv & 1) ^ (iw & 1) != 0;
    if !upright {
        iu += 1;
        iv += 1;
    }
    let scale = 1.0 / (1u32 << level) as f32;
    let d = if upright { scale } else { -scale };
    let (u, v) = (iu as f32 * scale, iv as f32 * scale);
    [[u, v], [u + d, v], [u, v + d]]
}

/// Whether `p` lies in triangle `t` (2D, either winding), at least `eps`
/// inside each edge.
fn inside(t: &[[f32; 2]; 3], p: [f32; 2], eps: f32) -> bool {
    let edge = |a: [f32; 2], b: [f32; 2]| {
        let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
        let len = (ex * ex + ey * ey).sqrt();
        (ex * (p[1] - a[1]) - ey * (p[0] - a[0])) / len
    };
    let d = [edge(t[0], t[1]), edge(t[1], t[2]), edge(t[2], t[0])];
    d.iter().all(|&x| x > eps) || d.iter().all(|&x| x < -eps)
}

/// The micro-triangle holding barycentrics `p`, if `p` is at least `eps`
/// from every micro-triangle edge (by search: for tests and checks).
pub fn micro_triangle_at(p: [f32; 2], level: u32, eps: f32) -> Option<u32> {
    (0..1u32 << (2 * level)).find(|&i| inside(&micro_triangle(i, level), p, eps))
}

/// Bytes of one OMM's states.
pub fn omm_bytes(level: u32, format: Format) -> usize {
    ((1usize << (2 * level)) * format.bits() as usize).div_ceil(8)
}

/// The state of micro-triangle `index` in one OMM's packed bytes
/// (`bits` a state, low bits first).
pub fn state_of(data: &[u8], index: u32, format: Format) -> u8 {
    let bits = format.bits();
    let at = index * bits;
    (data[(at / 8) as usize] >> (at % 8)) & ((1 << bits) - 1) as u8
}

fn set_state(data: &mut [u8], index: u32, format: Format, s: u8) {
    let at = index * format.bits();
    data[(at / 8) as usize] |= s << (at % 8);
}

/// An OMM array's inputs and the index buffer that links it to triangles.
#[derive(Debug, Clone, Default)]
pub struct Baked {
    /// Every OMM's packed states, each from a 4-byte boundary.
    pub data: Vec<u8>,
    pub descs: Vec<d3d12::OmmDesc>,
    pub histogram: Vec<d3d12::HistogramEntry>,
    /// One entry a triangle: its OMM, or a special index (R32_UINT bits).
    pub indices: Vec<i32>,
}

/// States for `triangles` (each its three vertices' texture coordinates)
/// at `level` in `format`, from `alpha` (the texture's alpha at a texture
/// coordinate, as the title's alpha test reads it) and the test's `cutoff`
/// (opaque at or above).
pub fn bake(triangles: &[[[f32; 2]; 3]], alpha: &dyn Fn([f32; 2]) -> f32, cutoff: f32, level: u32, format: Format) -> Baked {
    assert!(level <= MAX_LEVEL);
    let mut out = Baked::default();
    let count = 1u32 << (2 * level);
    let at = |t: &[[f32; 2]; 3], b: [f32; 2]| {
        let w0 = 1.0 - b[0] - b[1];
        [
            t[0][0] * w0 + t[1][0] * b[0] + t[2][0] * b[1],
            t[0][1] * w0 + t[1][1] * b[0] + t[2][1] * b[1],
        ]
    };
    for t in triangles {
        let mut data = vec![0u8; omm_bytes(level, format)];
        let (mut all_opaque, mut all_clear) = (true, true);
        for i in 0..count {
            let m = micro_triangle(i, level);
            let centre = [(m[0][0] + m[1][0] + m[2][0]) / 3.0, (m[0][1] + m[1][1] + m[2][1]) / 3.0];
            let c = alpha(at(t, centre)) >= cutoff;
            let corners = m.map(|p| alpha(at(t, p)) >= cutoff);
            let s = match (c && corners.iter().all(|&o| o), !c && corners.iter().all(|&o| !o), format) {
                (true, _, _) => state::OPAQUE,
                (_, true, _) => state::TRANSPARENT,
                (_, _, Format::TwoState) => u8::from(c),
                (_, _, Format::FourState) => {
                    if c {
                        state::UNKNOWN_OPAQUE
                    } else {
                        state::UNKNOWN_TRANSPARENT
                    }
                }
            };
            all_opaque &= s == state::OPAQUE;
            all_clear &= s == state::TRANSPARENT;
            set_state(&mut data, i, format, s);
        }
        if all_opaque {
            out.indices.push(special::FULLY_OPAQUE);
            continue;
        }
        if all_clear {
            out.indices.push(special::FULLY_TRANSPARENT);
            continue;
        }
        out.indices.push(out.descs.len() as i32);
        let offset = out.data.len().next_multiple_of(4);
        out.data.resize(offset, 0);
        out.data.extend(data);
        out.descs.push(d3d12::OmmDesc { byte_offset: offset as u32, level: level as u16, format: format as u16 });
    }
    if !out.descs.is_empty() {
        out.histogram.push(d3d12::HistogramEntry { count: out.descs.len() as u32, level, format: format as u32 });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_micro_triangles_tile_the_triangle() {
        for level in 0..=4u32 {
            let count = 1u32 << (2 * level);
            let area = 0.5 / count as f32;
            for i in 0..count {
                let m = micro_triangle(i, level);
                let a = ((m[1][0] - m[0][0]) * (m[2][1] - m[0][1]) - (m[2][0] - m[0][0]) * (m[1][1] - m[0][1])).abs() / 2.0;
                assert!((a - area).abs() < 1e-6, "level {level} index {i}: area {a}");
                for p in m {
                    assert!(p[0] >= -1e-6 && p[1] >= -1e-6 && p[0] + p[1] <= 1.0 + 1e-6, "level {level} index {i}: {m:?}");
                }
            }
            let n = 97;
            for x in 0..n {
                for y in 0..n - x {
                    let p = [(x as f32 + 0.31) / n as f32, (y as f32 + 0.17) / n as f32];
                    if p[0] + p[1] >= 1.0 {
                        continue;
                    }
                    let holders = (0..count).filter(|&i| inside(&micro_triangle(i, level), p, 1e-5)).count();
                    let near_edge = (0..count).all(|i| !inside(&micro_triangle(i, level), p, 1e-5))
                        && (0..count).any(|i| inside(&micro_triangle(i, level), p, -1e-5));
                    assert!(holders == 1 || near_edge, "level {level}: {p:?} in {holders}");
                }
            }
        }
    }

    #[test]
    fn neighbours_along_the_curve_touch() {
        for level in 1..=4u32 {
            for i in 1..1u32 << (2 * level) {
                let (a, b) = (micro_triangle(i - 1, level), micro_triangle(i, level));
                let shared = a.iter().filter(|p| b.iter().any(|q| (p[0] - q[0]).abs() < 1e-6 && (p[1] - q[1]).abs() < 1e-6)).count();
                assert!(shared >= 1, "level {level}: {} and {i}", i - 1);
            }
        }
    }

    #[test]
    fn states_pack_low_bits_first() {
        let mut d = vec![0u8; omm_bytes(2, Format::FourState)];
        assert_eq!(d.len(), 4);
        set_state(&mut d, 0, Format::FourState, state::UNKNOWN_OPAQUE);
        set_state(&mut d, 5, Format::FourState, state::OPAQUE);
        assert_eq!(d, [0b11, 0b0100, 0, 0]);
        assert_eq!(state_of(&d, 5, Format::FourState), state::OPAQUE);
        assert_eq!(omm_bytes(0, Format::TwoState), 1);
        assert_eq!(omm_bytes(3, Format::TwoState), 8);
    }

    #[test]
    fn uniform_triangles_take_special_indices() {
        let tri = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
        let half = |p: [f32; 2]| if p[0] < 0.5 { 1.0 } else { 0.0 };
        let b = bake(&[tri, tri, tri], &|_| 1.0, 0.5, 3, Format::TwoState);
        assert_eq!(b.indices, [special::FULLY_OPAQUE; 3]);
        assert!(b.descs.is_empty() && b.histogram.is_empty());
        let b = bake(&[tri, tri], &half, 0.5, 3, Format::FourState);
        assert_eq!(b.indices, [0, 1]);
        assert_eq!(b.descs[1], d3d12::OmmDesc { byte_offset: 16, level: 3, format: 2 });
        assert_eq!(b.histogram, [d3d12::HistogramEntry { count: 2, level: 3, format: 2 }]);
        let states: Vec<u8> = (0..64).map(|i| state_of(&b.data, i, Format::FourState)).collect();
        assert!(states.contains(&state::OPAQUE) && states.contains(&state::TRANSPARENT));
        assert!(states.iter().any(|&s| s >= state::UNKNOWN_TRANSPARENT));
    }

    #[test]
    fn the_structures_are_the_header_sizes() {
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<d3d12::OmmDesc>(), 8);
        assert_eq!(size_of::<d3d12::HistogramEntry>(), 12);
        assert_eq!(size_of::<d3d12::ArrayDesc>(), 40);
        assert_eq!(offset_of!(d3d12::ArrayDesc, input), 16);
        assert_eq!(size_of::<d3d12::Linkage>(), 32);
        assert_eq!(offset_of!(d3d12::Linkage, array), 24);
        assert_eq!(size_of::<d3d12::OmmTriangles>(), 16);
        assert_eq!(size_of::<d3d12::Options22>(), 16);
    }
}
