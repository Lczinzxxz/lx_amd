//! No-op stub for PengVIn's `pengvin_gpu::d3d12x::texture_override` on the standalone Windows DLL.
//!
//! On Windows/Vodka, Villain Wear runs as a `winmm.dll` proxy without PengVIn's D3D12 texture
//! upload interceptor, so GPU BC7 texture-override features (iris tint, mask texture stamps, and
//! addon BC7 UV shaders) safely report disabled / no-op.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EyeScope {
    Lead,
    Global,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lead {
    Lucia,
    Jason,
}

pub fn set_eye_scope(_scope: EyeScope) {}

pub fn set_eye_colour(_lead: Lead, _rgb: Option<[u8; 3]>) -> bool {
    false
}

pub fn set_player_eye(_rgb: Option<[u8; 3]>) -> bool {
    false
}

pub fn private_eye_texture() -> u64 {
    0
}
