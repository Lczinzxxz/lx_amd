// SPDX-License-Identifier: GPL-3.0-or-later
fn main() {
    for path in ["backend", "include", "shared", "spotify.png"] {
        println!("cargo:rerun-if-changed={path}");
    }
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        return windows();
    }
    let mut build = cc::Build::new();
    build.cpp(true).std("c++20").pic(true)
        .include("backend").include("include").include("shared")
        .flag("-fvisibility=hidden").flag("-pthread")
        .warnings_into_errors(true);
    // Emit native dependencies after the static backend so link order also works
    // with toolchains that drop unused dynamic libraries.
    let libraries: Vec<_> = ["dbus-1", "libpipewire-0.3", "libcurl", "libcrypto"]
        .into_iter().map(|name| {
            let library = pkg_config::Config::new().cargo_metadata(false)
                .probe(name).unwrap_or_else(|e| panic!("Spotify Radio needs {name}: {e}"));
            for path in library.include_paths {
                build.include(path);
            }
            name
        }).collect();
    for source in ["mpris", "pipewire_audio", "runtime", "personal", "artwork", "artwork_cache"] {
        build.file(format!("backend/{source}.cpp"));
    }
    build.compile("radio_backend");
    for name in libraries {
        pkg_config::probe_library(name).expect("native dependency already checked");
    }
}

/// Windows' own media controls and sound capture in the place of MPRIS, PipeWire and curl.
fn windows() {
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++20")
        .include("backend")
        .include("include")
        .include("shared")
        .flag("/EHsc")
        .flag("-Wno-ignored-attributes");
    for source in ["windows/media", "windows/audio", "windows/artwork", "runtime", "personal"] {
        build.file(format!("backend/{source}.cpp"));
    }
    build.compile("radio_backend");
    for name in ["mmdevapi", "runtimeobject", "ole32", "shcore", "user32"] {
        println!("cargo:rustc-link-lib={name}");
    }
}
