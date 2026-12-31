pub mod ftz_probe;
pub mod mesh_abi;
pub mod target;

pub const PUSH_DWORDS: u32 = 16;
pub const NIR_VERSION: u32 = 1;
pub const NUMBERED_VERSION: u32 = 3;
pub const RECODE_VERSION: u32 = 2;

pub const HEADER_STAMP: [(usize, u32, u32, u32); 4] =
    [(1, 25, 6, 0), (3, 24, 3, 6), (4, 29, 3, 9), (7, 24, 8, 12)];
pub const HEADER_MARK: usize = 1;

pub use mesh_abi::{MESH_GROUPS, MESH_ROW_COUNT};
pub use target::{
    Addresses, DenormIndependence, Descriptors, HostGfx, LdsLimits, NvkFeatures, PixelPaths,
    RayNodes, ShaderStage, Target, Wave64, WholeWaves,
};
