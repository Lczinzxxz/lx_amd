//! The overlay renderer: DXGI hooks (`dxgi_hook`), Direct3D 12 drawing (`d3d12`), and the glue to the canvas
//! publication in `cac-render`. Nothing here runs under the loader lock; the worker thread installs it.
pub mod d3d12;
#[cfg(all(windows, feature = "testkit"))]
pub mod card_grab;
pub mod dxgi_hook;
