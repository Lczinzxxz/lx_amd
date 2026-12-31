//! `card_chip DDDD:BB:DD.F`: what the kernel's driver tells of the card in that PCI slot.
fn main() {
    let slot = std::env::args().nth(1).unwrap_or_default();
    println!("{:#x?}", pengvin_linux::drm::amdgpu_device_info_at_pci(&slot));
}
