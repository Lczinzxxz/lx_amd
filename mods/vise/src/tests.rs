//! What VISE does with another mod's `mods` folder, against a host table that records the calls.

use super::*;
use pengvin_mod::{ABI_VERSION, HostApi};
use std::cell::{Cell, RefCell};
use std::ffi::CStr;

// The unit tests are not linked with the port (port/pengvin_vise.cpp), so these stand in for the calls of it that
// registering a folder makes. Each test runs on its own thread and sees its own counts. The real texture rescan is
// tested in tests/textures_reload.rs.
thread_local! {
    static STREAM_RESCANS: Cell<u32> = const { Cell::new(0) };
    static TEXTURE_RESCANS: Cell<u32> = const { Cell::new(0) };
    static LAYER1_ROOTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

#[unsafe(no_mangle)]
extern "C" fn vise_vfs_register_override_root(dir: *const std::ffi::c_char) -> bool {
    if dir.is_null() {
        return false;
    }
    let raw = PathBuf::from(unsafe { CStr::from_ptr(dir) }.to_string_lossy().into_owned());
    let key = fs::canonicalize(&raw).unwrap_or(raw).to_string_lossy().into_owned();
    LAYER1_ROOTS.with(|roots| {
        let mut roots = roots.borrow_mut();
        if roots.contains(&key) {
            return false;
        }
        roots.push(key);
        true
    })
}

#[unsafe(no_mangle)]
extern "C" fn vise_vfs_request_rescan() {
    STREAM_RESCANS.set(STREAM_RESCANS.get() + 1);
}

#[unsafe(no_mangle)]
extern "C" fn vise_textures_request_rescan() -> bool {
    TEXTURE_RESCANS.set(TEXTURE_RESCANS.get() + 1);
    true
}

// Unused `handle_event` branches reference these C++ entry points; abort if any test reaches them.
#[unsafe(no_mangle)]
extern "C" fn pengvin_vise_get_gameui_api_v1() -> *const std::ffi::c_void {
    not_expected();
    std::ptr::null()
}

#[unsafe(no_mangle)]
extern "C" fn pengvin_vise_get_tick_counter() -> *const std::ffi::c_void {
    not_expected();
    std::ptr::null()
}

#[unsafe(no_mangle)]
extern "C" fn pengvin_vise_register_vk_provider(_fn_ptr: usize) {
    not_expected();
}

#[unsafe(no_mangle)]
extern "C" fn pengvin_vise_register_native_folder(
    _name: *const std::ffi::c_char,
    _dir: *const std::ffi::c_char,
    _own: bool,
) {
}
#[unsafe(no_mangle)]
extern "C" fn pengvin_vise_register_plugin(_name: *const std::ffi::c_char, _init: usize, _shutdown: usize) {
    not_expected();
}

#[unsafe(no_mangle)]
extern "C" fn pengvin_vise_register_shvi_plugin(
    _name: *const std::ffi::c_char,
    _dir: *const std::ffi::c_char,
    _load: usize,
    _unload: usize,
) {
    not_expected();
}

#[unsafe(no_mangle)]
extern "C" fn pengvin_vise_register_vicehook_plugin(
    _name: *const std::ffi::c_char,
    _dir: *const std::ffi::c_char,
    _bind: usize,
    _attach: usize,
    _detach: usize,
    _on_load: usize,
) {
    not_expected();
}

#[unsafe(no_mangle)]
extern "C" fn pengvin_vise_emit_event(_name: *const std::ffi::c_char, _payload: *const std::ffi::c_char) {
    not_expected();
}

/// The overrides the mod under test registered, and its log.
#[derive(Default)]
struct Calls {
    overrides: Mutex<Vec<String>>,
    log: Mutex<Vec<String>>,
}

unsafe extern "C" fn record_override(ctx: usize, suffix: Utf8, _offset: u64, _data: *const u8, _len: usize) -> u64 {
    let calls = unsafe { &*(ctx as *const Calls) };
    let mut overrides = calls.overrides.lock().unwrap();
    overrides.push(unsafe { suffix.text(4096) }.unwrap().to_owned());
    overrides.len() as u64
}

unsafe extern "C" fn record_log(ctx: usize, _level: u8, msg: Utf8) {
    let calls = unsafe { &*(ctx as *const Calls) };
    calls.log.lock().unwrap().push(unsafe { msg.text(4096) }.unwrap().to_owned());
}

extern "C" fn not_expected() {
    eprintln!("a host call the test does not stand in for");
    std::process::abort();
}

struct Fixture {
    root: PathBuf,
    calls: &'static Calls,
    vise: ViseMod,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("vise-mods-folder-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("vise/scripts-stage")).unwrap();
        // Leaked, as the real host's table outlives the mod.
        let calls: &'static Calls = Box::leak(Box::default());
        let mod_dir: &'static str = Box::leak(root.join("vise").to_str().unwrap().to_owned().into_boxed_str());
        let ctx = std::ptr::from_ref(calls) as usize;
        let mut api = Box::new(std::mem::MaybeUninit::<HostApi>::uninit());
        let api = unsafe {
            // Every call aborts except those replaced below.
            let words = size_of::<HostApi>() / size_of::<usize>();
            std::slice::from_raw_parts_mut(api.as_mut_ptr().cast::<std::mem::MaybeUninit<usize>>(), words)
                .fill(std::mem::MaybeUninit::new(not_expected as *const () as usize));
            let p = api.as_mut_ptr();
            (&raw mut (*p).abi_version).write(ABI_VERSION);
            (&raw mut (*p).size).write(size_of::<HostApi>() as u32);
            (&raw mut (*p).mod_dir).write(Utf8::new(mod_dir));
            (&raw mut (*p).data_dir).write(Utf8::new(""));
            (&raw mut (*p).ctx).write(ctx);
            (&raw mut (*p).log).write(record_log);
            (&raw mut (*p).world.ctx).write(ctx);
            (&raw mut (*p).world.register_vfs_override).write(record_override);
            Box::leak(api).as_ptr()
        };
        let host = unsafe { Host::from_raw(api) }.unwrap();
        let vise = ViseMod {
            host,
            scripts: ScriptSync::new(root.join("vise/scripts-stage"), Box::new(|_, _| {})),
            subs: Mutex::default(),
            warned_kept_textures: Mutex::default(),
            staged_stream_files: Mutex::default(),
            staged_textures: Mutex::new(TextureStage::new(root.join("vise/mods/textures"))),
            #[cfg(windows)]
            win_shims: Mutex::new(None),
            mcp_enabled: AtomicBool::default(),
            mcp_port_index: AtomicU32::default(),
            mcp_allow_eval: AtomicBool::default(),
            screenshot_backend: AtomicU32::default(),
        };
        Self { root, calls, vise }
    }

    fn write(&self, rel: &str) {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, rel).unwrap();
    }

    fn register(&self, dir: &str) {
        self.vise.register_vfs_dir(&self.root.join(dir));
    }

    fn log_lines_with(&self, text: &str) -> usize {
        self.calls.log.lock().unwrap().iter().filter(|line| line.contains(text)).count()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Where streamed files are laid: on Windows in the mods folder itself.
const STREAM: &str = if cfg!(windows) { "stream" } else { "vise/mods/stream" };

#[test]
fn stream_texture_and_layer1_folders_route_to_vise_vfs_without_directstorage() {
    let f = Fixture::new("split");
    f.write("bag/mods/textures/bag/a.dgtex");
    f.write("bag/mods/textures/notes.txt");
    f.write("bag/mods/stream/addon/a.zdr");
    f.write("bag/mods/common/data/a.meta");
    f.write("bag/mods/audio/sfx/core.resident/weapons.awc");
    f.register("bag/mods");

    assert!(f.calls.overrides.lock().unwrap().is_empty(), "DirectStorage register_vfs_override must not be called");
    assert!(f.root.join("vise/mods/textures/bag/a.dgtex").is_file());
    assert!(f.root.join("vise/mods/textures").join(texture_staging::MANIFEST).is_file());
    assert!(f.root.join(STREAM).join("addon/a.zdr").is_file());
    let expected_root = fs::canonicalize(f.root.join("bag/mods"))
        .unwrap()
        .to_string_lossy()
        .into_owned();
    LAYER1_ROOTS.with(|roots| assert_eq!(*roots.borrow(), [expected_root]));
    assert_eq!(f.log_lines_with("staged 1 texture file(s)"), 1);
    assert_eq!(f.log_lines_with("registered Layer 1 VFS root"), 1);
    assert_eq!((STREAM_RESCANS.get(), TEXTURE_RESCANS.get()), (1, 1));
}

#[test]
fn a_mod_that_registers_twice_is_staged_once() {
    let f = Fixture::new("twice");
    f.write("bag/mods/textures/a.dgtex");
    f.write("bag/mods/audio/sfx/core.resident/weapons.awc");
    f.register("bag/mods");
    f.register("bag/mods");
    f.register("bag/mods/.");
    assert!(f.calls.overrides.lock().unwrap().is_empty());
    assert_eq!(f.log_lines_with("staged"), 1);
    assert_eq!(f.log_lines_with("registered Layer 1 VFS root"), 1);
    assert_eq!(f.log_lines_with("kept"), 0);
    assert_eq!((STREAM_RESCANS.get(), TEXTURE_RESCANS.get()), (1, 1));

    // Files added to an already-registered folder are still picked up on a later registration.
    f.write("bag/mods/stream/addon/late.zdr");
    f.register("bag/mods");
    assert!(f.root.join(STREAM).join("addon/late.zdr").is_file());
    assert_eq!(STREAM_RESCANS.get(), 2);

    // A second mod's textures are looked for again.
    f.write("hats/mods/textures/b.dgtex");
    f.register("hats/mods");
    assert_eq!(TEXTURE_RESCANS.get(), 2);
    assert_eq!(STREAM_RESCANS.get(), 2);
}

#[test]
fn stream_texture_and_top_level_files_alone_do_not_register_layer1_root() {
    let f = Fixture::new("no-layer1");
    f.write("only-assets/mods/README.txt");
    f.write("only-assets/mods/stream/addon/a.zdr");
    f.write("only-assets/mods/textures/a.dgtex");
    f.write("only-assets/mods/.vise_cache/old.meta");
    f.write("only-assets/mods/.disabled/common/a.meta");
    f.register("only-assets/mods");

    assert!(f.calls.overrides.lock().unwrap().is_empty());
    LAYER1_ROOTS.with(|roots| assert!(roots.borrow().is_empty()));
    assert_eq!(f.log_lines_with("registered Layer 1 VFS root"), 0);
    assert_eq!((STREAM_RESCANS.get(), TEXTURE_RESCANS.get()), (1, 1));
}

#[test]
fn patches_only_mod_registers_layer1_root() {
    let f = Fixture::new("patches-only");
    f.write("patchmod/vfs/patches/tune.vpatch.json");
    f.register("patchmod/vfs");

    assert!(f.calls.overrides.lock().unwrap().is_empty());
    let expected_root = fs::canonicalize(f.root.join("patchmod/vfs"))
        .unwrap()
        .to_string_lossy()
        .into_owned();
    LAYER1_ROOTS.with(|roots| assert_eq!(*roots.borrow(), [expected_root]));
    assert_eq!(f.log_lines_with("registered Layer 1 VFS root"), 1);
    assert_eq!((STREAM_RESCANS.get(), TEXTURE_RESCANS.get()), (1, 0));
}

#[test]
fn the_players_texture_is_kept_and_named_in_the_log() {
    let f = Fixture::new("player");
    f.write("vise/mods/textures/a.dgtex");
    f.write("bag/mods/textures/a.dgtex");
    f.register("bag/mods");
    f.register("bag/mods");
    assert_eq!(fs::read_to_string(f.root.join("vise/mods/textures/a.dgtex")).unwrap(), "vise/mods/textures/a.dgtex");
    assert_eq!((f.log_lines_with("kept the a.dgtex"), f.log_lines_with("staged")), (1, 0));
    assert_eq!(TEXTURE_RESCANS.get(), 0);
}

#[test]
fn rescan_event_requests_vfs_and_texture_rescans_with_any_payload() {
    let f = Fixture::new("rescan-event");
    f.vise.handle_event(TOPIC_RESCAN, "");
    assert_eq!((STREAM_RESCANS.get(), TEXTURE_RESCANS.get()), (1, 1));
    assert_eq!(f.log_lines_with("VFS rescan requested by a mod"), 1);

    // Payload is ignored, including non-JSON text.
    f.vise.handle_event(TOPIC_RESCAN, "not-json");
    assert_eq!((STREAM_RESCANS.get(), TEXTURE_RESCANS.get()), (2, 2));
    assert_eq!(f.log_lines_with("VFS rescan requested by a mod"), 2);
}
