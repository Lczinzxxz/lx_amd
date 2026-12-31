//! What of the PC decides how the title runs: written at the top of each log and into a saved report, and what the
//! launcher warns of. Read only, without rights, and nothing that names the player: no user, PC or folder names.

use std::ffi::c_void;
use std::path::Path;

use pengvin_core::gpu::{AMD, Gpu, NVIDIA};
use pengvin_gui::locale::en;

use super::bus::Bus;
use crate::settings::Settings;

type Handle = *mut c_void;

#[repr(C)]
struct PowerStatus {
    plugged_in: u8,
    battery: u8,
    rest: [u8; 10],
}

#[repr(C)]
struct Program {
    size: u32,
    usage: u32,
    id: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    name: [u16; 260],
}

/// `DISPLAY_DEVICEW`.
#[repr(C)]
struct Screen {
    size: u32,
    name: [u16; 32],
    adapter: [u16; 128],
    state: u32,
    rest: [u16; 256],
}

/// `DEVMODEW`, as much of it as is read.
#[repr(C)]
struct Mode {
    name: [u16; 32],
    versions: [u16; 2],
    size: u16,
    extra: u16,
    skipped: [u32; 24],
    skipped_bits: u32,
    width: u32,
    height: u32,
    flags: u32,
    hertz: u32,
    rest: [u32; 8],
}

const _: () = assert!(size_of::<Mode>() == 220 && size_of::<Screen>() == 840 && size_of::<Program>() == 568);

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(root: usize, key: *const u16, value: *const u16, flags: u32, kind: *mut u32, out: *mut c_void, size: *mut u32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetPhysicallyInstalledSystemMemory(kib: *mut u64) -> i32;
    fn GetSystemFirmwareTable(provider: u32, table: u32, out: *mut c_void, size: u32) -> u32;
    fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> Handle;
    fn Process32FirstW(snapshot: Handle, program: *mut Program) -> i32;
    fn Process32NextW(snapshot: Handle, program: *mut Program) -> i32;
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: Handle, how: u32, flags: u32, template: Handle) -> Handle;
    fn DeviceIoControl(device: Handle, code: u32, input: *const c_void, input_size: u32, out: *mut c_void, size: u32, wrote: *mut u32, overlapped: Handle) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
    fn GetDiskFreeSpaceExW(folder: *const u16, free: *mut u64, total: *mut u64, all_free: *mut u64) -> i32;
    fn LocalFree(memory: Handle) -> Handle;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumDisplayDevicesW(of: *const u16, index: u32, screen: *mut Screen, flags: u32) -> i32;
    fn EnumDisplaySettingsW(screen: *const u16, index: u32, mode: *mut Mode) -> i32;
}

#[link(name = "powrprof")]
unsafe extern "system" {
    fn PowerGetActiveScheme(root: Handle, scheme: *mut *mut [u8; 16]) -> u32;
}

const MACHINE: usize = 0xffff_ffff_8000_0002;
const CARDS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn text(units: &[u16]) -> String {
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn number(key: &str, value: &str) -> Option<u32> {
    const DWORD: u32 = 0x10;
    let (mut found, mut size) = (0u32, 4);
    // SAFETY: terminated names and a buffer of the size given.
    let status = unsafe {
        RegGetValueW(MACHINE, wide(key).as_ptr(), wide(value).as_ptr(), DWORD, std::ptr::null_mut(), (&raw mut found).cast(), &mut size)
    };
    (status == 0).then_some(found)
}

fn string(key: &str, value: &str) -> Option<String> {
    const SZ: u32 = 2;
    let mut found = [0u16; 256];
    let mut size = size_of_val(&found) as u32;
    // SAFETY: as in `number`.
    let status = unsafe {
        RegGetValueW(MACHINE, wide(key).as_ptr(), wide(value).as_ptr(), SZ, std::ptr::null_mut(), found.as_mut_ptr().cast(), &mut size)
    };
    (status == 0).then(|| text(&found)).filter(|found| !found.is_empty())
}

const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

pub(crate) fn windows_build() -> Option<u32> {
    string(VERSION, "CurrentBuildNumber")?.parse().ok()
}

pub fn windows() -> String {
    let build = string(VERSION, "CurrentBuildNumber").unwrap_or_default();
    let name = if build.parse::<u32>().is_ok_and(|build| build >= 22000) { "Windows 11" } else { "Windows 10" };
    let release = string(VERSION, "DisplayVersion").unwrap_or_default();
    format!("{name} {release} ({build}.{})", number(VERSION, "UBR").unwrap_or_default())
}

/// GB of RAM fitted, which is more than Windows may use.
fn fitted() -> Option<u64> {
    let mut kib = 0;
    // SAFETY: a local.
    (unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } != 0).then_some(kib >> 20)
}

