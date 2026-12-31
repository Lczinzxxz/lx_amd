//! Ours (debug): detiles a dumped title texture into a linear 8-bit PGM.
//! `ours_detile <in.bin> <out.pgm> <width> <height> <swizzle> <element bytes>`
use pengvin_formats::texture::{Desc, Dimension, Layout, Swizzle};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (w, h, sw, eb): (u32, u32, u32, u32) = (a[3].parse().unwrap(), a[4].parse().unwrap(), a[5].parse().unwrap(), a[6].parse().unwrap());
    let desc = Desc { dimension: Dimension::Tex2d, width: w, height: h, depth: 1, mips: 1, element_bytes: eb, block: 1, samples: 1, swizzle: Swizzle(sw) };
    let layout = Layout::new(&desc).expect("layout");
    let tiled = std::fs::read(&a[1]).unwrap();
    let mut lin = vec![0u8; (w * h * eb) as usize];
    let mut buf = tiled.clone();
    buf.resize((layout.bytes_from(0) as usize).max(tiled.len()), 0);
    layout.detile(&buf, 0, 0, &mut lin, (w * eb) as usize, (w * h * eb) as usize).expect("detile");
    let mut out = format!("P5\n{} {}\n255\n", w * eb, h).into_bytes();
    out.extend_from_slice(&lin);
    std::fs::write(&a[2], out).unwrap();
}
