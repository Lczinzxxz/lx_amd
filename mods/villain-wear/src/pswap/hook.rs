pub use crate::hook::{Before, Patch, Regs, call_site_ok, is_call_to};

pub fn redirect_call(
    site: usize,
    target: usize,
    before: Before,
    skippable: bool,
    what: &'static str,
) -> Result<Patch, String> {
    crate::hook::redirect_call(site, target, before, skippable, what)
}

pub fn hook_entry(
    entry: usize,
    prologue: &[u8],
    before: Before,
    what: &'static str,
) -> Result<Patch, String> {
    crate::hook::hook_entry_chainable(entry, prologue, before, what).map(|(p, _)| p)
}

pub fn write_live(patches: &[Patch]) -> Result<(), String> {
    crate::hook::write_live(patches).map(|_| ()).map_err(|e| e.to_string())
}
