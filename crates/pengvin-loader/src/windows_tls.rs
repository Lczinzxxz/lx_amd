//! Keep the console's zero-based static TLS vector independent of Windows'
//! loader-owned vector. One process-wide dynamic TLS slot points at the
//! calling thread's guest vector. Never replace the host's GS:[0x58].
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Result, ensure};
use iced_x86::{Decoder, DecoderOptions, Register};
use pengvin_linux::winapi;

// x64 TEB.TlsSlots. Expansion slots need another indirection and cannot
// be represented by an ordinary absolute GS load. Verify the layout before use.
const DIRECT: usize = 0x1480;
static SLOT: OnceLock<Result<u32, String>> = OnceLock::new();
pub static OFFSET: AtomicUsize = AtomicUsize::new(0);

fn allocate() -> Result<u32, String> {
    // SAFETY: TlsAlloc reserves an index for this process until exit.
    let index = unsafe { winapi::TlsAlloc() };
    if index == u32::MAX {
        return Err(format!("TlsAlloc: {}", std::io::Error::last_os_error()));
    }
    if index >= 64 {
        // SAFETY: we have not published the unused index.
        unsafe { winapi::TlsFree(index) };
        return Err("no direct Windows x64 TLS slot for the title".into());
    }
    let offset = DIRECT + index as usize * size_of::<usize>();
    let marker = std::ptr::addr_of!(OFFSET) as usize;
    // SAFETY: a process-lifetime pointer in our own slot on this thread.
    let verified = unsafe {
        let set = winapi::TlsSetValue(index, marker as *mut _) != 0;
        let matches = set && read_gs(offset) == marker;
        winapi::TlsSetValue(index, std::ptr::null_mut()) != 0 && matches
    };
    if !verified {
        // SAFETY: this index has never been used by another thread.
        unsafe { winapi::TlsFree(index) };
        return Err("Windows x64 TLS slot layout check failed".into());
    }
    OFFSET.store(offset, Ordering::Release);
    Ok(index)
}

fn slot() -> Result<u32> {
    SLOT.get_or_init(allocate)
        .as_ref()
        .copied()
        .map_err(|e| anyhow::anyhow!("{e}"))
}

pub fn reserve() -> Result<()> {
    slot().map(|_| ())
}

pub(crate) fn offset() -> usize {
    OFFSET.load(Ordering::Acquire)
}

/// The title's block for this thread as mods look for it, in a slot of Windows' own array: that slot is ViceHook.dll's
/// (`mods/vise/port/title_tls_slot.c`), and without it nothing happens.
pub(crate) fn show_to_mods(block: Option<usize>) {
    // SAFETY: names that end in zero; the module is never unloaded.
    unsafe {
        let module = winapi::GetModuleHandleA(c"ViceHook.dll".as_ptr().cast());
        if module.is_null() {
            return;
        }
        let show = winapi::GetProcAddress(module, c"pengvin_show_title_tls".as_ptr().cast());
        if !show.is_null() {
            std::mem::transmute::<*mut std::ffi::c_void, extern "C" fn(usize)>(show)(block.unwrap_or(0));
        }
    }
}

fn read_gs(at: usize) -> usize {
    let value: usize;
    // SAFETY: callers use the TEB self/static pointers or an allocated direct slot.
    unsafe {
        std::arch::asm!("mov {}, gs:[{}]", out(reg) value, in(reg) at,
            options(nostack, readonly, preserves_flags));
    }
    value
}

pub(crate) fn vector() -> usize {
    let at = offset();
    if at == 0 { 0 } else { read_gs(at) }
}

