//! (Test) A sample of the shaders this engine makes, kept as files on one PC and handed to the
//! graphics driver of another: does it take them, and how long does it need?
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::backend::{ShaderCode, ShaderObjectDesc};

/// PENGVIN_SHADER_SAMPLE=<folder>: every shader compiled from SPIR-V is also written there.
static FOLDER: LazyLock<Option<PathBuf>> = LazyLock::new(|| std::env::var_os("PENGVIN_SHADER_SAMPLE").map(PathBuf::from));

pub(super) fn keep(desc: &ShaderObjectDesc, words: &[u32]) {
    let Some(folder) = &*FOLDER else { return };
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let name = format!(
        "{:x}-{:x}-{:x}-{}-{}.spv",
        desc.stage,
        desc.next_stage,
        desc.flags,
        desc.required_subgroup_size.unwrap_or(0),
        &blake3::hash(&bytes).to_hex()[..16],
    );
    let _ = std::fs::write(folder.join(name), bytes);
}

const DISABLE_OPTIMIZATION: u32 = 1;

fn read(path: &Path) -> Option<(u32, u32, u32, Option<u32>, Vec<u32>)> {
    let name = path.file_stem()?.to_str()?;
    let mut parts = name.split('-');
    let mut hex = || u32::from_str_radix(parts.next()?, 16).ok();
    let (stage, next, flags) = (hex()?, hex()?, hex()?);
    let size = parts.next()?.parse().ok().filter(|&size| size != 0);
    let mut words: Vec<u32> = std::fs::read(path).ok()?.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    // the header's word for the tool that made it: new each time, so no driver cache answers for the compiler
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_micros() as u32);
    if let Some(tool) = words.get_mut(2) {
        *tool = now;
    }
    Some((stage, next, flags, size, words))
}

/// How long the driver needs for the machine code an earlier run kept, which this process has not compiled.
fn from_binaries(vk: &super::backend::VkBackend, folder: &Path) {
    for path in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()) {
        if path.extension().is_none_or(|e| e != "bin") {
            continue;
        }
        let (Some((stage, next_stage, flags, required_subgroup_size, _)), Ok(binary)) = (read(&path), std::fs::read(&path)) else { continue };
        for again in ["first", "second"] {
            let desc = ShaderObjectDesc { stage, next_stage, flags, required_subgroup_size, code: ShaderCode::Binary(&binary), program: None };
            let began = Instant::now();
            let made = vk.create_shader_object(&desc);
            eprintln!("  {}: from an earlier run's binary, {again} time: {:?}{}", path.display(), began.elapsed(), if made.is_ok() { "" } else { ", REFUSED" });
            if let Ok(shader) = made {
                vk.destroy_shader_object(shader);
            }
        }
    }
}

/// Has the driver make every shader of `folder` on `threads` threads, and says what came of it.
/// Each name is said before it is tried, in case the driver takes the program down with it.
/// On one thread the driver's own machine code is also kept, as `.bin` beside the shader.
pub fn check(folder: &Path, threads: usize) -> Result<(), String> {
    let vk = super::backend::get().ok_or("no graphics backend")?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder).map_err(|e| e.to_string())?.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|e| e == "spv")).collect();
    files.sort();
    let (next, refused, bytes) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let slow = std::sync::Mutex::new(Vec::<(Duration, String)>::new());
    // Else these threads are held to the two that make shaders during play, by two gates.
    super::compiler::full_width();
    super::backend::set_compile_concurrency(threads);
    if threads == 1 {
        from_binaries(vk, folder);
    }
    let start = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let Some((stage, next_stage, flags, required_subgroup_size, words)) = read(path) else { continue };
                    if threads == 1 {
                        eprintln!("trying {name}");
                    }
                    let desc = ShaderObjectDesc { stage, next_stage, flags, required_subgroup_size, code: ShaderCode::Spirv(&words), program: None };
                    let mut began = Instant::now();
                    match vk.create_shader_object(&desc) {
                        Ok(shader) => {
                            eprintln!("  {name}: {} words, {:.1} s", words.len(), began.elapsed().as_secs_f64());
                            if threads == 1 {
                                if name.contains("a_now") {
                                    for (form, flags) in [("pipeline", 0), ("pipeline, not optimised", DISABLE_OPTIMIZATION)] {
                                        match vk.compute_pipeline_time(&words, flags) {
                                            Ok(took) => eprintln!("  {name}: as a {form}, {:.1} s", took.as_secs_f64()),
                                            Err(why) => eprintln!("  {name}: as a {form}, FAILED {why}"),
                                        }
                                    }
                                }
                                began = Instant::now();
                            }
                            if let Ok(binary) = vk.shader_object_binary(shader) {
                                bytes.fetch_add(binary.len(), Ordering::Relaxed);
                                if threads == 1 {
                                    let _ = std::fs::write(path.with_extension("bin"), &binary);
                                }
                                let desc = ShaderObjectDesc { code: ShaderCode::Binary(&binary), ..desc };
                                match vk.create_shader_object(&desc) {
                                    Ok(again) => vk.destroy_shader_object(again),
                                    Err(error) => eprintln!("FAILED {name}: from its own binary: {error:?}"),
                                }
                            } else {
                                eprintln!("FAILED {name}: no binary");
                            }
                            vk.destroy_shader_object(shader);
                        }
                        Err(error) => {
                            refused.fetch_add(1, Ordering::Relaxed);
                            eprintln!("FAILED {name}: {error:?}");
                        }
                    }
                    slow.lock().unwrap_or_else(|e| e.into_inner()).push((began.elapsed(), name));
                }
            });
        }
    });
    let mut slow = slow.into_inner().unwrap_or_else(|e| e.into_inner());
    slow.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    eprintln!("{} shaders on {threads} threads in {:?}, {} refused, {} KiB of binaries; middle {:?}", slow.len(), start.elapsed(), refused.into_inner(), bytes.into_inner() >> 10, slow.get(slow.len() / 2).map(|entry| entry.0));
    for (took, name) in slow.iter().take(8) {
        eprintln!("  slowest {took:?} {name}");
    }
    Ok(())
}
