//! Who plays: the full-screen choice of a player profile at the start (`larp_hle::profiles`).
//!
//! Shown by `larp run` before the title reads its storage, only when there is more than one
//! profile and `LARP_PROFILE` does not already name one (a restart from F1 keeps the
//! profile that way; F1 > Tools > Switch profile comes back here). A dark screen with one
//! round picture a profile in a row, the chosen one larger with a ring, its name under it.
//!
//! - Pad (any: XInput, PlayStation, generic): d-pad or left stick moves, the bottom face
//!   button (Cross, A) plays, the top one (Triangle, Y) renames.
//! - Keyboard: Left and Right move, Enter plays, F2 renames, Esc quits.
//! - Mouse: a click on a picture plays as that profile.
//!
//! Renaming is typed on the keyboard (Enter keeps the name, Esc leaves it). The picture is
//! drawn into a bitmap of our own (the background's gradient and the smooth circles), the text
//! by GDI on top, like the preload's window: no manifest, no library.

use anyhow::Result;
use larp_hle::profiles::{self, Profile};
use std::path::PathBuf;

/// The storage folder the title gets and, when it is a profile's own, the shared data folder
/// (`larp_hle::runtime::Title::shared`): `storage` unchanged for the first profile.
pub(crate) fn storage_for(storage: PathBuf) -> Result<(PathBuf, Option<PathBuf>)> {
    let Some(data) = storage.parent().map(std::path::Path::to_path_buf) else {
        return Ok((storage, None));
    };
    let all = profiles::load(&data);
    let asked = std::env::var("LARP_PROFILE").ok();
    let named = asked.as_deref().and_then(|id| all.iter().find(|p| p.id == id.trim()).cloned());
    let profile = match named {
        Some(profile) => profile,
        None if all.len() > 1 => match window::pick(&data, all) {
            Some(profile) => profile,
            None => {
                println!("profile        none chosen: quitting");
                std::process::exit(0);
            }
        },
        None => all[0].clone(),
    };
    // A restart from F1 plays on as the same profile.
    // SAFETY: set before the title and its threads start, like the menu's other variables.
    unsafe { std::env::set_var("LARP_PROFILE", &profile.id) };
    if profiles::load(&data).len() > 1 {
        println!("profile        {} ({})", profile.name, profile.id);
    }
    let own = profile.id != profiles::MAIN;
    let folder = profiles::folder(&data, &profile.id);
    profiles::set_active(&data, profile);
    if !own {
        return Ok((storage, None));
    }
    let storage = folder.join("storage");
    std::fs::create_dir_all(&storage)?;
    Ok((storage, Some(data)))
}

/// `larp profiles <data>`: the choice alone, for trying the screen.
pub(crate) fn preview(data: &std::path::Path) -> Result<()> {
    match window::pick(data, profiles::load(data)) {
        Some(profile) => println!("chosen: {} ({})", profile.name, profile.id),
        None => println!("closed without a choice"),
    }
    Ok(())
}

/// What the picker holds while it is open.
struct State {
    data: PathBuf,
    profiles: Vec<Profile>,
    selected: usize,
    /// The name being typed while renaming.
    typing: Option<String>,
    /// A PlayStation pad is connected: its buttons' names are shown.
    playstation: bool,
    chosen: Option<usize>,
}

/// One step of the picker: what a key, a pad button or a click asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Left,
    Right,
    Confirm,
    Rename,
    Back,
    Char(char),
    Erase,
}

/// What the window does after a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    Stay,
    Play,
    Quit,
}

impl State {
    fn step(&mut self, step: Step) -> After {
        if let Some(name) = &mut self.typing {
            match step {
                Step::Char(c) if !c.is_control() && name.chars().count() < profiles::NAME_CHARS => name.push(c),
                Step::Erase => {
                    name.pop();
                }
                Step::Confirm => {
                    let name = self.typing.take().unwrap_or_default();
                    let id = self.profiles[self.selected].id.clone();
                    if matches!(profiles::rename(&self.data, &id, &name), Ok(true)) {
                        self.profiles = profiles::load(&self.data);
                        self.selected = self.profiles.iter().position(|p| p.id == id).unwrap_or(0);
                    }
                }
                Step::Back => self.typing = None,
                _ => {}
            }
            return After::Stay;
        }
        let n = self.profiles.len();
        match step {
            Step::Left => self.selected = (self.selected + n - 1) % n,
            Step::Right => self.selected = (self.selected + 1) % n,
            Step::Confirm => {
                self.chosen = Some(self.selected);
                return After::Play;
            }
            Step::Rename => self.typing = Some(self.profiles[self.selected].name.clone()),
            Step::Back => return After::Quit,
            Step::Char(_) | Step::Erase => {}
        }
        After::Stay
    }
}