/// The modules in use and the slowest one's speed in MT/s, from the BIOS's own table.
fn modules() -> Option<(u32, u16)> {
    const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
    const MODULE: u8 = 17;
    // SAFETY: a size query, then a buffer of that size.
    let table = unsafe {
        let size = GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0);
        let mut table = vec![0u8; size as usize];
        let wrote = GetSystemFirmwareTable(RSMB, 0, table.as_mut_ptr().cast(), size);
        table.truncate(wrote as usize);
        table
    };
    modules_in(table.get(8..)?, MODULE)
}

fn modules_in(mut table: &[u8], module: u8) -> Option<(u32, u16)> {
    let (mut count, mut slowest) = (0, u16::MAX);
    while let [kind, length, ..] = *table {
        let part = table.get(..usize::from(length)).filter(|part| part.len() >= 4)?;
        let short = |at: usize| part.get(at..at + 2).map(|two| u16::from_le_bytes([two[0], two[1]]));
        if kind == module && short(0x0c).is_some_and(|size| size != 0) {
            count += 1;
            if let Some(speed) = short(0x20).or(short(0x15)).filter(|&speed| speed != 0) {
                slowest = slowest.min(speed);
            }
        }
        // The part's strings end in two zeros.
        let strings = &table[usize::from(length)..];
        let end = strings.windows(2).position(|two| two == [0, 0]).map_or(strings.len(), |at| at + 2);
        table = &strings[end..];
    }
    (count > 0 && slowest != u16::MAX).then_some((count, slowest))
}

fn power() -> String {
    let mut scheme = std::ptr::null_mut();
    // SAFETY: Windows gives a GUID it allocated, freed here once.
    let plan = unsafe {
        (PowerGetActiveScheme(std::ptr::null_mut(), &mut scheme) == 0 && !scheme.is_null()).then(|| {
            let first = u32::from_le_bytes([(*scheme)[0], (*scheme)[1], (*scheme)[2], (*scheme)[3]]);
            LocalFree(scheme.cast());
            first
        })
    };
    let plan = match plan {
        Some(0x381b_4222) => "balanced",
        Some(0x8c5e_7fda) => "high performance",
        Some(0xa184_1308) => "power saver",
        Some(0xe9a4_2b02) => "ultimate performance",
        Some(_) => "a plan of its own",
        None => "unknown",
    };
    let mut status = PowerStatus { plugged_in: 255, battery: 255, rest: [0; 10] };
    // SAFETY: a local of the size Windows fills.
    let on_battery = unsafe { GetSystemPowerStatus(&mut status) } != 0 && status.plugged_in == 0 && status.battery & 128 == 0;
    format!("{plan}{}", if on_battery { ", on battery" } else { "" })
}

fn screens() -> String {
    let named: Vec<_> = attached()
        .iter()
        .map(|(mode, main)| format!("{}x{} {} Hz{}", mode.width, mode.height, mode.hertz, if *main { " (main)" } else { "" }))
        .collect();
    named.join(", ")
}

