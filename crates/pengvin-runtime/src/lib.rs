pub mod hud;
pub mod route;
mod native_catalog;
pub mod mods;
pub mod phone;
pub mod rebind;
pub mod script_hook;
pub mod pool_watch;
pub mod model_refs;
pub mod settings;
pub mod flight_check;
mod geometry_probe;
pub mod presence;
mod vehicle_seat;
pub use route::tour::{TourPad, tour_pad, tour_stick};

#[cfg(test)]
pengvin_vk::attach_console_side!(pengvin_vk::console_side::NoConsole);
