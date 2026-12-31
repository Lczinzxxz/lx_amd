//! The Windows program's manifest and icon, written as a `.res` file, so that no resource compiler is needed.
//! The manifest makes the ANSI code page UTF-8, the windows per-monitor DPI aware and long paths work,
//! gives the process (the graphics driver's compiler too) the heap made for many threads, and opens no console window
//! for a double-click (Windows 11 24H2 and later; from a terminal nothing changes).

use std::path::{Path, PathBuf};
use std::process::Command;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="LX.AMD.Wing" version="1.0.0.0" processorArchitecture="amd64"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
      <heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>
      <consoleAllocationPolicy xmlns="http://schemas.microsoft.com/SMI/2024/WindowsSettings">detached</consoleAllocationPolicy>
    </windowsSettings>
  </application>
</assembly>
"#;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;

fn entry(res: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    res.extend((data.len() as u32).to_le_bytes());
    res.extend(32u32.to_le_bytes());
    for id in [0xffff, kind, 0xffff, name] {
        res.extend(id.to_le_bytes());
    }
    res.extend(0u32.to_le_bytes()); // data version
    res.extend(0x1030u16.to_le_bytes()); // memory flags
    res.extend(0x0409u16.to_le_bytes()); // language
    res.extend([0; 8]); // version, characteristics
    res.extend(data);
    res.resize(res.len().next_multiple_of(4), 0);
}

/// One block of the version details: its length, its value's, whether that is text, its name, the value, the blocks in it.
fn block(name: &str, value: &[u8], words: usize, text: bool, inside: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend((words as u16).to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    out.resize(out.len().next_multiple_of(4), 0);
    out.extend(value);
    for block in inside {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(block);
    }
    let length = out.len() as u16;
    out[..2].copy_from_slice(&length.to_le_bytes());
    out
}

fn version() -> Vec<u8> {
    let number = include_str!("../../../packaging/lx-amd-version.txt").trim();
    let mut parts = number.split(['.', '-']).map(|part| part.parse::<u32>().unwrap_or(0)).chain([0; 4]);
    let (major, minor, patch) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
    let (high, low) = (major << 16 | minor, patch << 16);
    let fixed = [0xfeef_04bd, 0x1_0000, high, low, high, low, 0x3f, 0, 0x4_0004, 1, 0, 0, 0u32];
    let fixed: Vec<u8> = fixed.iter().flat_map(|word| word.to_le_bytes()).collect();
    let text = |name: &str, value: &str| {
        let value: Vec<u16> = value.encode_utf16().chain([0]).collect();
        let bytes: Vec<u8> = value.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        block(name, &bytes, value.len(), true, &[])
    };
    let texts = [
        text("ProductName", "LX AMD"),
        text("FileDescription", "LX AMD Launcher"),
        text("ProductVersion", number),
        text("FileVersion", number),
        text("InternalName", "LX AMD"),
        text("OriginalFilename", "LX AMD.exe"),
        text("LegalCopyright", "Based on WingVIn and PengVIn, GPL-3.0-or-later"),
    ];
    let table = block("StringFileInfo", &[], 0, true, &[block("040904b0", &[], 0, true, &texts)]);
    let language: Vec<u8> = [0x0409u16, 0x04b0].iter().flat_map(|word| word.to_le_bytes()).collect();
    let language = block("VarFileInfo", &[], 0, true, &[block("Translation", &language, 4, false, &[])]);
    block("VS_VERSION_INFO", &fixed, fixed.len(), false, &[table, language])
}

fn resources(ico: &[u8]) -> Vec<u8> {
    // The empty entry every 32-bit resource file starts with.
    let mut res = Vec::new();
    res.extend(0u32.to_le_bytes());
    res.extend(32u32.to_le_bytes());
    for id in [0xffffu16, 0, 0xffff, 0] {
        res.extend(id.to_le_bytes());
    }
    res.extend([0; 16]);
    // The .ico's own list, with each picture's resource name in place of where it is in the file.
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut group = ico[..6].to_vec();
    for name in 1..=count {
        let at = 6 + 16 * (usize::from(name) - 1);
        let word = |at: usize| u32::from_le_bytes(ico[at..at + 4].try_into().unwrap()) as usize;
        let (size, start) = (word(at + 8), word(at + 12));
        entry(&mut res, RT_ICON, name, &ico[start..start + size]);
        group.extend(&ico[at..at + 12]);
        group.extend(name.to_le_bytes());
    }
    entry(&mut res, RT_GROUP_ICON, 1, &group);
    entry(&mut res, RT_VERSION, 1, &version());
    entry(&mut res, RT_MANIFEST, 1, MANIFEST.as_bytes());
    res
}

/// Writes the resources and links them into the program. `root` is the repository.
pub fn link(root: &Path, msvc: bool) {
    let icon = root.join("apps/pengvin/build/lx-amd.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let res = out.join("pengvin.res");
    std::fs::write(&res, resources(&std::fs::read(icon).expect("the icon"))).expect("the resource file");
    if msvc {
        println!("cargo:rustc-link-arg-bin=pengvin={}", res.display());
        // The manifest is in the resources; the linker must not make another.
        println!("cargo:rustc-link-arg-bin=pengvin=/MANIFEST:NO");
        return;
    }
    // GNU ld takes no .res: windres turns it into an object.
    let object = out.join("pengvin-res.o");
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".into());
    let made = Command::new(windres).args(["-J", "res", "-O", "coff", "-i"]).arg(&res).arg("-o").arg(&object).status();
    if made.is_ok_and(|status| status.success()) {
        println!("cargo:rustc-link-arg-bin=pengvin={}", object.display());
    } else {
        println!("cargo:warning=no windres: pengvin.exe is built without its manifest and icon");
    }
}
