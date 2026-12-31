use super::{Function, checks};

/// The allocator class of the title's three start heaps (`sysMemSimpleAllocator`, vtable
/// `0x146187fe0`), for `dev.gpu.start_heaps_on_demand` (`pengvin_hle::start_heaps`).
#[derive(Debug, Clone, Copy)]
pub struct StartHeaps {
    /// `0x144db8170`, whole: null for size 0, else on to [`StartHeaps::allocation`], which has no
    /// other caller.
    pub allocate: Function,
    /// Takes and lets go of the allocator's lock; the thread that holds it may take it again.
    pub lock: Function,
    pub unlock: Function,
}

impl StartHeaps {
    /// Where `allocate`'s `jne` leads.
    pub fn allocation(&self) -> usize {
        super::rel32(self.allocate.rva + 9, self.allocate.entry, 5)
    }
}

checks! { StartHeaps { allocate, lock, unlock } }