pub(crate) fn bind(array: *mut u8) -> Result<()> {
    let index = slot()?;
    // SAFETY: index belongs to PengVIn. The caller keeps the array live until clearing it.
    if unsafe { winapi::TlsSetValue(index, array.cast()) } == 0 {
        anyhow::bail!("binding title TLS: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

// MSVC and clang x64 load ThreadLocalStoragePointer with an absolute
// mov r64, gs:[58h]. Change only its disp32, preserving instruction size,
// registers, flags and every other TEB access.
fn translate(code: &mut [u8], offset: u32) -> usize {
    move_reads(code, 0x58, offset)
}

fn move_reads(code: &mut [u8], from: u32, to: u32) -> usize {
    let mut count = 0;
    let mut cursor = 0;
    while let Some(delta) = memchr::memchr(0x65, &code[cursor..]) {
        let start = cursor + delta;
        cursor = start + 1;
        let Some(insn) = code.get_mut(start..start + 9) else {
            break;
        };
        if !matches!(insn[1], 0x48 | 0x4c)
            || insn[2] != 0x8b
            || insn[3] & 0xc7 != 0x04
            || insn[4] != 0x25
            || insn[5..] != from.to_le_bytes()
        {
            continue;
        }
        let op = Decoder::with_ip(64, insn, 0, DecoderOptions::NONE).decode();
        if op.len() == 9 && op.memory_base() == Register::None && op.memory_index() == Register::None {
            insn[5..].copy_from_slice(&to.to_le_bytes());
            cursor = start + 9;
            count += 1;
        }
    }
    count
}

/// # Safety
/// Only for the loader's private writable image, before any code in it runs.
pub(crate) unsafe fn prepare(base: usize, info: &pengvin_pe::ImageInfo) -> Result<()> {
    reserve()?;
    if info.tls.is_none() {
        return Ok(());
    }
    let mut reads = 0;
    for section in &info.sections {
        if section.characteristics & 0x2000_0000 == 0 {
            continue;
        }
        let at = section.rva as usize;
        let len = section.file_size.min(section.virtual_size) as usize;
        ensure!(
            at + len <= info.size_of_image as usize,
            "TLS code section outside mapped image"
        );
        // SAFETY: executable section within this guest's private image, still writable.
        let code = unsafe { std::slice::from_raw_parts_mut((base + at) as *mut u8, len) };
        reads += translate(code, offset() as u32);
    }
    tracing::info!(base = format_args!("{base:#x}"), reads, "Windows: isolated title TLS");
    Ok(())
}

/// `code` of a mapped title as its file has it, for the checksums it is known by.
pub(crate) fn as_shipped(code: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let mut shipped = code.to_vec();
    match offset() {
        0 => code.into(),
        at if move_reads(&mut shipped, at as u32, 0x58) == 0 => code.into(),
        _ => shipped.into(),
    }
}

pub(crate) fn matches_code(actual: &[u8], expected: &[u8]) -> bool {
    if actual == expected {
        return true;
    }
    let at = offset();
    if at == 0 || actual.len() != expected.len() {
        return false;
    }
    let mut translated = expected.to_vec();
    translate(&mut translated, at as u32) != 0 && translated == actual
}

// Run only in the disposable handoff child: set_up_process is process-wide.
pub fn check() -> Result<()> {
    use crate::teb_peb::{self, TebPeb};
    use pengvin_pe::{ImageInfo, SectionInfo, TlsInfo};
    static INITIAL: u64 = 0x1122_3344_5566_7788;
    let mut image = [0u64; 16];
    let base = image.as_mut_ptr() as usize;
    let template = std::ptr::addr_of!(INITIAL) as u64;
    image[..5].copy_from_slice(&[template, template + 8, (base + 40) as u64, 0, 8]);
    image[5] = u32::MAX as u64;
    let load = [0x65u8, 0x4c, 0x8b, 0x14, 0x25, 0x58, 0, 0, 0];
    let mut nearby = load;
    nearby[5] = 0x30;
    // SAFETY: the two small sections fit beyond the directory and its index.
    let bytes = unsafe { std::slice::from_raw_parts_mut(image.as_mut_ptr().cast::<u8>(), 128) };
    bytes[64..73].copy_from_slice(&load);
    bytes[73..82].copy_from_slice(&nearby);
    bytes[96..105].copy_from_slice(&load);
    let section = |rva, characteristics| SectionInfo {
        name: "test".into(),
        rva,
        file_offset: rva,
        file_size: 32,
        virtual_size: 32,
        characteristics,
    };
    let info = ImageInfo {
        machine: 0x8664,
        characteristics: 0,
        timestamp: 0,
        subsystem: 0,
        dll_characteristics: 0,
        image_base: base as u64,
        size_of_image: 128,
        entry_rva: 0,
        stack_reserve: 0,
        stack_commit: 0,
        sections: vec![section(64, 0x6000_0020), section(96, 0xc000_0040)],
        imports: vec![],
        delay_imports: vec![],
        exports: vec![],
        tls: Some(TlsInfo {
            directory_rva: 0,
            callbacks_va: 0,
            callback_rvas: vec![],
        }),
        has_relocations: false,
        has_exception_table: false,
        has_load_config: false,
        codeview: None,
    };
    pengvin_linux::crash::snapshot_modules();
    let host = read_gs(0x58);
    // SAFETY: the synthetic image has one valid TLS directory, one executable
    // section and one data section. Its template is static and no code runs.
    unsafe {
        teb_peb::set_up_process(&[(base, &info)])?;
        crate::title_tls::remember(base, &info);
    }
    ensure!(image[5] == 0 && crate::title_tls::index() == Some(0), "guest TLS index");
    // SAFETY: all 128 bytes are still live. The loader has finished writing them.
    let bytes = unsafe { std::slice::from_raw_parts(image.as_ptr().cast::<u8>(), 128) };
    ensure!(
        bytes[64..73] != load && matches_code(&bytes[64..73], &load),
        "guest TLS read"
    );
    ensure!(as_shipped(&bytes[64..82])[..9] == load, "guest TLS read as shipped");
    ensure!(
        bytes[73..82] == nearby && bytes[96..105] == load,
        "non-TLS code or data changed"
    );
    let disp = u32::from_le_bytes(bytes[69..73].try_into().unwrap()) as usize;
    ensure!(disp == offset() && vector() == 0, "guest TLS before entry");
    let main = TebPeb::enter(0, 0)?;
    let address = crate::title_tls::title_block().ok_or_else(|| anyhow::anyhow!("no main TLS"))?;
    ensure!(
        read_gs(0x58) == host && read_gs(disp) != host,
        "host TLS vector changed"
    );
    // SAFETY: the template and zero fill each hold a word. Only this thread sees its block.
    unsafe {
        ensure!(*(read_gs(disp) as *const usize) == address, "slot zero mismatch");
        ensure!(
            *(address as *const u64) == INITIAL && *((address + 8) as *const u64) == 0,
            "template"
        );
        *(address as *mut u64) = 42;
    }
    std::thread::spawn(move || -> Result<()> {
        let host = read_gs(0x58);
        ensure!(vector() == 0, "inherited guest TLS");
        let worker = TebPeb::enter(0, 0)?;
        let own = crate::title_tls::title_block().ok_or_else(|| anyhow::anyhow!("no worker TLS"))?;
        // SAFETY: worker owns the initialized block until the guard drops.
        ensure!(
            own != address && unsafe { *(own as *const u64) } == INITIAL,
            "shared guest TLS"
        );
        ensure!(read_gs(0x58) == host, "worker host TLS changed");
        drop(worker);
        ensure!(vector() == 0 && read_gs(0x58) == host, "worker TLS after exit");
        Ok(())
    })
    .join()
    .map_err(|_| anyhow::anyhow!("TLS test thread panicked"))??;
    // SAFETY: the main guard still owns its block.
    ensure!(unsafe { *(address as *const u64) } == 42, "main TLS value changed");
    drop(main);
    ensure!(vector() == 0 && read_gs(0x58) == host, "main TLS after exit");
    Ok(())
}
