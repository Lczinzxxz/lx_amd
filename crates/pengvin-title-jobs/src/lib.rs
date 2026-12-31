pub mod ahead;
pub mod map_types;
pub mod mixer;
pub mod native_jobs;
pub mod native_tables;
pub mod skins;

#[cfg(test)]
pengvin_vk::attach_console_side!(pengvin_vk::console_side::NoConsole);
