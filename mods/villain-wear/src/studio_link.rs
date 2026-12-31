//! The only door from the overlay's UI thread to the read-only studio adapter (`studio_ui = on`): two re-exports from
//! `gate_feed`, nothing else. It starts nothing (the adapter is started only by `studio_adapter = on` in `lib.rs`),
//! writes nothing and calls nothing in the game. `with_studio` hands a closure the adapter's machine, its read-only
//! `World` and its record store, never blocking the pump; `studio_running` says whether an adapter exists. It is a
//! separate file so `overlay.rs` keeps naming no `gate_feed::` item (the `stage1_wiring` audit), and so the audit can
//! check this door by name.

pub use crate::gate_feed::{studio_running, with_studio};
