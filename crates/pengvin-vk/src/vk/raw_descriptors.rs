//! (Test) Are the 16 bytes the driver gives for a buffer (`VK_EXT_descriptor_buffer`) the card's own buffer descriptor, and may we write them ourselves?
//! If so, the title's buffer descriptors can be handed to the card, and its programs need no software for the limits, the
//! strides and the formats. The program below is `raw_descriptors.comp` beside this file.
use ash::vk::{self as avk, Handle};

use super::context::VkContext;

const SLOTS: u64 = 64;
const SLOT: usize = 4;
const FIRST: u32 = 0x3f80_1000;

#[rustfmt::skip]
const PROGRAM: &[u32] = &[
    0x0723_0203, 0x0001_0600, 0x0008_000b, 0x0000_006d, 0x0000_0000, 0x0002_0011, 0x0000_0001, 0x0002_0011,
    0x0000_002e, 0x0002_0011, 0x0000_14b6, 0x0002_0011, 0x0000_14b8, 0x0002_0011, 0x0000_14e3, 0x0006_000b,
    0x0000_0001, 0x4c53_4c47, 0x6474_732e, 0x3035_342e, 0x0000_0000, 0x0003_000e, 0x0000_14e4, 0x0000_0001,
    0x0009_000f, 0x0000_0005, 0x0000_0004, 0x6e69_616d, 0x0000_0000, 0x0000_000d, 0x0000_001e, 0x0000_0039,
    0x0000_004c, 0x0006_0010, 0x0000_0004, 0x0000_0011, 0x0000_0001, 0x0000_0001, 0x0000_0001, 0x0003_0047,
    0x0000_0009, 0x0000_0002, 0x0005_0048, 0x0000_0009, 0x0000_0000, 0x0000_0023, 0x0000_0000, 0x0005_0048,
    0x0000_0009, 0x0000_0001, 0x0000_0023, 0x0000_0008, 0x0005_0048, 0x0000_0009, 0x0000_0002, 0x0000_0023,
    0x0000_000c, 0x0005_0048, 0x0000_0009, 0x0000_0003, 0x0000_0023, 0x0000_0010, 0x0003_0047, 0x0000_000b,
    0x0000_0002, 0x0005_0048, 0x0000_000b, 0x0000_0000, 0x0000_0023, 0x0000_0000, 0x0004_0047, 0x0000_001e,
    0x0000_0021, 0x0000_0000, 0x0004_0047, 0x0000_001e, 0x0000_0022, 0x0000_0000, 0x0004_0047, 0x0000_0039,
    0x0000_0021, 0x0000_0000, 0x0004_0047, 0x0000_0039, 0x0000_0022, 0x0000_0000, 0x0004_0047, 0x0000_0048,
    0x0000_0006, 0x0000_0004, 0x0003_0047, 0x0000_0049, 0x0000_0002, 0x0004_0048, 0x0000_0049, 0x0000_0000,
    0x0000_0018, 0x0005_0048, 0x0000_0049, 0x0000_0000, 0x0000_0023, 0x0000_0000, 0x0003_0047, 0x0000_004c,
    0x0000_0018, 0x0004_0047, 0x0000_004c, 0x0000_0021, 0x0000_0000, 0x0004_0047, 0x0000_004c, 0x0000_0022,
    0x0000_0001, 0x0002_0013, 0x0000_0002, 0x0003_0021, 0x0000_0003, 0x0000_0002, 0x0003_0027, 0x0000_0006,
    0x0000_14e5, 0x0004_0015, 0x0000_0007, 0x0000_0020, 0x0000_0000, 0x0004_0015, 0x0000_0008, 0x0000_0020,
    0x0000_0001, 0x0006_001e, 0x0000_0009, 0x0000_0006, 0x0000_0007, 0x0000_0007, 0x0000_0008, 0x0004_0017,
    0x0000_000a, 0x0000_0007, 0x0000_0004, 0x0003_001e, 0x0000_000b, 0x0000_000a, 0x0004_0020, 0x0000_0006,
    0x0000_14e5, 0x0000_000b, 0x0004_0020, 0x0000_000c, 0x0000_0009, 0x0000_0009, 0x0004_003b, 0x0000_000c,
    0x0000_000d, 0x0000_0009, 0x0004_002b, 0x0000_0008, 0x0000_000e, 0x0000_0001, 0x0004_0020, 0x0000_000f,
    0x0000_0009, 0x0000_0007, 0x0004_002b, 0x0000_0007, 0x0000_0012, 0x0000_0000, 0x0002_0014, 0x0000_0013,
    0x0004_002b, 0x0000_0008, 0x0000_0017, 0x0000_0000, 0x0004_0020, 0x0000_0018, 0x0000_0009, 0x0000_0006,
    0x0009_0019, 0x0000_001b, 0x0000_0007, 0x0000_0005, 0x0000_0000, 0x0000_0000, 0x0000_0000, 0x0000_0001,
    0x0000_0000, 0x0003_001d, 0x0000_001c, 0x0000_001b, 0x0004_0020, 0x0000_001d, 0x0000_0000, 0x0000_001c,
    0x0004_003b, 0x0000_001d, 0x0000_001e, 0x0000_0000, 0x0004_002b, 0x0000_0008, 0x0000_001f, 0x0000_0002,
    0x0004_0020, 0x0000_0022, 0x0000_0000, 0x0000_001b, 0x0004_002b, 0x0000_0008, 0x0000_0025, 0x0000_0003,
    0x0004_0020, 0x0000_0026, 0x0000_0009, 0x0000_0008, 0x0004_0020, 0x0000_002a, 0x0000_14e5, 0x0000_000a,
    0x0004_002b, 0x0000_0007, 0x0000_002f, 0x0000_0001, 0x0003_0016, 0x0000_0035, 0x0000_0020, 0x0009_0019,
    0x0000_0036, 0x0000_0035, 0x0000_0005, 0x0000_0000, 0x0000_0000, 0x0000_0000, 0x0000_0001, 0x0000_0000,
    0x0003_001d, 0x0000_0037, 0x0000_0036, 0x0004_0020, 0x0000_0038, 0x0000_0000, 0x0000_0037, 0x0004_003b,
    0x0000_0038, 0x0000_0039, 0x0000_0000, 0x0004_0020, 0x0000_003c, 0x0000_0000, 0x0000_0036, 0x0004_0017,
    0x0000_0041, 0x0000_0035, 0x0000_0004, 0x0003_001d, 0x0000_0048, 0x0000_0007, 0x0003_001e, 0x0000_0049,
    0x0000_0048, 0x0003_001d, 0x0000_004a, 0x0000_0049, 0x0004_0020, 0x0000_004b, 0x0000_000c, 0x0000_004a,
    0x0004_003b, 0x0000_004b, 0x0000_004c, 0x0000_000c, 0x0004_0020, 0x0000_0051, 0x0000_000c, 0x0000_0007,
    0x0004_0017, 0x0000_006b, 0x0000_0007, 0x0000_0003, 0x0006_002c, 0x0000_006b, 0x0000_006c, 0x0000_002f,
    0x0000_002f, 0x0000_002f, 0x0005_0036, 0x0000_0002, 0x0000_0004, 0x0000_0000, 0x0000_0003, 0x0002_00f8,
    0x0000_0005, 0x0005_0041, 0x0000_000f, 0x0000_0010, 0x0000_000d, 0x0000_000e, 0x0004_003d, 0x0000_0007,
    0x0000_0011, 0x0000_0010, 0x0005_00aa, 0x0000_0013, 0x0000_0014, 0x0000_0011, 0x0000_0012, 0x0003_00f7,
    0x0000_0016, 0x0000_0000, 0x0004_00fa, 0x0000_0014, 0x0000_0015, 0x0000_002c, 0x0002_00f8, 0x0000_0015,
    0x0005_0041, 0x0000_0018, 0x0000_0019, 0x0000_000d, 0x0000_0017, 0x0004_003d, 0x0000_0006, 0x0000_001a,
    0x0000_0019, 0x0005_0041, 0x0000_000f, 0x0000_0020, 0x0000_000d, 0x0000_001f, 0x0004_003d, 0x0000_0007,
    0x0000_0021, 0x0000_0020, 0x0005_0041, 0x0000_0022, 0x0000_0023, 0x0000_001e, 0x0000_0021, 0x0004_003d,
    0x0000_001b, 0x0000_0024, 0x0000_0023, 0x0005_0041, 0x0000_0026, 0x0000_0027, 0x0000_000d, 0x0000_0025,
    0x0004_003d, 0x0000_0008, 0x0000_0028, 0x0000_0027, 0x0006_005f, 0x0000_000a, 0x0000_0029, 0x0000_0024,
    0x0000_0028, 0x0000_2000, 0x0005_0041, 0x0000_002a, 0x0000_002b, 0x0000_001a, 0x0000_0017, 0x0005_003e,
    0x0000_002b, 0x0000_0029, 0x0000_0002, 0x0000_0010, 0x0002_00f9, 0x0000_0016, 0x0002_00f8, 0x0000_002c,
    0x0005_0041, 0x0000_000f, 0x0000_002d, 0x0000_000d, 0x0000_000e, 0x0004_003d, 0x0000_0007, 0x0000_002e,
    0x0000_002d, 0x0005_00aa, 0x0000_0013, 0x0000_0030, 0x0000_002e, 0x0000_002f, 0x0003_00f7, 0x0000_0032,
    0x0000_0000, 0x0004_00fa, 0x0000_0030, 0x0000_0031, 0x0000_0045, 0x0002_00f8, 0x0000_0031, 0x0005_0041,
    0x0000_0018, 0x0000_0033, 0x0000_000d, 0x0000_0017, 0x0004_003d, 0x0000_0006, 0x0000_0034, 0x0000_0033,
    0x0005_0041, 0x0000_000f, 0x0000_003a, 0x0000_000d, 0x0000_001f, 0x0004_003d, 0x0000_0007, 0x0000_003b,
    0x0000_003a, 0x0005_0041, 0x0000_003c, 0x0000_003d, 0x0000_0039, 0x0000_003b, 0x0004_003d, 0x0000_0036,
    0x0000_003e, 0x0000_003d, 0x0005_0041, 0x0000_0026, 0x0000_003f, 0x0000_000d, 0x0000_0025, 0x0004_003d,
    0x0000_0008, 0x0000_0040, 0x0000_003f, 0x0005_005f, 0x0000_0041, 0x0000_0042, 0x0000_003e, 0x0000_0040,
    0x0004_007c, 0x0000_000a, 0x0000_0043, 0x0000_0042, 0x0005_0041, 0x0000_002a, 0x0000_0044, 0x0000_0034,
    0x0000_0017, 0x0005_003e, 0x0000_0044, 0x0000_0043, 0x0000_0002, 0x0000_0010, 0x0002_00f9, 0x0000_0032,
    0x0002_00f8, 0x0000_0045, 0x0005_0041, 0x0000_0018, 0x0000_0046, 0x0000_000d, 0x0000_0017, 0x0004_003d,
    0x0000_0006, 0x0000_0047, 0x0000_0046, 0x0005_0041, 0x0000_000f, 0x0000_004d, 0x0000_000d, 0x0000_001f,
    0x0004_003d, 0x0000_0007, 0x0000_004e, 0x0000_004d, 0x0005_0041, 0x0000_0026, 0x0000_004f, 0x0000_000d,
    0x0000_0025, 0x0004_003d, 0x0000_0008, 0x0000_0050, 0x0000_004f, 0x0007_0041, 0x0000_0051, 0x0000_0052,
    0x0000_004c, 0x0000_004e, 0x0000_0017, 0x0000_0050, 0x0004_003d, 0x0000_0007, 0x0000_0053, 0x0000_0052,
    0x0005_0041, 0x0000_000f, 0x0000_0054, 0x0000_000d, 0x0000_001f, 0x0004_003d, 0x0000_0007, 0x0000_0055,
    0x0000_0054, 0x0005_0041, 0x0000_0026, 0x0000_0056, 0x0000_000d, 0x0000_0025, 0x0004_003d, 0x0000_0008,
    0x0000_0057, 0x0000_0056, 0x0005_0080, 0x0000_0008, 0x0000_0058, 0x0000_0057, 0x0000_000e, 0x0007_0041,
    0x0000_0051, 0x0000_0059, 0x0000_004c, 0x0000_0055, 0x0000_0017, 0x0000_0058, 0x0004_003d, 0x0000_0007,
    0x0000_005a, 0x0000_0059, 0x0005_0041, 0x0000_000f, 0x0000_005b, 0x0000_000d, 0x0000_001f, 0x0004_003d,
    0x0000_0007, 0x0000_005c, 0x0000_005b, 0x0005_0041, 0x0000_0026, 0x0000_005d, 0x0000_000d, 0x0000_0025,
    0x0004_003d, 0x0000_0008, 0x0000_005e, 0x0000_005d, 0x0005_0080, 0x0000_0008, 0x0000_005f, 0x0000_005e,
    0x0000_001f, 0x0007_0041, 0x0000_0051, 0x0000_0060, 0x0000_004c, 0x0000_005c, 0x0000_0017, 0x0000_005f,
    0x0004_003d, 0x0000_0007, 0x0000_0061, 0x0000_0060, 0x0005_0041, 0x0000_000f, 0x0000_0062, 0x0000_000d,
    0x0000_001f, 0x0004_003d, 0x0000_0007, 0x0000_0063, 0x0000_0062, 0x0005_0041, 0x0000_0026, 0x0000_0064,
    0x0000_000d, 0x0000_0025, 0x0004_003d, 0x0000_0008, 0x0000_0065, 0x0000_0064, 0x0005_0080, 0x0000_0008,
    0x0000_0066, 0x0000_0065, 0x0000_0025, 0x0007_0041, 0x0000_0051, 0x0000_0067, 0x0000_004c, 0x0000_0063,
    0x0000_0017, 0x0000_0066, 0x0004_003d, 0x0000_0007, 0x0000_0068, 0x0000_0067, 0x0007_0050, 0x0000_000a,
    0x0000_0069, 0x0000_0053, 0x0000_005a, 0x0000_0061, 0x0000_0068, 0x0005_0041, 0x0000_002a, 0x0000_006a,
    0x0000_0047, 0x0000_0017, 0x0005_003e, 0x0000_006a, 0x0000_0069, 0x0000_0002, 0x0000_0010, 0x0002_00f9,
    0x0000_0032, 0x0002_00f8, 0x0000_0032, 0x0002_00f9, 0x0000_0016, 0x0002_00f8, 0x0000_0016, 0x0001_00fd,
    0x0001_0038,
];

