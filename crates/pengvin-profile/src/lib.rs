#![warn(clippy::undocumented_unsafe_blocks)]

#[cfg(any(feature = "read", feature = "record"))]
pub mod format;
pub mod lines;
#[cfg(any(feature = "read", feature = "record"))]
pub mod names;
#[cfg(feature = "read")]
pub mod read;
// The recorder is perf_event_open and ELF, Linux only; reading recordings works everywhere.
#[cfg(all(feature = "record", unix))]
pub mod record;
#[cfg(any(feature = "read", feature = "record"))]
pub mod schema;
pub mod symbols;
pub mod unwind;

pub const EXTENSION: &str = "pvprof";
