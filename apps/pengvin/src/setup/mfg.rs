//! The FSR multi-frame generation shim (`MFG_DLL`), built from the sources beside this file and the stock pass190
//! shaders of AMD's frame generation DLL, which the FSR step fetches: the shaders it edits stay AMD's, cut from the
//! user's own copy rather than carried here.

use pengvin_core::config::en;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Command;

use pengvin_hle::modules::fidelityfx::{FRAMEGEN_DLL, MFG_DLL};

use super::tool;
#[cfg(not(windows))]
use super::tool::tool;
use crate::run::Reporter;
use crate::run::failure::{At, Failure};

const SOURCES: [(&str, &str); 5] = [
    ("shim_vk.c", include_str!("mfg/shim_vk.c")),
    ("build_variants_vk.py", include_str!("mfg/build_variants_vk.py")),
    ("make_pass190_spv.py", include_str!("mfg/make_pass190_spv.py")),
    ("make_fi_spv.py", include_str!("mfg/make_fi_spv.py")),
    ("blend.comp", include_str!("mfg/blend.comp")),
];

#[cfg(not(windows))]
const BUILD: &[tool::Need] = &[
    tool("python3", "python", "python3", "python3"),
    tool("spirv-as", "spirv-tools", "spirv-tools", "spirv-tools"),
    tool("glslangValidator", "glslang", "glslang", "glslang-tools"),
    tool("x86_64-w64-mingw32-gcc", "mingw-w64-gcc", "mingw64-gcc", "gcc-mingw-w64-x86-64"),
    tool::header("vulkan/vulkan.h", "vulkan-headers", "vulkan-headers", "libvulkan-dev"),
];

/// Beside the shim: the sources it was built from, so a change to them builds it again.
const STAMP: &str = "amd_fidelityfx_framegeneration_vk_mfg.source";

fn source() -> String {
    tool::sha1(&SOURCES.map(|(_, text)| text.as_bytes()))
}

pub fn files(dir: &Path) -> [PathBuf; 2] {
    [dir.join(MFG_DLL), dir.join(STAMP)]
}

pub fn installed(dir: &Path) -> bool {
    dir.join(MFG_DLL).is_file() && fs::read_to_string(dir.join(STAMP)).is_ok_and(|stamp| stamp == source())
}

/// On Windows nothing is compiled on the player's PC: the shim was built from the sources beside this file with the
/// port's compiler, and lies here as its differences from AMD's DLL (`dev/win/mfgpatch.py`), so that AMD's shaders
/// still come from the player's own copy. A change to the sources needs a new patch: a test compares their hash.
#[cfg(windows)]
mod made {
    pub const PATCH: &[u8] = include_bytes!("mfg/windows.patch.zst");
    /// The SHA-1 of the shim the patch gives.
    pub const DLL: &str = "e8ea90e3fde2ca23b30398e64eeac051a89089c5";

    /// The patch: the shim's size, then to the end either `n` and as many bytes, or `1 << 31 | n`, a place in AMD's DLL
    /// and `n` words to add to the words there.
    pub fn apply(patch: &[u8], amd: &[u8]) -> Option<Vec<u8>> {
        fn word(from: &mut &[u8]) -> Option<u32> {
            let (word, rest) = from.split_first_chunk()?;
            *from = rest;
            Some(u32::from_le_bytes(*word))
        }
        let mut patch = patch;
        let mut dll = Vec::with_capacity(word(&mut patch)? as usize);
        while !patch.is_empty() {
            let count = word(&mut patch)?;
            if count >> 31 == 0 {
                let (bytes, rest) = patch.split_at_checked(count as usize)?;
                dll.extend_from_slice(bytes);
                patch = rest;
                continue;
            }
            let mut theirs = amd.get(word(&mut patch)? as usize..)?;
            for _ in 0..count & !(1 << 31) {
                dll.extend_from_slice(&word(&mut theirs)?.wrapping_add(word(&mut patch)?).to_le_bytes());
            }
        }
        Some(dll)
    }
}

pub fn build(dir: &Path, reporter: &Reporter) -> Result<(), Failure> {
    if installed(dir) {
        reporter.note(&format!("FSR multi-frame generation: current in {}", dir.display()));
        return Ok(());
    }
    #[cfg(windows)]
    {
        reporter.installing(en("Installing FSR multi-frame generation…"));
        let amd = fs::read(dir.join(FRAMEGEN_DLL)).at(FRAMEGEN_DLL)?;
        let dll = zstd::decode_all(made::PATCH).ok().and_then(|patch| made::apply(&patch, &amd)).filter(|dll| tool::sha1(&[dll]) == made::DLL);
        let Some(dll) = dll else {
            return Err(Failure::Build(format!("{FRAMEGEN_DLL} is not the version this WingVIn was made for. Reinstall AMD FSR in Graphics Components.")));
        };
        let part = dir.join(format!("{MFG_DLL}.part"));
        fs::write(&part, dll).at(part.display())?;
        fs::rename(&part, dir.join(MFG_DLL)).at(MFG_DLL)?;
        return fs::write(dir.join(STAMP), source()).at(STAMP);
    }
    #[cfg(not(windows))]
    compile(dir, reporter)
}

#[cfg(not(windows))]
fn compile(dir: &Path, reporter: &Reporter) -> Result<(), Failure> {
    tool::require("FSR multi-frame generation", BUILD)?;
    let temp = tempfile::tempdir_in(dir).at(dir.display())?;
    let work = temp.path();
    reporter.installing(en("Building FSR multi-frame generation…"));
    for (name, text) in SOURCES {
        fs::write(work.join(name), text).at(name)?;
    }
    // The system's Vulkan headers, alone: mingw must not see the rest of the host's include directory.
    // shortcut: assumes the headers in /usr/include, where every distro the BUILD packages name puts them.
    let include = work.join("include");
    fs::create_dir(&include).at(include.display())?;
    for headers in ["vulkan", "vk_video"] {
        std::os::unix::fs::symlink(Path::new("/usr/include").join(headers), include.join(headers)).at(headers)?;
    }
    let run = |cmd: &mut Command| tool::shows(cmd.current_dir(work), reporter).map_err(Failure::Build);
    run(Command::new("python3").arg("build_variants_vk.py").arg(dir.join(FRAMEGEN_DLL)).arg("."))?;
    run(Command::new("x86_64-w64-mingw32-gcc").args([
        "-O2", "-std=c11", "-isystem", "include", "-ffreestanding", "-fno-stack-protector", "-fno-builtin",
        "-mno-stack-arg-probe", "-shared", "-nostdlib", "-Wl,-e,DllMain", "-o", MFG_DLL, "shim_vk.c", "-lkernel32",
    ]))?;
    fs::rename(work.join(MFG_DLL), dir.join(MFG_DLL)).at(MFG_DLL)?;
    fs::write(dir.join(STAMP), source()).at(STAMP)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_patch_was_made_from_these_sources() {
        assert_eq!(source(), "10bd9e96b3e7c7cb25ab3dac8a4af9fd9fad2e7d", "the shim's sources changed: build it again and make a new windows.patch.zst");
    }

    #[test]
    fn a_patch_puts_bytes_and_differences_together() {
        let words = |words: &[u32]| words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<u8>>();
        let mut patch = words(&[10, 2]);
        patch.extend([7, 8]);
        patch.extend(words(&[1 << 31 | 2, 4, 1, u32::MAX]));
        assert_eq!(made::apply(&patch, &words(&[0, 5, 6])).unwrap(), [&[7, 8][..], &words(&[6, 5])].concat());
        assert!(made::apply(&patch, &words(&[0, 5])).is_none());
    }
}
