//! The player's vehicle reference tells the keyboard which map to use.

#[cfg(windows)]
static VEHICLE_SLOT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

#[cfg(windows)]
pub(super) fn install(address: usize) {
    let _ = VEHICLE_SLOT.set(address);
}

#[cfg(windows)]
#[derive(Default)]
pub(super) struct VehicleContext {
    next_sample: u64,
    previous: Option<bool>,
    confirmed: Option<bool>,
}

#[cfg(windows)]
impl VehicleContext {
    pub(super) fn sample(&mut self, now: u64) -> Option<bool> {
        let &address = VEHICLE_SLOT.get()?;
        if now >= self.next_sample {
            self.next_sample = now.saturating_add(24_000);
            let reading = read_vehicle(address);
            if reading == self.previous {
                self.confirmed = reading;
            }
            self.previous = reading;
        }
        self.confirmed
    }
}

#[cfg(windows)]
fn read_vehicle(address: usize) -> Option<bool> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut value = 0u64;
    let mut read = 0;
    // SAFETY: Windows reads one word in this process into a sized buffer.
    // An unmapped page makes the call fail.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            address as *const _,
            (&mut value as *mut u64).cast(),
            size_of::<u64>(),
            &mut read,
        )
    };
    if ok == 0 || read != size_of::<u64>() {
        return None;
    }
    match value {
        0 => Some(false),
        p if (0x1_0000..0x8000_0000_0000).contains(&p) && p % 8 == 0 => Some(true),
        _ => None,
    }
}

#[cfg(not(windows))]
#[derive(Default)]
pub(super) struct VehicleContext;

#[cfg(not(windows))]
impl VehicleContext {
    pub(super) fn sample(&mut self, _: u64) -> Option<bool> {
        None
    }
}