/// The text of the hint line: the pad's button names when a pad is there, the keys always.
fn hint(playstation: bool, typing: bool) -> String {
    let tr = larp_core::i18n::text;
    if typing {
        return format!("Enter  {}      Esc  {}", tr("profiles.keep_name"), tr("profiles.cancel"));
    }
    let (confirm, rename) = if playstation { ("\u{2715}", "\u{25B3}") } else { ("A", "Y") };
    format!(
        "{confirm} / Enter  {}      {rename} / F2  {}      Esc  {}",
        tr("profiles.play"),
        tr("profiles.rename"),
        tr("profiles.quit")
    )
}

/// The first letter of a name, upper case, for its picture.
fn initial(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

/// The pictures' colours (`Profile::colour`), red, green, blue.
const COLOURS: [(u8, u8, u8); profiles::COLOURS as usize] = [
    (0, 112, 209),
    (214, 62, 96),
    (24, 160, 120),
    (226, 142, 36),
    (132, 84, 214),
    (0, 164, 196),
    (196, 72, 176),
    (110, 122, 140),
];

/// Where the pictures are in a client area of `w` by `h` pixels at `scale` (pixels a unit of
/// 96 dots an inch): each one's centre and radius, the chosen one larger.
fn layout(w: i32, h: i32, scale: f32, n: usize, selected: usize) -> Vec<(i32, i32, i32)> {
    let gap = ((230.0 * scale) as i32).min((w - (60.0 * scale) as i32) / n.max(1) as i32);
    let small = (gap as f32 * 0.30) as i32;
    let large = (gap as f32 * 0.39) as i32;
    let y = h * 48 / 100;
    (0..n)
        .map(|i| {
            let x = w / 2 + (2 * i as i32 - (n as i32 - 1)) * gap / 2;
            (x, y, if i == selected { large } else { small })
        })
        .collect()
}

#[cfg(windows)]
mod window {
    use super::{After, COLOURS, State, Step, hint, initial, layout};
    use larp_hle::profiles::Profile;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, DrawTextW, EndPaint, HDC, InvalidateRect, PAINTSTRUCT, SRCCOPY, SelectObject,
        SetBkMode, SetTextColor,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
        GetSystemMetrics, IDC_ARROW, KillTimer, LoadCursorW, LoadIconW, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
        SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SetForegroundWindow, SetTimer, ShowWindow, TranslateMessage, WM_APP, WM_CHAR,
        WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_POPUP,
    };

    const DT_CENTER: u32 = 0x1;
    const DT_VCENTER: u32 = 0x4;
    const DT_SINGLELINE: u32 = 0x20;
    const DT_NOPREFIX: u32 = 0x800;
    const DT_END_ELLIPSIS: u32 = 0x8000;
    /// A pad's step, sent to the window by the pad thread: `wparam` is the step.
    const PAD_STEP: u32 = WM_APP + 1;

    static STATE: Mutex<Option<State>> = Mutex::new(None);
    static OPEN: AtomicBool = AtomicBool::new(false);
    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    /// The caret of the name being typed is shown (it blinks on the timer).
    static CARET: AtomicBool = AtomicBool::new(true);

    fn state() -> std::sync::MutexGuard<'static, Option<State>> {
        STATE.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Pixels a unit: the screen's scaling, and no less than the screen's height over 1080,
    /// so that the choice is as large on a television across the room.
    fn scale() -> f32 {
        // SAFETY: plain queries.
        let (dpi, height) = unsafe { (GetDpiForSystem() as f32, GetSystemMetrics(SM_CYSCREEN) as f32) };
        (dpi.max(96.0) / 96.0).max(height / 1080.0)
    }

    const fn colour(r: u32, g: u32, b: u32) -> u32 {
        r | g << 8 | b << 16
    }

    /// One pixel of the bitmap (`0x00RRGGBB`) with `over` laid on it by `cover` (0 to 1).
    fn blend(under: u32, over: (f32, f32, f32), cover: f32) -> u32 {
        let mix = |shift: u32, c: f32| {
            let u = (under >> shift & 0xFF) as f32;
            ((u + (c - u) * cover).round().clamp(0.0, 255.0) as u32) << shift
        };
        mix(16, over.0) | mix(8, over.1) | mix(0, over.2)
    }

    /// The background: a dark blue that fades to near black downwards, lighter in the middle.
    fn background(pixels: &mut [u32], w: usize, h: usize) {
        for y in 0..h {
            let t = y as f32 / h.max(1) as f32;
            let row = &mut pixels[y * w..(y + 1) * w];
            for (x, pixel) in row.iter_mut().enumerate() {
                let s = (x as f32 / w.max(1) as f32 - 0.5).abs() * 2.0;
                let glow = (1.0 - s * s).max(0.0) * (1.0 - (t - 0.45).abs() * 1.6).max(0.0);
                let r = 6.0 + 10.0 * glow;
                let g = 12.0 + 26.0 * glow + 8.0 * (1.0 - t);
                let b = 28.0 + 62.0 * glow + 26.0 * (1.0 - t);
                *pixel = (r as u32) << 16 | (g as u32) << 8 | b as u32;
            }
        }
    }

    /// A smooth disc of `rgb` (lighter at its top) at (`cx`, `cy`), and for the chosen one a
    /// white ring around it.
    fn disc(pixels: &mut [u32], w: usize, h: usize, (cx, cy, radius): (i32, i32, i32), rgb: (u8, u8, u8), ring: bool, dim: bool) {
        let s = scale();
        let (gap, thick) = (5.0 * s, 3.5 * s);
        let reach = radius as f32 + gap + thick + 2.0;
        let (x0, x1) = ((cx as f32 - reach).max(0.0) as usize, ((cx as f32 + reach) as usize).min(w.saturating_sub(1)));
        let (y0, y1) = ((cy as f32 - reach).max(0.0) as usize, ((cy as f32 + reach) as usize).min(h.saturating_sub(1)));
        let fade = if dim { 0.62 } else { 1.0 };
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (dx, dy) = (x as f32 - cx as f32, y as f32 - cy as f32);
                let d = (dx * dx + dy * dy).sqrt();
                let at = y * w + x;
                let inside = (radius as f32 + 0.5 - d).clamp(0.0, 1.0);
                if inside > 0.0 {
                    let light = (1.12 - 0.34 * (dy / radius as f32 + 1.0) / 2.0) * fade;
                    let c = (f32::from(rgb.0) * light, f32::from(rgb.1) * light, f32::from(rgb.2) * light);
                    pixels[at] = blend(pixels[at], c, inside);
                }
                if ring {
                    let inner = radius as f32 + gap;
                    let cover = (d - inner + 0.5).clamp(0.0, 1.0) * (inner + thick + 0.5 - d).clamp(0.0, 1.0);
                    if cover > 0.0 {
                        pixels[at] = blend(pixels[at], (255.0, 255.0, 255.0), cover);
                    }
                }
            }
        }
    }

    /// # Safety
    /// `dc` is a device context to draw into.
    unsafe fn text(dc: HDC, what: &str, r: RECT, size: f32, weight: i32, colour: u32) {
        unsafe {
            let chinese = larp_core::i18n::language().starts_with("zh");
            let face = wide(if chinese { "Microsoft YaHei UI" } else { "Segoe UI" });
            let font = CreateFontW(-((size * scale()) as i32), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
            let old = SelectObject(dc, font);
            SetTextColor(dc, colour);
            let mut r = r;
            let w = wide(what);
            DrawTextW(dc, w.as_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
            SelectObject(dc, old);
            DeleteObject(font);
        }
    }

    /// # Safety
    /// `dc` is the window's device context, `client` its client area.
    unsafe fn paint(dc: HDC, client: &RECT) {
        let (w, h) = (client.right.max(1), client.bottom.max(1));
        let guard = state();
        let Some(s) = guard.as_ref() else { return };
        unsafe {
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Top row first.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let mem = CreateCompatibleDC(dc);
            let bitmap = CreateDIBSection(mem, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(mem);
                return;
            }
            let old = SelectObject(mem, bitmap);
            // SAFETY: the bitmap's own `w * h` pixels of 32 bits, ours until it is deleted.
            let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (w * h) as usize);
            background(pixels, w as usize, h as usize);
            let places = layout(w, h, scale(), s.profiles.len(), s.selected);
            for (i, (profile, &place)) in s.profiles.iter().zip(&places).enumerate() {
                let rgb = COLOURS[profile.colour as usize % COLOURS.len()];
                disc(pixels, w as usize, h as usize, place, rgb, i == s.selected, i != s.selected);
            }
            SetBkMode(mem, 1);
            let sc = scale();
            let px = |v: f32| (v * sc) as i32;
            let white = colour(255, 255, 255);
            let soft = colour(168, 180, 204);
            let head = RECT { left: 0, top: h * 17 / 100, right: w, bottom: h * 17 / 100 + px(64.0) };
            text(mem, larp_core::i18n::text("profiles.title"), head, 40.0, 300, white);
            for (i, (profile, &(x, y, radius))) in s.profiles.iter().zip(&places).enumerate() {
                let on = i == s.selected;
                let letter = RECT { left: x - radius, top: y - radius, right: x + radius, bottom: y + radius };
                text(mem, &initial(&profile.name), letter, radius as f32 / sc * 0.9, 600, if on { white } else { colour(214, 220, 232) });
                let half = px(108.0);
                let top = y + places.iter().map(|p| p.2).max().unwrap_or(radius) + px(26.0);
                let name = RECT { left: x - half, top, right: x + half, bottom: top + px(36.0) };
                match (&s.typing, on) {
                    (Some(typed), true) => {
                        let caret = if CARET.load(Ordering::Relaxed) { "|" } else { " " };
                        text(mem, &format!("{typed}{caret}"), name, 22.0, 600, white);
                        let line = RECT { left: name.left, top: name.bottom + px(2.0), right: name.right, bottom: name.bottom + px(4.0) };
                        for yy in line.top.max(0)..line.bottom.min(h) {
                            for xx in line.left.max(0)..line.right.min(w) {
                                pixels[(yy * w + xx) as usize] = 0x00FF_FFFF;
                            }
                        }
                    }
                    _ => text(mem, &profile.name, name, if on { 22.0 } else { 19.0 }, if on { 600 } else { 400 }, if on { white } else { soft }),
                }
            }
            if s.typing.is_some() {
                let note = RECT { left: 0, top: h * 74 / 100, right: w, bottom: h * 74 / 100 + px(30.0) };
                text(mem, larp_core::i18n::text("profiles.type_name"), note, 17.0, 400, soft);
            }
            let foot = RECT { left: 0, top: h - px(86.0), right: w, bottom: h - px(50.0) };
            text(mem, &hint(s.playstation, s.typing.is_some()), foot, 19.0, 400, soft);
            BitBlt(dc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old);
            DeleteObject(bitmap);
            DeleteDC(mem);
        }
    }

    /// Takes a step and does what follows: draws again, plays or quits.
    unsafe fn take(hwnd: HWND, step: Step) {
        let after = state().as_mut().map_or(After::Quit, |s| s.step(step));
        CARET.store(true, Ordering::Relaxed);
        unsafe {
            match after {
                After::Stay => {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                After::Play | After::Quit => {
                    DestroyWindow(hwnd);
                }
            }
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        unsafe {
            match message {
                WM_ERASEBKGND => return 1,
                WM_PAINT => {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    let dc = BeginPaint(hwnd, &mut ps);
                    let mut client: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut client);
                    paint(dc, &client);
                    EndPaint(hwnd, &ps);
                    return 0;
                }
                WM_TIMER => {
                    if state().as_ref().is_some_and(|s| s.typing.is_some()) {
                        CARET.fetch_xor(true, Ordering::Relaxed);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    return 0;
                }
                WM_KEYDOWN => {
                    let typing = state().as_ref().is_some_and(|s| s.typing.is_some());
                    let step = match wparam as u32 {
                        0x25 if !typing => Some(Step::Left),
                        0x27 if !typing => Some(Step::Right),
                        0x0D => Some(Step::Confirm),
                        0x1B => Some(Step::Back),
                        0x71 if !typing => Some(Step::Rename),
                        0x08 if typing => Some(Step::Erase),
                        _ => None,
                    };
                    if let Some(step) = step {
                        take(hwnd, step);
                    }
                    return 0;
                }
                WM_CHAR => {
                    if let Some(c) = char::from_u32(wparam as u32).filter(|c| !c.is_control()) {
                        take(hwnd, Step::Char(c));
                    }
                    return 0;
                }
                PAD_STEP => {
                    let typing = state().as_ref().is_some_and(|s| s.typing.is_some());
                    let step = match wparam {
                        0 => Some(Step::Left),
                        1 => Some(Step::Right),
                        2 => Some(Step::Confirm),
                        3 => Some(Step::Rename),
                        // The pad's back button leaves a rename; it does not quit Larp.
                        4 if typing => Some(Step::Back),
                        _ => None,
                    };
                    // While a name is typed the pad only keeps or leaves it.
                    if let Some(step) = step.filter(|s| !typing || matches!(s, Step::Confirm | Step::Back)) {
                        take(hwnd, step);
                    } else if wparam == 5 {
                        // The pads changed (a PlayStation pad came or went): the hint's names.
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    return 0;
                }
                WM_LBUTTONUP => {
                    let (x, y) = ((lparam & 0xFFFF) as i16 as i32, (lparam >> 16 & 0xFFFF) as i16 as i32);
                    let mut client: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut client);
                    let hit = state().as_mut().and_then(|s| {
                        if s.typing.is_some() {
                            return None;
                        }
                        let places = layout(client.right, client.bottom, scale(), s.profiles.len(), s.selected);
                        let at = places.iter().position(|&(cx, cy, r)| (x - cx).pow(2) + (y - cy).pow(2) <= r * r)?;
                        s.selected = at;
                        Some(at)
                    });
                    if hit.is_some() {
                        take(hwnd, Step::Confirm);
                    }
                    return 0;
                }
                WM_CLOSE => {
                    DestroyWindow(hwnd);
                    return 0;
                }
                WM_DESTROY => {
                    KillTimer(hwnd, 1);
                    OPEN.store(false, Ordering::Release);
                    PostQuitMessage(0);
                    return 0;
                }
                _ => {}
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
    }

    /// Reads the pads while the window is open and sends it their steps: a press once, a
    /// held left or right again after 400 ms and then every 160 ms.
    fn pads() {
        use std::time::{Duration, Instant};
        let mut before = larp_hle::modules::gameinput::menu_pad();
        // What is held when the window opens (the button that started Larp) does not count.
        let mut held_since: Option<(usize, Instant, Instant)> = None;
        let send = |step: usize| {
            let hwnd = WINDOW.load(Ordering::Acquire);
            if hwnd != 0 {
                // SAFETY: a message to our own window; ignored if it is gone.
                unsafe { PostMessageW(hwnd as HWND, PAD_STEP, step, 0) };
            }
        };
        while OPEN.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(8));
            let now = larp_hle::modules::gameinput::menu_pad();
            let time = Instant::now();
            for (step, (is, was)) in [(now.left, before.left), (now.right, before.right)].into_iter().enumerate() {
                if is && !was {
                    send(step);
                    held_since = Some((step, time, time + Duration::from_millis(400)));
                } else if is && let Some((held, _, again)) = held_since.as_mut().filter(|h| h.0 == step) {
                    if time >= *again {
                        send(*held);
                        *again = time + Duration::from_millis(160);
                    }
                } else if !is && held_since.is_some_and(|h| h.0 == step) {
                    held_since = None;
                }
            }
            for (step, is, was) in [(2, now.confirm, before.confirm), (3, now.top, before.top), (4, now.back, before.back)] {
                if is && !was {
                    send(step);
                }
            }
            if now.playstation != before.playstation {
                if let Some(s) = state().as_mut() {
                    s.playstation = now.playstation;
                }
                send(5);
            }
            before = now;
        }
    }

    /// Shows the picker and returns the profile chosen, `None` when it was closed (quit) or
    /// could not be shown and so nothing was chosen... in which case the first profile plays.
    pub(super) fn pick(data: &Path, profiles: Vec<Profile>) -> Option<Profile> {
        let first = profiles[0].clone();
        let playstation = larp_hle::modules::gameinput::playstation_pad_present();
        *state() = Some(State { data: data.to_path_buf(), profiles, selected: 0, typing: None, playstation, chosen: None });
        // SAFETY: a window of our own class on this thread, with its message loop.
        let made = unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class = wide("LarpProfiles");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(proc),
                hInstance: instance,
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hIcon: LoadIconW(instance, std::ptr::without_provenance(1)),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
            let title = wide("Larp");
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if !hwnd.is_null() {
                WINDOW.store(hwnd as isize, Ordering::Release);
                OPEN.store(true, Ordering::Release);
                let pads = std::thread::Builder::new().name("profile picker pads".into()).spawn(pads);
                SetTimer(hwnd, 1, 500, None);
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                OPEN.store(false, Ordering::Release);
                WINDOW.store(0, Ordering::Release);
                if let Ok(pads) = pads {
                    let _ = pads.join();
                }
            }
            !hwnd.is_null()
        };
        let ended = state().take();
        if !made {
            println!("profile        the choice could not be shown ({}): the first profile plays", std::io::Error::last_os_error());
            return Some(first);
        }
        let ended = ended?;
        ended.chosen.and_then(|at| ended.profiles.get(at).cloned())
    }
}

#[cfg(not(windows))]
mod window {
    use larp_hle::profiles::Profile;
    use std::path::Path;

    pub(super) fn pick(_data: &Path, profiles: Vec<Profile>) -> Option<Profile> {
        profiles.into_iter().next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(names: &[&str]) -> (State, PathBuf) {
        let data = std::env::temp_dir().join(format!("larp-profile-pick-{}-{}", names.len(), std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        for _ in 1..names.len() {
            profiles::add(&data).unwrap();
        }
        let all = profiles::load(&data);
        (State { data: data.clone(), profiles: all, selected: 0, typing: None, playstation: false, chosen: None }, data)
    }

    #[test]
    fn left_and_right_go_round_and_confirm_plays_the_chosen_one() {
        let (mut s, data) = state(&["a", "b", "c"]);
        assert_eq!(s.step(Step::Left), After::Stay);
        assert_eq!(s.selected, 2);
        s.step(Step::Right);
        s.step(Step::Right);
        assert_eq!(s.selected, 1);
        assert_eq!(s.step(Step::Confirm), After::Play);
        assert_eq!(s.chosen, Some(1));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn renaming_types_a_name_keeps_it_on_confirm_and_leaves_it_on_back() {
        let (mut s, data) = state(&["a", "b"]);
        s.step(Step::Right);
        s.step(Step::Rename);
        for _ in 0.."Player 2".len() {
            s.step(Step::Erase);
        }
        for c in "Lucia".chars() {
            s.step(Step::Char(c));
        }
        // While typing, moving does nothing and confirm keeps the name, without playing.
        assert_eq!(s.step(Step::Left), After::Stay);
        assert_eq!(s.selected, 1);
        assert_eq!(s.step(Step::Confirm), After::Stay);
        assert_eq!(s.profiles[1].name, "Lucia");
        assert_eq!(profiles::load(&data)[1].name, "Lucia");
        s.step(Step::Rename);
        s.step(Step::Char('x'));
        assert_eq!(s.step(Step::Back), After::Stay);
        assert_eq!(s.profiles[1].name, "Lucia");
        // Back outside a rename quits.
        assert_eq!(s.step(Step::Back), After::Quit);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn the_pictures_are_centred_in_a_row_with_the_chosen_one_larger() {
        let places = layout(1920, 1080, 1.0, 3, 1);
        assert_eq!(places.iter().map(|p| p.0).collect::<Vec<_>>(), [730, 960, 1190]);
        assert!(places[1].2 > places[0].2 && places[0].2 == places[2].2);
        // Eight still fit a narrow screen.
        let places = layout(1280, 720, 1.0, 8, 0);
        assert!(places[0].0 - places[0].2 > 0 && places[7].0 + places[7].2 < 1280);
    }

    #[test]
    fn the_first_letter_stands_for_a_name() {
        assert_eq!(initial("lucia"), "L");
        assert_eq!(initial("  42nd"), "4");
        assert_eq!(initial("!!"), "?");
    }
}