/// The screens and what each runs at, as Linux's DRM tells them: the size in millimeters is not asked for.
pub fn connectors() -> Vec<pengvin_linux::drm::ConnectorInfo> {
    let screen = |(mode, _): &(Mode, bool)| pengvin_linux::drm::ConnectorInfo { refresh_hz: Some(mode.hertz).filter(|&hz| hz > 1), ..Default::default() };
    attached().iter().map(screen).collect()
}

fn attached() -> Vec<(Mode, bool)> {
    const ATTACHED: u32 = 1;
    const MAIN: u32 = 4;
    const NOW: u32 = u32::MAX;
    let mut found = Vec::new();
    for index in 0..16 {
        // SAFETY: plain structs, their sizes said, for Windows to fill.
        unsafe {
            let mut screen: Screen = std::mem::zeroed();
            screen.size = size_of::<Screen>() as u32;
            if EnumDisplayDevicesW(std::ptr::null(), index, &mut screen, 0) == 0 {
                break;
            }
            let mut mode: Mode = std::mem::zeroed();
            mode.size = size_of::<Mode>() as u16;
            if screen.state & ATTACHED != 0 && EnumDisplaySettingsW(screen.name.as_ptr(), NOW, &mut mode) != 0 {
                found.push((mode, screen.state & MAIN != 0));
            }
        }
    }
    found
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Drive {
    /// Whether it has a head to move; unknown behind some RAID and USB bridges.
    turns: Option<bool>,
    bus: u32,
}

/// The drive a folder is on, for a folder with a drive letter.
fn drive(folder: &Path) -> Option<Drive> {
    const QUERY: u32 = 0x002d_1400;
    const DEVICE: u32 = 0;
    const SEEK_PENALTY: u32 = 7;
    let std::path::Component::Prefix(prefix) = folder.components().next()? else { return None };
    let letter = match prefix.kind() {
        std::path::Prefix::Disk(letter) | std::path::Prefix::VerbatimDisk(letter) => char::from(letter),
        _ => return None,
    };
    // SAFETY: a volume opened for questions alone (no access asked), buffers of the sizes given, closed once.
    unsafe {
        let volume = CreateFileW(wide(&format!(r"\\.\{letter}:")).as_ptr(), 0, 3, std::ptr::null_mut(), 3, 0, std::ptr::null_mut());
        if volume.is_null() || volume as isize == -1 {
            return None;
        }
        let ask = |property: u32| {
            let input = [property, 0, 0];
            let (mut out, mut wrote) = ([0u32; 256], 0);
            let done = DeviceIoControl(volume, QUERY, input.as_ptr().cast(), 12, out.as_mut_ptr().cast(), 1024, &mut wrote, std::ptr::null_mut());
            (done != 0 && wrote >= 9).then_some((out, wrote))
        };
        let turns = ask(SEEK_PENALTY).map(|(out, _)| out[2] & 0xff != 0);
        let bus = ask(DEVICE).filter(|&(_, wrote)| wrote >= 32).map_or(0, |(out, _)| out[7]);
        CloseHandle(volume);
        Some(Drive { turns, bus })
    }
}

fn drive_said(folder: &Path) -> String {
    let Some(drive) = drive(folder) else { return "unknown".to_owned() };
    let bus = match drive.bus {
        17 => "NVMe ",
        11 => "SATA ",
        7 => "USB ",
        8 => "RAID ",
        _ => "",
    };
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: a terminated path and locals.
    let sized = unsafe { GetDiskFreeSpaceExW(wide(&folder.to_string_lossy()).as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } != 0;
    let kind = match drive.turns {
        Some(true) => "hard drive",
        Some(false) => "SSD",
        None => "drive",
    };
    if sized { format!("{bus}{kind}, {} GB free", free >> 30) } else { format!("{bus}{kind}") }
}

/// Programs known to draw over games, hook them or take the card's time. Only these are looked for.
const KNOWN: [(&str, &str); 20] = [
    ("rtss.exe", "RivaTuner"),
    ("msiafterburner.exe", "MSI Afterburner"),
    ("losslessscaling.exe", "Lossless Scaling"),
    ("obs64.exe", "OBS"),
    ("medal.exe", "Medal"),
    ("overwolf.exe", "Overwolf"),
    ("discord.exe", "Discord"),
    ("nvidia overlay.exe", "NVIDIA overlay"),
    ("nvcontainer.exe", "NVIDIA container"),
    ("amdrsserv.exe", "Radeon overlay"),
    ("gamebar.exe", "Xbox Game Bar"),
    ("specialk.exe", "Special K"),
    ("skifsvc64.exe", "Special K"),
    ("wallpaper64.exe", "Wallpaper Engine"),
    ("wallpaper32.exe", "Wallpaper Engine"),
    ("nahimicservice.exe", "Nahimic"),
    ("nahimicsvc64.exe", "Nahimic"),
    ("fpsmonitor.exe", "FPS Monitor"),
    ("capframex.exe", "CapFrameX"),
    ("reshade.exe", "ReShade"),
];

fn programs() -> Vec<&'static str> {
    const PROCESSES: u32 = 2;
    let mut found = Vec::new();
    // SAFETY: a snapshot closed once, and the struct with its size said.
    unsafe {
        let list = CreateToolhelp32Snapshot(PROCESSES, 0);
        if list as isize == -1 {
            return found;
        }
        let mut program: Program = std::mem::zeroed();
        program.size = size_of::<Program>() as u32;
        let mut more = Process32FirstW(list, &mut program) != 0;
        while more {
            let name = text(&program.name).to_lowercase();
            if let Some((_, known)) = KNOWN.iter().find(|(file, _)| *file == name) && !found.contains(known) {
                found.push(*known);
            }
            more = Process32NextW(list, &mut program) != 0;
        }
        CloseHandle(list);
    }
    found.sort_unstable();
    found
}

/// The maker's driver for a card, as its own program names it.
fn driver(gpu: &Gpu) -> String {
    let Some(device) = gpu.device_id() else { return String::new() };
    let id = format!("ven_{:04x}&dev_{device:04x}", gpu.vendor);
    (0..32)
        .map(|index| format!(r"{CARDS}\{index:04}"))
        .find(|key| string(key, "MatchingDeviceId").is_some_and(|found| found.to_lowercase().contains(&id)))
        .map(|key| {
            let version = string(&key, "DriverVersion").unwrap_or_default();
            match string(&key, "RadeonSoftwareVersion") {
                Some(adrenalin) => format!("Adrenalin {adrenalin} ({version})"),
                None if gpu.vendor == NVIDIA => nvidia(&version),
                None => version,
            }
        })
        .unwrap_or_default()
}

/// NVIDIA's own number, the last five figures of Windows' one: 32.0.15.6614 is 566.14.
fn nvidia(version: &str) -> String {
    let figures: String = version.chars().filter(char::is_ascii_digit).collect();
    match figures.len().checked_sub(5).map(|at| figures[at..].split_at(3)) {
        Some((whole, part)) => format!("{whole}.{part} ({version})"),
        None => version.to_owned(),
    }
}

fn on_off(on: Option<bool>) -> &'static str {
    match on {
        Some(true) => "on",
        Some(false) => "off",
        None => "unknown",
    }
}

