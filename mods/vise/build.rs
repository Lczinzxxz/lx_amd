use std::path::{Path, PathBuf};

fn collect_cpp(dir: &Path, skip: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            out.extend(collect_cpp(&path, skip));
            continue;
        }
        let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        if ext != "cpp" && ext != "cc" {
            continue;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if skip.contains(&name) {
            continue;
        }
        out.push(path);
    }
    out.sort();
    out
}

fn is_windows_target() -> bool {
    std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
}

fn base_cpp(std_ver: &str) -> cc::Build {
    let mut b = cc::Build::new();
    b.cpp(true)
        .std(std_ver)
        .opt_level(2)
        .debug(false)
        .cargo_metadata(false)
        .warnings(false)
        .define("NDEBUG", None)
        // Every C++ translation unit in VISE must share PENGVIN_NATIVE so headers with
        // conditional members/inlines (modshop_tables.hpp, timecycle.hpp, vehicle_durability.hpp,
        // readable_memory.hpp, script_program_1021.hpp) never hit an ODR mismatch.
        .define("PENGVIN_NATIVE", None);
    if is_windows_target() {
        b.define("NOMINMAX", None)
            .define("WIN32_LEAN_AND_MEAN", None)
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .define("getHookVersion", HOOK_VERSION)
            .flag("/w")
            .flag("/EHsc")
            .flag("/bigobj");
    } else {
        b.flag("-w")
            .flag("-fvisibility=hidden")
            .flag("-fvisibility-inlines-hidden");
        // Clang makes no unique symbols and refuses the flag.
        if !b.get_compiler().is_like_clang() {
            b.flag("-fno-gnu-unique");
        }
    }
    b
}

fn emit_test_archives(archives: &[PathBuf]) {
    if is_windows_target() {
        for a in archives {
            println!("cargo::rustc-link-arg-tests={}", a.display());
        }
        for lib in ["ws2_32.lib", "user32.lib", "advapi32.lib", "psapi.lib", "gdi32.lib"] {
            println!("cargo::rustc-link-arg-tests={lib}");
        }
    } else {
        println!("cargo::rustc-link-arg-tests=-Wl,--whole-archive");
        for a in archives {
            println!("cargo::rustc-link-arg-tests={}", a.display());
        }
        println!("cargo::rustc-link-arg-tests=-Wl,--no-whole-archive");
        println!("cargo::rustc-link-arg-tests=-lstdc++");
        println!("cargo::rustc-link-arg-tests=-lpthread");
    }
}

/// vise.dll's name for ViceHook's getHookVersion. Kerosene counts the modules that have the plain one and tells the
/// player that ViceHook is loaded twice; only ViceHook.dll may have it.
const HOOK_VERSION: &str = "vise_vh_getHookVersion";

