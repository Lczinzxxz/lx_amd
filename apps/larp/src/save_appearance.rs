//! The verified LX story plugin uses this ABI on its script thread.
use larp_hle::modules::save_appearance::{MAX_FILE, read_since, update};

#[unsafe(no_mangle)]
unsafe extern "system" fn lx_save_appearance_read_v1(
    epoch: u64, buffer: *mut u8, capacity: u32, size: *mut u32,
) -> u64 {
    if buffer.is_null() || size.is_null() || capacity as usize > MAX_FILE {
        return epoch;
    }
    // SAFETY: the caller owns the output buffer and count for this call.
    let bytes = unsafe { std::slice::from_raw_parts_mut(buffer, capacity as usize) };
    let (next, written) = read_since(epoch, bytes);
    unsafe { size.write(written as u32) };
    next
}

#[unsafe(no_mangle)]
unsafe extern "system" fn lx_save_appearance_set_v1(
    epoch: u64, character: u32, buffer: *const u8, size: u32,
) -> u32 {
    if buffer.is_null() || size as usize > MAX_FILE {
        return 0;
    }
    // SAFETY: the caller owns the readable bytes for this call.
    let bytes = unsafe { std::slice::from_raw_parts(buffer, size as usize) };
    u32::from(update(epoch, character, bytes))
}
