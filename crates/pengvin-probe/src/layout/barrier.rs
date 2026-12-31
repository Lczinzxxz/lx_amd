// One Details word per vkCmdPipelineBarrier2 (#169). Keep the Vulkan 1.0
// stages, the six transfer/input bits above bit 31 and a flag for other stages.
fn stages(mask: u64) -> u64 {
    let extra = mask & !(0x1ffff | (0x3f << 32)) != 0;
    (mask & 0x1ffff) | (((mask >> 32) & 0x3f) << 17) | (u64::from(extra) << 23)
}

pub fn pack(src: u64, dst: u64, memory: u32, buffers: u32, images: u32, transition: bool) -> u64 {
    let count = |n: u32| u64::from(n.min(31));
    stages(src) | stages(dst) << 24 | count(memory) << 48 | count(buffers) << 53 | count(images) << 58 | u64::from(transition) << 63
}

fn scope(bits: u64) -> String {
    const STAGES: [&str; 24] = [
        "top", "indirect", "vertex input", "vertex", "tessellation control", "tessellation evaluation", "geometry", "fragment",
        "early tests", "late tests", "color output", "compute", "transfer", "bottom", "host", "all graphics", "all commands",
        "copy", "resolve", "blit", "clear", "index input", "vertex attributes", "other",
    ];
    let names: Vec<_> = STAGES.iter().enumerate().filter_map(|(i, &name)| (bits & (1 << i) != 0).then_some(name)).collect();
    if names.is_empty() { "none".to_owned() } else { names.join("+") }
}

pub fn describe(bits: u64) -> String {
    let mut parts = vec![format!("{} → {}", scope(bits), scope(bits >> 24))];
    for (shift, name) in [(48, "memory"), (53, "buffer"), (58, "image")] {
        let n = (bits >> shift) & 31u64;
        if n != 0 {
            let more = if n == 31 { "+" } else { "" };
            parts.push(format!("{n}{more} {name}"));
        }
    }
    if bits >> 63 != 0 {
        parts.push("layout transition".to_owned());
    }
    parts.join(", ")
}