/// Builds tiny `/NOENTRY` PE64 export-forwarder DLLs so unmodified Windows VISE `.asi` and
/// ViceHook `.asi` plugins resolve `GetModuleHandleW(L"vise_core.dll")`, `ViceHook.dll`,
/// `vise-menu.asi`, `vise-vfs.asi`, `vise-textures.asi`, and `vise-luau.asi` directly into
/// `vise.dll` without API hooking.
fn build_windows_compat_shims(out: &Path, shvi_sdk_inc: &Path) {
    let dispatch_path = shvi_sdk_inc.join("vicehook/dispatch.h");
    println!("cargo::rerun-if-changed={}", dispatch_path.display());
    let dispatch_text = std::fs::read_to_string(&dispatch_path)
        .unwrap_or_else(|e| panic!("{}: {e}", dispatch_path.display()));
    let mut vh_exports = Vec::new();
    for line in dispatch_text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("X(") else { continue };
        let mut parts = rest.splitn(3, ',');
        let _ret = parts.next();
        if let Some(name) = parts.next() {
            let name = name.trim();
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                vh_exports.push(name.to_owned());
            }
        }
    }
    assert!(
        vh_exports.len() >= 100,
        "expected >=100 ViceHook exports in {}, got {}",
        dispatch_path.display(),
        vh_exports.len()
    );

    let vise_core_exports: &[&str] = &[
        "vise_core_early_register_hook_v1",
        "vise_core_early_unregister_hook_v1",
        "vise_core_get_gameui_api",
        "vise_core_get_imgui_alloc_funcs",
        "vise_core_get_imgui_context",
        "vise_core_get_imgui_version",
        "vise_core_get_modshop_api_v1",
        "vise_core_get_native_tracer_bridge",
        "vise_core_get_reloadable_plugin_count",
        "vise_core_get_status",
        "vise_core_get_story_script_api_v1",
        "vise_core_get_timecycle_api_v1",
        "vise_core_get_ui_bridge",
        "vise_core_get_vehicle_durability_api_v1",
        "vise_core_get_weapon_tuning_api_v1",
        "vise_core_reload_plugin",
        "vise_core_set_input_capture",
        "vise_core_set_menu_open",
        "vise_text_chain_original",
        "vise_text_chain_swap",
        "vise_world_map_variant_v1",
    ];
    let vise_menu_exports: &[&str] = &[
        "vise_menu_dev_action",
        "vise_menu_dev_state",
        "vise_menu_get_ext_v1",
        "vise_menu_register_action",
        "vise_menu_register_submenu",
        "vise_menu_register_toggle",
        "vise_menu_set_toggle_state",
        "vise_menu_unregister_item",
        "vise_menu_unregister_submenu",
    ];
    let vise_vfs_exports: &[&str] = &[
        "vise_vfs_get_anim_catalog_v1",
        "vise_vfs_on_filesystem_ready_v1",
        "vise_vfs_query_startup_v1",
    ];
    let vise_textures_exports: &[&str] = &["vise_textures_plugin_init"];
    let vise_luau_exports: &[&str] = &["vise_luau_dev_status"];

    let shims_dir = out.join("win_compat_shims");
    std::fs::create_dir_all(&shims_dir).expect("create win_compat_shims dir");

    // Without an object lld-link makes the import library only, no DLL.
    let empty = shims_dir.join("empty.c");
    std::fs::write(&empty, "typedef int nothing;\n").expect("write empty.c");
    let objects = cc::Build::new().cargo_metadata(false).file(&empty).compile_intermediates();

    // ViceHook.dll also shows mods the title's thread storage.
    let slot = Path::new(env!("CARGO_MANIFEST_DIR")).join("port/title_tls_slot.c");
    let slot_objects = cc::Build::new().cargo_metadata(false).file(&slot).flag("/GS-").compile_intermediates();

    // vise_core.dll also has the functions VISE's hooks lead through, so that plugins know them as VISE's.
    let port = Path::new(env!("CARGO_MANIFEST_DIR")).join("port");
    let mut entry_objects = cc::Build::new().cargo_metadata(false).file(port.join("companion_entries.c")).flag("/GS-").compile_intermediates();
    for name in ["companion_entries.S", "companion_entries.c"] {
        println!("cargo::rerun-if-changed=port/{name}");
    }
    let assembled = shims_dir.join("companion_entries_asm.obj");
    let done = std::process::Command::new("clang-cl").args(["--target=x86_64-pc-windows-msvc", "/nologo", "/c"])
        .arg(port.join("companion_entries.S")).arg(format!("/Fo{}", assembled.display())).status();
    assert!(done.is_ok_and(|status| status.success()), "companion_entries.S");
    entry_objects.push(assembled);

    let build_shim = |filename: &str, symbols: &[&str]| {
        let def_path = shims_dir.join(format!("{filename}.def"));
        let out_dll = shims_dir.join(filename);
        let mut def = format!("LIBRARY \"{filename}\"\nEXPORTS\n");
        for sym in symbols {
            let ours = if *sym == "getHookVersion" { HOOK_VERSION } else { sym };
            def.push_str(&format!("    {sym}=vise.{ours}\n"));
        }
        std::fs::write(&def_path, def).unwrap_or_else(|e| panic!("{}: {e}", def_path.display()));
        let mut cmd = std::process::Command::new("lld-link");
        let own_code = filename == "ViceHook.dll";
        let (entry, objects) = match filename {
            "ViceHook.dll" => ("/ENTRY:entry", &slot_objects),
            "vise_core.dll" => ("/NOENTRY", &entry_objects),
            _ => ("/NOENTRY", &objects),
        };
        if own_code {
            cmd.args(["/NODEFAULTLIB", "kernel32.lib"]);
        }
        cmd.args(["/NOLOGO", "/DLL", entry, "/MACHINE:X64"])
            .arg(format!("/DEF:{}", def_path.display()))
            .arg(format!("/OUT:{}", out_dll.display()))
            .args(objects);
        let output = cmd
            .output()
            .unwrap_or_else(|e| panic!("failed to invoke linker for {filename}: {e}"));
        assert!(
            output.status.success() && out_dll.is_file(),
            "failed to link Windows compat shim {filename}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };

    let mut vh_refs: Vec<&str> = vh_exports.iter().map(String::as_str).collect();
    // Upstream Windows VISE's ViceHook.dll also exposes these compat-bridge symbols (and external
    // installers like Leonida Outfitters check for `vise_compat_vicehook_init`).
    vh_refs.extend([
        "vise_compat_vicehook_configure",
        "vise_compat_vicehook_get_stats",
        "vise_compat_vicehook_init",
        "vise_compat_vicehook_set_native_exists",
        "vise_compat_vicehook_shutdown",
    ]);
    build_shim("vise_core.dll", vise_core_exports);
    build_shim("ViceHook.dll", &vh_refs);
    build_shim("vise-menu.asi", vise_menu_exports);
    build_shim("vise-vfs.asi", vise_vfs_exports);
    build_shim("vise-textures.asi", vise_textures_exports);
    build_shim("vise-luau.asi", vise_luau_exports);
}

fn archive_path(dir: &Path, name: &str) -> PathBuf {
    if is_windows_target() {
        dir.join(format!("{name}.lib"))
    } else {
        dir.join(format!("lib{name}.a"))
    }
}

/// mod.toml's `version`, which the port reports as VISE's version.
fn mod_version(root: &Path) -> String {
    let manifest = root.join("mod.toml");
    let text = std::fs::read_to_string(&manifest).unwrap_or_else(|e| panic!("{}: {e}", manifest.display()));
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("version") else { continue };
        let Some(rest) = rest.trim_start().strip_prefix('=') else { continue };
        let rest = rest.trim();
        if let Some(value) = rest.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
            return value.to_owned();
        }
        if let Some(value) = rest.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
            return value.to_owned();
        }
    }
    panic!("{}: missing version", manifest.display());
}

