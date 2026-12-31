pub fn bytes(address: usize, out: &mut [u8]) -> bool {
    crate::mem::bytes(address, out)
}

pub fn u8(address: usize) -> Option<u8> {
    crate::mem::u8(address)
}

pub fn u32(address: usize) -> Option<u32> {
    crate::mem::u32(address)
}

pub fn write_u32(address: usize, value: u32) -> bool {
    crate::mem::write_bytes(address, &value.to_le_bytes())
}

pub fn u64(address: usize) -> Option<u64> {
    crate::mem::u64(address)
}
