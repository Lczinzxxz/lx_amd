//! The block-level texture recolour shared with PengVIn (`crates/pengvin-gpu/src/d3d12x/texture_override`): BC1 / BC7
//! codecs, the fur-mask zone and eye-stamp logic, and the tiled-image walker. Included by path, not copied, so both
//! builds draw the same pixels. The Windows build runs it on a texture's bytes as they sit in the title's pool file,
//! before they are written to our own pool file; PengVIn runs it on landing streams.

#![allow(dead_code)]

// the layout module of pengvin-formats (self-contained; its crate needs a newer rustc than this build uses)
#[allow(unused_imports)]
#[path = "../../../../crates/pengvin-formats/src/texture.rs"]
pub mod texture;
#[path = "../../../../crates/pengvin-gpu/src/d3d12x/texture_override/bc1.rs"]
pub mod bc1;
#[path = "../../../../crates/pengvin-gpu/src/d3d12x/texture_override/bc7.rs"]
pub mod bc7;
#[path = "../../../../crates/pengvin-gpu/src/d3d12x/texture_override/blocks.rs"]
pub mod blocks;
#[path = "../../../../crates/pengvin-gpu/src/d3d12x/texture_override/recolour.rs"]
pub mod recolour;

use blocks::encode_changed_by;