fn cpp_string_literal(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let pengvin_mod_inc = root.join("../../crates/pengvin-mod/include");
    // VISE 1.2 / ABI 1.11 SDK headers that supersede the vise-bridge copy
    // (including the optional draw_game_backdrop callback);
    // searched before vise-bridge.
    let vise_sdk_090_inc = root.join("upstream/sdk/include");
    let vise_sdk_inc = root.join("../vise-bridge/sdk/include");
    let shvi_sdk_inc = root.join("../vise-bridge/sdk/compat");
    let core_inc = root.join("upstream/core/include");
    let core_src = root.join("upstream/core/src");
    let shvi_inc = root.join("upstream/compat/scripthookvi/include");
    let shvi_src = root.join("upstream/compat/scripthookvi/src");
    let luau_plugin_inc = root.join("upstream/plugins/luau/include");
    let luau_plugin_src = root.join("upstream/plugins/luau/src");
    let console_plugin_src = root.join("upstream/plugins/vise-console/src");
    let textures_plugin_src = root.join("upstream/plugins/vise-textures/src");
    let luau_root = root.join("third_party/luau");

    println!("cargo::rerun-if-changed=mod.toml");
    println!("cargo::rerun-if-changed=port");
    println!("cargo::rerun-if-changed=upstream");

    // 1. Luau 0.748 (Common, Ast, Bytecode, Compiler, VM)
    let mut luau_files = Vec::new();
    for sub in ["Common", "Ast", "Bytecode", "Compiler", "VM"] {
        let src_dir = luau_root.join(sub).join("src");
        if src_dir.is_dir() {
            luau_files.extend(collect_cpp(&src_dir, &[]));
        }
    }
    let mut luau_b = base_cpp("c++17");
    for sub in ["Common", "Ast", "Bytecode", "Compiler", "VM"] {
        luau_b.include(luau_root.join(sub).join("include"));
    }
    luau_b.include(luau_root.join("VM/src"));
    let luau_objs = luau_b.files(&luau_files).compile_intermediates();

    // 2. VISE offline core + shvi_bridge
    let mut core_files = collect_cpp(&core_src, &[
        "dx12_hook_discovery.cpp", "dx12_imgui_overlay.cpp", "dx12_overlay_host.cpp",
        "core_dll.cpp", "vtable_hook.cpp", "pause_input.cpp", "bink_skip.cpp",
        "qol_worker.cpp",
    ]);
    core_files.extend(collect_cpp(&shvi_src, &[]));
    core_files.push(root.join("upstream/compat/common/compat_overlay.cpp"));
    core_files.push(root.join("upstream/plugins/scarlett_image.cpp"));
    // What story_flow.cpp and save_blob.cpp need from Windows, from the PengVIn host.
    core_files.push(root.join("port/story_flow_platform.cpp"));
    core_files.push(root.join("port/save_blob_platform.cpp"));
    // The clothing natives (native_items/store/counter.cpp): hooks, Windows calls and wiring.
    for name in ["native_items_platform.cpp", "native_clothing_hooks.cpp", "native_clothing_win32.cpp"] {
        core_files.push(root.join("port").join(name));
    }
    let mut core_b = base_cpp("c++20");
    core_b
        .include(&core_inc)
        .include(&core_src)
        .include(&pengvin_mod_inc)
        .include(root.join("port"))
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&shvi_sdk_inc)
        .include(&shvi_inc)
        .include(root.join("upstream/compat/common"))
        .files(&core_files);
    let core_objs = core_b.compile_intermediates();

    // 3. vise-luau plugin (non-entry support files)
    let luau_support = collect_cpp(&luau_plugin_src, &["plugin.cpp"]);
    let mut lp_b = base_cpp("c++20");
    lp_b.include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&luau_plugin_inc)
        .include(&luau_plugin_src)
        .include(luau_root.join("Common/include"))
        .include(luau_root.join("Ast/include"))
        .include(luau_root.join("Compiler/include"))
        .include(luau_root.join("VM/include"))
        .files(&luau_support)
        .file(root.join("port/tree_watch.cpp"));
    let lp_support_objs = lp_b.compile_intermediates();

    // 4. vise-luau plugin.cpp with renamed entry points so child plugins never collide
    let mut lp_entry_b = base_cpp("c++20");
    lp_entry_b
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&luau_plugin_inc)
        .include(&luau_plugin_src)
        .include(luau_root.join("Common/include"))
        .include(luau_root.join("Ast/include"))
        .include(luau_root.join("Compiler/include"))
        .include(luau_root.join("VM/include"))
        .define("vise_plugin_init", "vise_luau_plugin_init")
        .define("vise_plugin_shutdown", "vise_luau_plugin_shutdown")
        .include(root.join("port"))
        .file(luau_plugin_src.join("plugin.cpp"));
    let lp_entry_objs = lp_entry_b.compile_intermediates();

    // 4b. built-in vise-console plugin (renamed entry points so child plugins never collide)
    let mut con_support_b = base_cpp("c++20");
    con_support_b
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&console_plugin_src)
        .file(console_plugin_src.join("console_engine.cpp"));
    let con_support_objs = con_support_b.compile_intermediates();

    let mut con_entry_b = base_cpp("c++20");
    con_entry_b
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&console_plugin_src)
        .define("vise_plugin_init", "vise_console_plugin_init")
        .define("vise_plugin_shutdown", "vise_console_plugin_shutdown")
        .file(console_plugin_src.join("plugin.cpp"));
    let con_entry_objs = con_entry_b.compile_intermediates();

    // 4c. built-in vise-textures plugin (renamed entry points so child plugins never collide). Its
    //     Windows calls go through port/textures_platform.cpp.
    let mut tex_support = collect_cpp(&textures_plugin_src, &["plugin_entry.cpp"]);
    tex_support.push(root.join("port/textures_platform.cpp"));
    let mut tex_support_b = base_cpp("c++20");
    tex_support_b
        .include(&pengvin_mod_inc)
        .include(root.join("port"))
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&textures_plugin_src)
        .files(&tex_support);
    let tex_support_objs = tex_support_b.compile_intermediates();

    let mut tex_entry_b = base_cpp("c++20");
    tex_entry_b
        .include(&pengvin_mod_inc)
        .include(root.join("port"))
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&textures_plugin_src)
        .define("vise_plugin_init", "vise_textures_plugin_init")
        .define("vise_plugin_shutdown", "vise_textures_plugin_shutdown")
        .file(textures_plugin_src.join("plugin_entry.cpp"));
    let tex_entry_objs = tex_entry_b.compile_intermediates();

    // 5. PengVIn bridge (port/pengvin_vise.cpp), with VISE's build profile inside it
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let profile_path = root.join("upstream/profiles/1.0.2.1.json");
    let profile = std::fs::read_to_string(&profile_path)
        .unwrap_or_else(|e| panic!("{}: {e}", profile_path.display()));
    assert!(!profile.contains(")VISEPROF\""), "the profile ends its own raw string");
    std::fs::write(
        out.join("vise_profile_1_0_2_1.hpp"),
        format!(
            "#pragma once\ninline constexpr char vise_profile_1_0_2_1[] = R\"VISEPROF({profile})VISEPROF\";\n"
        ),
    )
    .expect("write the profile header");
    let release_version = mod_version(&root);
    println!("cargo::rustc-env=VISE_MOD_VERSION={release_version}");
    let release_version_lit = cpp_string_literal(&release_version);
    std::fs::write(
        out.join("vise_build_info.hpp"),
        format!(
            "#pragma once\ninline constexpr char VISE_MOD_VERSION[] = {};\n",
            release_version_lit
        ),
    )
    .expect("write the build info header");

    // 6. VISE Menu (upstream plugins/vise-menu, Dear ImGui 1.91.6 as upstream pins it). The
    //    Windows renderers (overlay_dx12.cpp, overlay_d3d11.cpp and menu_overlay.cpp, which picks
    //    between them) are replaced by port/vise_menu_overlay_pengvin.cpp; the system calls go
    //    through port/vise_menu_platform.cpp. Entry points are renamed like vise-luau's.
    let imgui = root.join("third_party/imgui");
    let menu = root.join("upstream/plugins/vise-menu/src");
    let port = root.join("port");
    println!("cargo::rerun-if-changed=third_party/imgui");
    let imgui_objs = base_cpp("c++20")
        .include(&imgui)
        .files(["imgui.cpp", "imgui_draw.cpp", "imgui_tables.cpp", "imgui_widgets.cpp"]
            .map(|name| imgui.join(name)))
        .compile_intermediates();
    let mut menu_files = collect_cpp(&menu, &["overlay_dx12.cpp", "overlay_d3d11.cpp", "menu_overlay.cpp"]);
    menu_files.push(port.join("vise_menu_platform.cpp"));
    menu_files.push(port.join("vise_menu_overlay_pengvin.cpp"));
    menu_files.push(port.join("vise_menu_cjk_glyphs.cpp"));
    let menu_objs = base_cpp("c++20")
        .include(&menu)
        .include(&port)
        .include(&imgui)
        .include(&pengvin_mod_inc)
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .define("NOMINMAX", None)
        .define("VISE_RELEASE_VERSION", release_version_lit.as_str())
        .define("vise_plugin_init", "vise_menu_plugin_init")
        .define("vise_plugin_shutdown", "vise_menu_plugin_shutdown")
        // libvise.so exports vise_menu_get_ext_v1 from Rust (src/lib.rs), which calls this.
        .define("vise_menu_get_ext_v1", "vise_menu_get_ext_v1_impl")
        .files(&menu_files)
        .compile_intermediates();

    // 7. vise-vfs (upstream plugins/vise-vfs): fiDevice loose-file overrides and RawStreamer
    //    stream files. The memory, region and patch calls go through port/vfs_platform.cpp;
    //    native_probe_1021.cpp is the Windows-only private-mount probe and is not built. Entry
    //    points are renamed like vise-luau's.
    let vfs = root.join("upstream/plugins/vise-vfs");
    let vfs_src = vfs.join("src");
    let vfs_objs = base_cpp("c++20")
        .include(&vfs_src)
        .include(vfs.join("include"))
        .include(&port)
        .include(&pengvin_mod_inc)
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .define("vise_plugin_init", "vise_vfs_plugin_init")
        .define("vise_plugin_shutdown", "vise_vfs_plugin_shutdown")
        // libvise.so exports vise_vfs_get_anim_catalog_v1 from Rust (src/lib.rs), which calls this.
        .define("vise_vfs_get_anim_catalog_v1", "vise_vfs_get_anim_catalog_v1_impl")
        .files([
            vfs_src.join("plugin_entry.cpp"),
            vfs_src.join("fidevice_hook.cpp"),
            vfs_src.join("stream_hook.cpp"),
            port.join("vfs_platform.cpp"),
            // Other mods' host VFS overrides in the animation catalog (src/lib.rs exports the merge).
            port.join("vfs_host_anim_catalog.cpp"),
        ])
        .compile_intermediates();

    // 8. DevBridge's PengVIn side, also linked into tests/dev_bridge.rs with upstream's server.
    let dev_bridge_objs = base_cpp("c++20")
        .include(&pengvin_mod_inc)
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&port)
        .file(port.join("dev_bridge_platform.cpp"))
        .compile_intermediates();
    let core_obj = |stem: &str| {
        core_objs
            .iter()
            .find(|o| o.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.ends_with(stem)))
            .unwrap_or_else(|| panic!("no {stem} object"))
            .clone()
    };
    // 8b. Upstream's WeaponRegisterBridge (core_dll.cpp) with its services passed in, also linked
    //     into tests/weapon_register.rs against a fake title image.
    let weapon_bridge_objs = base_cpp("c++20")
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&port)
        .file(port.join("weapon_register_bridge.cpp"))
        .compile_intermediates();

    // tests/phone_social.rs: the phone page keys and comms hooks of port/phone_social_platform.hpp
    // against a fake host and game UI api (header only: no core object is linked).
    println!("cargo::rerun-if-changed=tests/phone_social_host.cpp");
    base_cpp("c++20")
        .include(&pengvin_mod_inc)
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&port)
        .file(root.join("tests/phone_social_host.cpp"))
        .compile("vise_phone_social_test");

    let mut stage8_test_archives = vec![archive_path(&out, "vise_phone_social_test")];
    if !is_windows_target() {
        base_cpp("c++20")
            .include(&pengvin_mod_inc)
            .include(&core_inc)
            .include(&vise_sdk_090_inc)
            .include(&vise_sdk_inc)
            .include(&port)
            .file(root.join("tests/dev_bridge_host.cpp"))
            .objects(&dev_bridge_objs)
            .object(core_obj("-dev_bridge"))
            .object(core_obj("-log_history"))
            .object(core_obj("-social_feed"))
            .compile("vise_dev_bridge_test");
        // The clothing natives' hook links and Windows calls, for tests/native_clothing.rs, and the
        // title's own code under the port's byte checks (port/title_code.hpp, port/story_flow_code.hpp).
        println!("cargo::rerun-if-changed=tests/native_clothing_host.cpp");
        base_cpp("c++20")
            .include(&pengvin_mod_inc)
            .include(&port)
            .include(&core_src)
            .include(&core_inc)
            .file(root.join("tests/native_clothing_host.cpp"))
            .object(core_obj("-native_clothing_hooks"))
            .object(core_obj("-native_clothing_win32"))
            .object(core_obj("-code_locator"))
            .object(core_obj("-pattern_scanner"))
            .compile("vise_native_clothing_test");
        base_cpp("c++20")
            .include(&core_inc)
            .include(&vise_sdk_090_inc)
            .include(&vise_sdk_inc)
            .include(&port)
            .file(root.join("tests/weapon_register_host.cpp"))
            .objects(&weapon_bridge_objs)
            .object(core_obj("-weapon_register"))
            .object(core_obj("-fault_guard"))
            .compile("vise_weapon_register_test");
        // tests/vfs_call_hook.rs: vise-vfs's one-call hook (port/vfs_platform.cpp, built into the test file).
        println!("cargo::rerun-if-changed=tests/vfs_call_hook_host.cpp");
        base_cpp("c++20")
            .include(&vfs_src)
            .include(&port)
            .include(&pengvin_mod_inc)
            .include(&core_inc)
            .include(&vise_sdk_090_inc)
            .include(&vise_sdk_inc)
            .file(root.join("tests/vfs_call_hook_host.cpp"))
            .compile("vise_vfs_call_hook_test");
        // tests/textures_reload.rs and tests/textures_swap.rs: built-in vise-textures (4c's sources) on the tests' own
        // host. In its own folder: cc names an object after its source, and these must not replace 4c's. Its
        // fault guard is the one in the weapon test's archive.
        println!("cargo::rerun-if-changed=tests/textures_reload_host.cpp");
        let textures_test_out = out.join("textures_reload_test");
        base_cpp("c++20")
            .out_dir(&textures_test_out)
            .include(&pengvin_mod_inc)
            .include(&port)
            .include(&core_inc)
            .include(&vise_sdk_090_inc)
            .include(&vise_sdk_inc)
            .include(&textures_plugin_src)
            .define("pengvin_vise_host", "vise_textures_test_host")
            .define("vise_plugin_init", "vise_textures_plugin_init")
            .define("vise_plugin_shutdown", "vise_textures_plugin_shutdown")
            .files(&tex_support)
            .file(textures_plugin_src.join("plugin_entry.cpp"))
            .file(root.join("tests/textures_reload_host.cpp"))
            .compile("vise_textures_reload_test");
        stage8_test_archives.extend([
            archive_path(&textures_test_out, "vise_textures_reload_test"),
            archive_path(&out, "vise_dev_bridge_test"),
            archive_path(&out, "vise_native_clothing_test"),
            archive_path(&out, "vise_weapon_register_test"),
            archive_path(&out, "vise_vfs_call_hook_test"),
        ]);
    }
    emit_test_archives(&stage8_test_archives);

    // 8b. Off-game C++ unit tests run by cargo test: the port's spawn task tokens (tests/script_tasks.rs on
    //     port/script_tasks.hpp) and upstream's portable vise-menu tests (tests/menu_unit.rs; upstream CMake
    //     targets vise_menu_dev_action_queue_tests and vise_menu_portable_unit_tests), their main() renamed.
    println!("cargo::rerun-if-changed=tests/qol_tests.cpp");
    println!("cargo::rerun-if-changed=tests/hud_replay_tests.cpp");
    println!("cargo::rerun-if-changed=tests/story_observer_tests.cpp");
    println!("cargo::rerun-if-changed=tests/tree_watch_tests.cpp");
    println!("cargo::rerun-if-changed=tests/script_stand_in_tests.cpp");
    println!("cargo::rerun-if-changed=tests/pause_hold_tests.cpp");
    println!("cargo::rerun-if-changed=tests/plugin_folder_tests.cpp");
    println!("cargo::rerun-if-changed=tests/stream_needs_host.cpp");
    println!("cargo::rerun-if-changed=tests/stock_document_host.cpp");
    println!("cargo::rerun-if-changed=tests/table_merge_host.cpp");
    println!("cargo::rerun-if-changed=tests/rpf9_host.cpp");
    println!("cargo::rerun-if-changed=tests/vehicle_parts_tests.cpp");
    println!("cargo::rerun-if-changed=tests/menu_pad_nav_tests.cpp");
    println!("cargo::rerun-if-changed=tests/menu_starter_script_tests.cpp");
    let menu_test_objs = base_cpp("c++20")
        .include(&menu)
        .include(&port)
        .include(root.join("upstream/sdk/include"))
        .include(root.join("upstream/core/include"))
        .define("VISE_RELEASE_VERSION", release_version_lit.as_str())
        .files([
            root.join("tests/menu_dev_action_queue_host.cpp"),
            root.join("tests/menu_portable_unit_host.cpp"),
            root.join("tests/menu_pad_nav_tests.cpp"),
            root.join("tests/menu_starter_script_tests.cpp"),
        ])
        .compile_intermediates();
    base_cpp("c++20")
        .include(&vfs_src)
        .include(&pengvin_mod_inc)
        .include(&core_inc)
        .include(&port)
        .include(root.join("upstream/compat/vicehook/src"))
        .file(root.join("tests/script_tasks_tests.cpp"))
        // tests/qol.rs: the QoL worker's decisions (port/qol_logic.hpp).
        .file(root.join("tests/qol_tests.cpp"))
        // tests/hud_replay.rs: which HUD sprites are drawn again (port/hud_replay.hpp).
        .file(root.join("tests/hud_replay_tests.cpp"))
        // tests/story_observer.rs: per-frame deduplication of Story Flow script-observer probes.
        .file(root.join("tests/story_observer_tests.cpp"))
        // tests/tree_watch.rs: when the scripts folder is looked through again (port/tree_watch.cpp).
        .file(root.join("tests/tree_watch_tests.cpp"))
        .file(root.join("port/tree_watch.cpp"))
        // tests/script_stand_in.rs: which script of the title the work runs in.
        .file(root.join("tests/script_stand_in_tests.cpp"))
        // tests/pause_hold.rs: scripts and plugins wait while the game is paused.
        .file(root.join("tests/pause_hold_tests.cpp"))
        // tests/plugin_folder.rs: which plugins load from the folders of mods and the player.
        .file(root.join("tests/plugin_folder_tests.cpp"))
        // tests/stream_needs.rs: vise-vfs `.needs` lists.
        .file(root.join("tests/stream_needs_host.cpp"))
        // tests/stock_document.rs: game files vise-vfs reads to patch them.
        .file(root.join("tests/stock_document_host.cpp"))
        // tests/table_merge.rs: packages' rows of the shared vehicle tables, and the archive reader.
        .file(root.join("tests/table_merge_host.cpp"))
        .file(root.join("tests/rpf9_host.cpp"))
        // tests/vehicle_parts.rs: ViceHook vehicle_parts_snapshot bounds and null size query.
        .file(root.join("tests/vehicle_parts_tests.cpp"))
        .objects(&menu_test_objs)
        .compile("vise_cpp_unit_tests");
    emit_test_archives(&[archive_path(&out, "vise_cpp_unit_tests")]);

    // 8c. tests/update_reminder.rs: port/update_reminder_platform.cpp (core_dll.cpp's release check and
    //     watermark) against a fake host http table and draw API.
    println!("cargo::rerun-if-changed=tests/update_reminder_tests.cpp");
    base_cpp("c++20")
        .include(&core_inc)
        .include(&pengvin_mod_inc)
        .include(&vise_sdk_inc)
        .include(&port)
        .file(root.join("tests/update_reminder_tests.cpp"))
        .file(root.join("port/update_reminder_platform.cpp"))
        .compile("vise_update_reminder_test");
    // 8d. tests/map_sprite_lookup.rs: verifies game_ui_map_sprite_lookup forwards stock keys using
    //     VISE_GAME_CALL (ms_abi), including while map_sprite_swap entries are live.
    println!("cargo::rerun-if-changed=tests/map_sprite_lookup_host.cpp");
    base_cpp("c++20")
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&port)
        .file(root.join("tests/map_sprite_lookup_host.cpp"))
        .object(core_obj("-game_ui"))
        .object(core_obj("-game_files"))
        .object(core_obj("-inline_hook"))
        .object(core_obj("-kit_atlas"))
        .object(core_obj("-map_rows"))
        .object(core_obj("-map_shapes"))
        .object(core_obj("-native_registry"))
        .object(core_obj("-soft_raster"))
        .object(core_obj("-sprite_budget"))
        .object(core_obj("-save_blob"))
        .object(core_obj("-save_blob_platform"))
        .object(core_obj("-swf_raster"))
        .object(core_obj("-unicode_glyph_atlas"))
        .object(core_obj("-fault_guard"))
        .compile("vise_map_sprite_lookup_test");
    // 8e. tests/phone_folder.rs: scripts/vise_phone_folder.luau in the Luau VM against a fake phone.
    println!("cargo::rerun-if-changed=tests/phone_folder_host.cpp");
    base_cpp("c++20")
        .include(luau_root.join("Common/include"))
        .include(luau_root.join("Compiler/include"))
        .include(luau_root.join("VM/include"))
        .file(root.join("tests/phone_folder_host.cpp"))
        .objects(&luau_objs)
        .compile("vise_phone_folder_test");
    // 8g. tests/modshop_odr.rs: verifies ModShopRegistry layout matches between core_objs and
    //     external translation units (guards against PENGVIN_NATIVE ODR heap overflow).
    println!("cargo::rerun-if-changed=tests/modshop_odr_host.cpp");
    base_cpp("c++20")
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&port)
        .file(root.join("tests/modshop_odr_host.cpp"))
        .object(core_obj("-modshop_tables"))
        .object(core_obj("-text_labels"))
        .object(core_obj("-fault_guard"))
        .object(core_obj("-code_locator"))
        .object(core_obj("-pattern_scanner"))
        .compile("vise_modshop_odr_test");
    // 8f & 8h. Linux-only signal fault-guard and TEB swap tests.
    let mut extra_test_archives = vec![
        archive_path(&out, "vise_modshop_odr_test"),
        archive_path(&out, "vise_update_reminder_test"),
        archive_path(&out, "vise_map_sprite_lookup_test"),
        archive_path(&out, "vise_phone_folder_test"),
    ];
    if !is_windows_target() {
        println!("cargo::rerun-if-changed=tests/fault_guard_host.cpp");
        base_cpp("c++20")
            .include(&core_inc)
            .include(&vise_sdk_090_inc)
            .include(&vise_sdk_inc)
            .include(&pengvin_mod_inc)
            .include(&port)
            .file(root.join("tests/fault_guard_host.cpp"))
            .file(root.join("port/host_faults.cpp"))
            .compile("vise_fault_guard_test");
        extra_test_archives.push(archive_path(&out, "vise_fault_guard_test"));

        println!("cargo::rerun-if-changed=tests/fiber_scheduler_teb_host.cpp");
        base_cpp("c++20")
            .include(&core_inc)
            .include(&vise_sdk_090_inc)
            .include(&vise_sdk_inc)
            .file(root.join("tests/fiber_scheduler_teb_host.cpp"))
            .object(core_obj("-fiber_scheduler"))
            .compile("vise_fiber_scheduler_teb_test");
        extra_test_archives.push(archive_path(&out, "vise_fiber_scheduler_teb_test"));
    }
    emit_test_archives(&extra_test_archives);

    // 9. ViceHook compatibility bridge (upstream compat/vicehook), built into libvise.so. Its
    //    exports stay hidden: ViceHook plugins reach them through the table the port hands their
    //    shim (port/vicehook_host_platform.cpp, ../vise-bridge/sdk/compat/vicehook). The Win32-only
    //    sources (vicehook_keys.cpp, vicehook_pad.cpp, vh_audio.cpp, vicehook_raster.cpp) are
    //    replaced by port/vicehook_*_platform.cpp. VISE_VH_REVISION as upstream's CMake makes it.
    let vicehook = root.join("upstream/compat/vicehook");
    let vh_revision = "wingvin";
    let vh_api_def = if is_windows_target() {
        "extern \"C\" __declspec(dllexport)"
    } else {
        "extern \"C\" __attribute__((visibility(\"hidden\")))"
    };
    let vicehook_objs = base_cpp("c++20")
        .include(vicehook.join("src"))
        .include(vicehook.join("include"))
        .include(&port)
        .include(&pengvin_mod_inc)
        .include(&core_inc)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&shvi_sdk_inc)
        .include(root.join("upstream/compat/common"))
        .include(&menu)
        .define("VH_API", vh_api_def)
        .define("VISE_VH_REVISION", format!("\"{vh_revision}\"").as_str())
        .files(
            ["vicehook_dll.cpp", "vicehook_flow.cpp", "vh_pixel_textures.cpp", "vh_anim_scene.cpp", "vh_catalog.cpp"]
                .map(|name| vicehook.join("src").join(name)),
        )
        .files(
            [
                "vicehook_platform.cpp",
                "vicehook_audio_platform.cpp",
                "vicehook_raster_platform.cpp",
                "vicehook_host_platform.cpp",
            ]
            .map(|name| port.join(name)),
        )
        .compile_intermediates();

    let mut port_b = base_cpp("c++20");
    port_b
        .include(&out)
        .include(&pengvin_mod_inc)
        .include(&core_inc)
        .include(&core_src)
        .include(&vise_sdk_090_inc)
        .include(&vise_sdk_inc)
        .include(&shvi_sdk_inc)
        .include(&shvi_inc)
        .include(vicehook.join("include"))
        .include(root.join("upstream/compat/common"))
        .include(&luau_plugin_inc)
        .include(&luau_plugin_src)
        .include(&menu)
        .include(&port)
        .include(&imgui)
        .file(root.join("port/pengvin_vise.cpp"))
        .file(root.join("port/core_platform.cpp"))
        .file(root.join("port/host_faults.cpp"))
        .file(root.join("port/weapon_register_platform.cpp"))
        .file(root.join("port/phone_social_platform.cpp"))
        .file(root.join("port/unicode_rasterizer_platform.cpp"))
        .file(root.join("port/update_reminder_platform.cpp"))
        .file(root.join("port/qol_platform.cpp"))
        .objects(dev_bridge_objs)
        .objects(weapon_bridge_objs)
        .objects(imgui_objs)
        .objects(menu_objs)
        .objects(vfs_objs)
        .objects(vicehook_objs)
        .objects(luau_objs)
        .objects(core_objs)
        .objects(lp_support_objs)
        .objects(lp_entry_objs)
        .objects(con_support_objs)
        .objects(con_entry_objs)
        .objects(tex_support_objs)
        .objects(tex_entry_objs)
        .compile("vise_native_cpp");

    let archive = archive_path(&out, "vise_native_cpp");
    if is_windows_target() {
        build_windows_compat_shims(&out, &shvi_sdk_inc);
        println!("cargo::rustc-cdylib-link-arg=/WHOLEARCHIVE:{}", archive.display());
        for lib in ["ws2_32.lib", "user32.lib", "advapi32.lib", "psapi.lib", "gdi32.lib"] {
            println!("cargo::rustc-cdylib-link-arg={lib}");
        }
    } else {
        for arg in [
            "-Wl,--whole-archive".to_owned(),
            archive.display().to_string(),
            "-Wl,--no-whole-archive".to_owned(),
            "-lstdc++".to_owned(),
            "-lm".to_owned(),
            "-ldl".to_owned(),
            "-lpthread".to_owned(),
            "-Wl,-z,defs".to_owned(),
        ] {
            println!("cargo::rustc-cdylib-link-arg={arg}");
        }
    }
}