struct Try {
    what: &'static str,
    slot: usize,
    /// 0 formatted integers, 1 formatted reals, 2 plain words.
    kind: u32,
    at: i32,
    want: [u32; 4],
}

/// Prints the driver's words, then each try and whether it read what the card's own rules say it should.
pub fn check(ctx: &VkContext) -> Result<(), String> {
    #[cfg(windows)]
    if std::env::var_os("PENGVIN_CARD_ADDRESSES").is_some() {
        use super::card_addresses as own;
        const LOW: u64 = 4 << 20;
        const TOP: u64 = 1 << 37;
        for k in 0..16u64 {
            let (lo, hi) = (k << 28, (k + 1) << 28);
            eprintln!("reserve {lo:#x}..{hi:#x}: {:x?}", own::take(lo.max(LOW), hi - lo.max(LOW), 0));
        }
        for (lo, hi) in [(LOW, 1 << 32), (2 << 32, TOP)] {
            eprintln!("reserve {lo:#x}..{hi:#x}: {:x?}", own::take(lo, hi - lo, 0));
        }
    }
    // SAFETY: the context's own device, loaded through its own loader; everything made here is destroyed after the wait.
    unsafe { run(ctx) }
}

unsafe fn run(ctx: &VkContext) -> Result<(), String> {
    let get = ctx.inst.get_device_proc_addr;
    let mut load = |name: &std::ffi::CStr| unsafe { get(ctx.device, name.as_ptr()) }.map_or(std::ptr::null(), |f| f as *const std::ffi::c_void);
    let raw = avk::Device::from_raw(ctx.device as u64);
    // The device was made with the extension, or there is nothing to ask.
    if load(c"vkGetDescriptorEXT").is_null() {
        return Err("this driver has no VK_EXT_descriptor_buffer".into());
    }
    let dev = unsafe { ash::Device::load_with(&mut load, raw) };
    let ext = ash::ext::descriptor_buffer::DeviceFn::load(&mut load);
    let fail = |what: &'static str| move |why: avk::Result| format!("{what}: {why}");
    let host = (avk::MemoryPropertyFlags::HOST_VISIBLE | avk::MemoryPropertyFlags::HOST_COHERENT).as_raw();
    let make = |size: u64, usage: avk::BufferUsageFlags| ctx.create_buffer(size, usage.as_raw(), host, true).map_err(|why| why.to_string());
    type Use = avk::BufferUsageFlags;
    let source = make(4096, Use::STORAGE_BUFFER | Use::UNIFORM_TEXEL_BUFFER | Use::STORAGE_TEXEL_BUFFER)?;
    let table = make(SLOTS * 16, Use::RESOURCE_DESCRIPTOR_BUFFER_EXT | Use::TRANSFER_DST)?;
    let later = make(256, Use::TRANSFER_SRC)?;
    let out = make(4096, Use::STORAGE_BUFFER)?;
    #[cfg(windows)]
    let source_at = if std::env::var_os("PENGVIN_CARD_ADDRESSES").is_some() {
        let page = source.device_address & !0xffff;
        super::card_addresses::also_at(page, 0x9_1234_0000, 0x1000)? + (source.device_address - page)
    } else { source.device_address };
    #[cfg(not(windows))]
    let source_at = source.device_address;
    std::thread::sleep(std::time::Duration::from_millis(200));
    let word = |i: u32| FIRST + i;
    for i in 0..1024 {
        unsafe { source.mapped.cast::<u32>().add(i as usize).write_volatile(word(i)) };
        unsafe { out.mapped.cast::<u32>().add(i as usize).write_volatile(0xdead_0001) };
    }
    let given = |kind: avk::DescriptorType, format: avk::Format, range: u64| {
        let at = avk::DescriptorAddressInfoEXT::default().address(source.device_address).range(range).format(format);
        let data = match kind {
            avk::DescriptorType::STORAGE_BUFFER => avk::DescriptorDataEXT { p_storage_buffer: &raw const at },
            _ => avk::DescriptorDataEXT { p_uniform_texel_buffer: &raw const at },
        };
        let info = avk::DescriptorGetInfoEXT { ty: kind, data, ..Default::default() };
        let mut words = [0u32; SLOT];
        unsafe { (ext.get_descriptor_ext)(raw, &raw const info, 16, words.as_mut_ptr().cast()) };
        words[0] = source_at as u32;
        words[1] = words[1] & 0xffff_0000 | (source_at >> 32) as u32;
        words
    };
    let texel = avk::DescriptorType::UNIFORM_TEXEL_BUFFER;
    let whole = given(texel, avk::Format::R32G32B32A32_UINT, 256);
    let plain = given(avk::DescriptorType::STORAGE_BUFFER, avk::Format::UNDEFINED, 256);
    let bytes = given(texel, avk::Format::R8G8B8A8_UNORM, 256);
    let single = given(texel, avk::Format::R32_UINT, 256);
    let halves = given(texel, avk::Format::R16G16_SFLOAT, 256);
    eprintln!("buffer at {:#x}, 256 bytes; the driver's words:", source.device_address);
    for (name, w) in [("R32G32B32A32_UINT", whole), ("storage buffer", plain), ("R8G8B8A8_UNORM", bytes), ("R32_UINT", single), ("R16G16_SFLOAT", halves)] {
        eprintln!("  {name:18} {:08x} {:08x} {:08x} {:08x}", w[0], w[1], w[2], w[3]);
    }
    let edit = |mut w: [u32; 4], base: u32, stride: Option<u32>, records: Option<u32>| {
        w[0] += base;
        if let Some(stride) = stride {
            w[1] = (w[1] & 0xc000_ffff) | stride << 16;
        }
        w[2] = records.unwrap_or(w[2]);
        w
    };
    let slots = [
        whole, plain, bytes,
        edit(whole, 256, None, None),      // 3: moved
        edit(plain, 256, None, None),      // 4: moved
        edit(whole, 0, None, Some(2)),     // 5: two records
        edit(plain, 0, None, Some(8)),     // 6: eight bytes
        edit(whole, 0, Some(32), Some(8)), // 7: records of 32 bytes, the first 16 read
        edit(single, 4, Some(48), Some(5)),// 8: one field of records of 48 bytes
        [0; 4],                            // 9: written by the card in the same list
        [0; 4],                            // 10: the title's empty descriptor
    ];
    for (i, w) in slots.iter().enumerate() {
        unsafe { table.mapped.cast::<[u32; 4]>().add(i).write_volatile(*w) };
    }
    unsafe { later.mapped.cast::<[u32; 4]>().write_volatile(edit(plain, 512, None, None)) };
    let four = |i: u32| [word(i), word(i + 1), word(i + 2), word(i + 3)];
    let unorm = |w: u32| [0, 8, 16, 24].map(|s| ((w >> s & 0xff) as f32 / 255.0).to_bits());
    let tries = [
        Try { what: "the driver's, formatted", slot: 0, kind: 0, at: 1, want: four(4) },
        Try { what: "the driver's, plain", slot: 1, kind: 2, at: 4, want: four(4) },
        Try { what: "the driver's, bytes as reals", slot: 2, kind: 1, at: 3, want: unorm(word(3)) },
        Try { what: "ours: moved, formatted", slot: 3, kind: 0, at: 1, want: four(68) },
        Try { what: "ours: moved, plain", slot: 4, kind: 2, at: 4, want: four(68) },
        Try { what: "ours: two records, the second", slot: 5, kind: 0, at: 1, want: four(4) },
        Try { what: "ours: two records, the third", slot: 5, kind: 0, at: 2, want: [0; 4] },
        Try { what: "ours: eight bytes, plain", slot: 6, kind: 2, at: 0, want: [word(0), word(1), 0, 0] },
        Try { what: "ours: stride 32", slot: 7, kind: 0, at: 3, want: four(24) },
        Try { what: "ours: stride 48, one word", slot: 8, kind: 0, at: 2, want: [word(25), 0, 0, 1] },
        Try { what: "ours: stride 48, past the end", slot: 8, kind: 0, at: 5, want: [0, 0, 0, 1] },
        Try { what: "ours, written by the card just before", slot: 9, kind: 2, at: 0, want: four(128) },
        Try { what: "an empty one, plain", slot: 10, kind: 2, at: 0, want: [0; 4] },
        Try { what: "an empty one, formatted", slot: 10, kind: 0, at: 0, want: [0; 4] },
    ];
    let set_layout = |kind: avk::DescriptorType| {
        let binding = [avk::DescriptorSetLayoutBinding::default().descriptor_type(kind).descriptor_count(SLOTS as u32).stage_flags(avk::ShaderStageFlags::COMPUTE)];
        let info = avk::DescriptorSetLayoutCreateInfo::default().flags(avk::DescriptorSetLayoutCreateFlags::DESCRIPTOR_BUFFER_EXT).bindings(&binding);
        unsafe { dev.create_descriptor_set_layout(&info, None) }.map_err(fail("set layout"))
    };
    let sets = [set_layout(texel)?, set_layout(avk::DescriptorType::STORAGE_BUFFER)?];
    let push = [avk::PushConstantRange { stage_flags: avk::ShaderStageFlags::COMPUTE, offset: 0, size: 24 }];
    let layout = unsafe { dev.create_pipeline_layout(&avk::PipelineLayoutCreateInfo::default().set_layouts(&sets).push_constant_ranges(&push), None) }.map_err(fail("layout"))?;
    let module = unsafe { dev.create_shader_module(&avk::ShaderModuleCreateInfo::default().code(PROGRAM), None) }.map_err(fail("module"))?;
    let stage = avk::PipelineShaderStageCreateInfo::default().stage(avk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
    let info = avk::ComputePipelineCreateInfo::default().flags(avk::PipelineCreateFlags::DESCRIPTOR_BUFFER_EXT).stage(stage).layout(layout);
    let pipeline = unsafe { dev.create_compute_pipelines(avk::PipelineCache::null(), &[info], None) }.map_err(|(_, why)| format!("pipeline: {why}"))?[0];
    ctx.submit_one_shot(ctx.graphics_queue(), |own| {
        let cmd = avk::CommandBuffer::from_raw(own as u64);
        unsafe {
            dev.cmd_copy_buffer(cmd, avk::Buffer::from_raw(later.buffer), avk::Buffer::from_raw(table.buffer), &[avk::BufferCopy { src_offset: 0, dst_offset: 9 * 16, size: 16 }]);
            let seen = [avk::MemoryBarrier2::default()
                .src_stage_mask(avk::PipelineStageFlags2::ALL_COMMANDS).src_access_mask(avk::AccessFlags2::MEMORY_WRITE)
                .dst_stage_mask(avk::PipelineStageFlags2::ALL_COMMANDS).dst_access_mask(avk::AccessFlags2::DESCRIPTOR_BUFFER_READ_EXT | avk::AccessFlags2::MEMORY_READ)];
            dev.cmd_pipeline_barrier2(cmd, &avk::DependencyInfo::default().memory_barriers(&seen));
            let bound = avk::DescriptorBufferBindingInfoEXT::default().address(table.device_address).usage(Use::RESOURCE_DESCRIPTOR_BUFFER_EXT | Use::TRANSFER_DST);
            (ext.cmd_bind_descriptor_buffers_ext)(cmd, 1, &raw const bound);
            (ext.cmd_set_descriptor_buffer_offsets_ext)(cmd, avk::PipelineBindPoint::COMPUTE, layout, 0, 2, [0u32, 0].as_ptr(), [0u64, 0].as_ptr());
            dev.cmd_bind_pipeline(cmd, avk::PipelineBindPoint::COMPUTE, pipeline);
            for (i, t) in tries.iter().enumerate() {
                let to = (out.device_address + i as u64 * 16).to_le_bytes();
                let mut push = to.to_vec();
                [t.kind, t.slot as u32, t.at as u32].iter().for_each(|w| push.extend(w.to_le_bytes()));
                dev.cmd_push_constants(cmd, layout, avk::ShaderStageFlags::COMPUTE, 0, &push);
                dev.cmd_dispatch(cmd, 1, 1, 1);
            }
        }
        ctx.memory_barrier(own);
        Ok(())
    })
    .map_err(|why| why.to_string())?;
    let mut wrong = 0;
    for (i, t) in tries.iter().enumerate() {
        let got = unsafe { out.mapped.cast::<[u32; 4]>().add(i).read_volatile() };
        // The conversion of a byte to a real may differ in its last bit.
        let right = got.iter().zip(t.want).all(|(&g, w)| g == w || t.kind == 1 && g.abs_diff(w) <= 1);
        wrong += usize::from(!right);
        eprintln!("  {} {}: {got:08x?}{}", if right { "right" } else { "WRONG" }, t.what, if right { String::new() } else { format!(", wanted {:08x?}", t.want) });
    }
    eprintln!("raw descriptors: {} of {} right", tries.len() - wrong, tries.len());
    unsafe {
        dev.destroy_pipeline(pipeline, None);
        dev.destroy_shader_module(module, None);
        dev.destroy_pipeline_layout(layout, None);
        sets.iter().for_each(|&set| dev.destroy_descriptor_set_layout(set, None));
    }
    Ok(())
}