/// One fact a line, as the log's other opening lines.
pub(crate) fn summary(settings: &Settings, gpus: &[Gpu]) -> Vec<String> {
    let line = |name: &str, said: String| format!("{name:<15}{said}");
    let info = pengvin_linux::cpu::info_text();
    let threads = info.lines().filter(|line| line.starts_with("processor")).count();
    let name = info.lines().find_map(|line| line.strip_prefix("model name\t: ")).unwrap_or("unknown").trim();
    let ram = fitted().map_or_else(|| "unknown".to_owned(), |gb| format!("{gb} GB"));
    let modules = modules().map_or_else(String::new, |(count, speed)| format!(" in {count} at {speed} MT/s"));
    let free = pengvin_linux::mem::available() >> 30;
    let mut lines = vec![
        line("windows", format!("{}, {}", windows(), if pengvin_gpu::vk::own_driver::elevated() { "as administrator" } else { "without administrator rights" })),
        line("processor", format!("{name}, {threads} threads")),
        line("ram", format!("{ram}{modules}, {free} GB free")),
    ];
    for gpu in gpus.iter().filter(|gpu| gpu.memory > 0) {
        let maker = match gpu.vendor {
            AMD => "AMD",
            NVIDIA => "NVIDIA",
            _ => "other",
        };
        let bus = Bus::of(std::slice::from_ref(gpu)).map_or_else(String::new, |bus| {
            let link = bus.link.as_ref().map_or_else(String::new, |link| format!(", PCIe {}", link.summary()));
            format!(", Resizable BAR {} ({} MB){link}", on_off(bus.rebar()), bus.window >> 20)
        });
        lines.push(line("card", format!("{maker} {} rev {}, {} MB, driver {}{bus}", gpu.device, gpu.revision, gpu.memory >> 20, driver(gpu))));
    }
    let scheduling = number(r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers", "HwSchMode").map(|mode| mode == 2);
    let integrity = number(r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity", "Enabled").map(|on| on != 0);
    lines.push(line("screens", screens()));
    lines.push(line("power", format!("{}; card scheduling {}, memory integrity {}", power(), on_off(scheduling), on_off(integrity))));
    if let Some(game) = &settings.game {
        lines.push(line("drives", format!("title on {}; cache on {}", drive_said(game), drive_said(&settings.paths.cache))));
    }
    let programs = programs();
    if !programs.is_empty() {
        lines.push(line("programs", programs.join(", ")));
    }
    lines
}

/// What the launcher warns of beside the card's own row: a title and what to do. None keeps the title from starting.
pub(crate) fn warnings(settings: &Settings) -> Vec<(&'static str, &'static str)> {
    const ENOUGH_GB: u64 = 15;
    let mut found = Vec::new();
    if pengvin_gpu::vk::own_driver::elevated() {
        found.push((en("Started as administrator"), en("Not needed, and can cause problems. Start WingVIn normally.")));
    }
    if settings.game.as_deref().and_then(drive).is_some_and(|drive| drive.turns == Some(true)) {
        found.push((en("Title on a hard drive"), en("Expect long loading and stutter. Move it to an SSD.")));
    }
    if fitted().is_some_and(|gb| gb < ENOUGH_GB) {
        found.push((en("Less than 16 GB of RAM"), en("Expect stutter, or the title closing by itself.")));
    }
    let reach = pengvin_linux::page_file::within_reach();
    if reach != 0 && reach < pengvin_linux::page_file::NEEDED {
        found.push((
            en("Limited virtual memory"),
            en("Available RAM and paging can limit texture streaming. Close heavy apps and check the system-managed page file on your SSD."),
        ));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_modules_are_counted_and_the_slowest_speed_is_told() {
        let module = |size: u16, speed: u16| {
            let mut part = vec![0u8; 0x22];
            (part[0], part[1]) = (17, 0x22);
            part[0x0c..0x0e].copy_from_slice(&size.to_le_bytes());
            part[0x20..0x22].copy_from_slice(&speed.to_le_bytes());
            part.extend(b"DIMM A\0\0");
            part
        };
        let table = [module(16384, 3600), module(0, 0), module(16384, 3200)].concat();
        assert_eq!(modules_in(&table, 17), Some((2, 3200)));
        assert_eq!(modules_in(&[17, 2, 0], 17), None);
    }

    #[test]
    fn nvidia_drivers_go_by_their_own_number() {
        assert_eq!(nvidia("32.0.15.6614"), "566.14 (32.0.15.6614)");
        assert_eq!(nvidia("1"), "1");
    }
}
