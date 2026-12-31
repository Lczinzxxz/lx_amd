fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    for source in [
        "classic", "../../crates/pengvin-mod/include/pengvin_mod.h", "../vise/port/script_tasks.hpp",
        "../vise/upstream/core/include/vise/script_task_tokens.hpp",
        "../vise/upstream/core/include/vise/script_memory_cache.hpp",
    ] {
        println!("cargo:rerun-if-changed={source}");
    }

    cc::Build::new()
        .cpp(true)
        .static_crt(true)
        .std("c++20")
        .flag_if_supported("/utf-8")
        .flag_if_supported("/clang:-mcx16")
        .define("NOMINMAX", None)
        .define("LX_MENU_PENGVIN", None)
        .define("LX_MENU_CARGO", None)
        .include("classic/sdk/include")
        .include("classic/lif/sdk")
        .include("../../crates/pengvin-mod/include")
        .include("../vise/port")
        .include("../vise/upstream/core/include")
        .file("classic/lif/src/menu.cpp")
        .file("classic/lif/lx_vh_shim.cpp")
        .file("classic/lif/lx_pengvin.cpp")
        .compile("lx_menu_native");

    for library in ["kernel32", "user32", "gdi32", "advapi32", "shell32", "ole32", "windowscodecs"] {
        println!("cargo:rustc-link-lib={library}");
    }
}
