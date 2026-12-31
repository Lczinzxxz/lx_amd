//! What a native mod's library is called on this system, and, on Windows, what a `.dll` is: a mod with an entry point of
//! ours, a plugin of VISE's, a loader of its own, or anything else ([`starts_itself`]), which is loaded and starts itself,
//! as other loaders' mods folders do. That is read from the file; nothing is loaded.

/// The extension of a native mod library.
pub const EXT: &str = if cfg!(windows) { "dll" } else { "so" };
/// [`EXT`] with its dot.
pub const SUFFIX: &str = if cfg!(windows) { ".dll" } else { ".so" };
/// The suffix of a loose library that is switched off.
pub const DISABLED_SUFFIX: &str = if cfg!(windows) { ".dll.disabled" } else { ".so.disabled" };

/// `name` as this system builds it: catalogs and manifests are written for Linux and name `.so`.
pub fn platform_name(name: &str) -> String {
    match name.strip_suffix(".so") {
        Some(stem) if cfg!(windows) => format!("{stem}.dll"),
        _ => name.to_owned(),
    }
}

/// The entry points the loader knows.
#[cfg(windows)]
const ENTRIES: [&str; 4] = ["pengvin_mod_entry", "pengvin_mod_v2", "pengvin_mod_v1", "villain_wear_addon_v1"];

/// The names the x86-64 DLL at `path` exports; `None` when it is not one.
#[cfg(windows)]
pub fn exports(path: &std::path::Path) -> Option<Vec<String>> {
    names(path).map(|(exports, _)| exports)
}

/// The names the DLL at `path` exports, and the libraries it needs, in small letters.
#[cfg(windows)]
fn names(path: &std::path::Path) -> Option<(Vec<String>, std::collections::BTreeSet<String>)> {
    use object::read::pe::PeFile64;
    use object::{Architecture, Object, ReadCache};

    const MOST_BYTES: u64 = 256 << 20;
    let file = std::fs::File::open(path).ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() || info.len() > MOST_BYTES {
        return None;
    }
    let bytes = ReadCache::new(file);
    let pe = PeFile64::parse(&bytes).ok()?;
    if pe.architecture() != Architecture::X86_64 {
        return None;
    }
    let exports = pe.exports().ok()?.flatten()
        .filter_map(|e| match e.name() {
            object::read::NameOrOrdinal::Name(name) => Some(String::from_utf8_lossy(name).into_owned()),
            _ => None,
        }).collect();
    let needs = pe.imports().ok()?.flatten()
        .map(|i| String::from_utf8_lossy(i.library()).to_ascii_lowercase()).collect();
    Some((exports, needs))
}

/// The entry points other loaders call: their mods are theirs.
#[cfg(windows)]
const OTHERS: [&str; 5] = ["pengvin_mod_load_v1", "shvi_plugin_load", "vicehook_init", "vh_plugin_init", "vise_plugin_init"];

/// Whether a library of this name is a loader itself or stands in for one of Windows' to load others: VISE is our loader.
#[cfg(windows)]
pub fn is_loader(path: &std::path::Path) -> bool {
    const NAMES: [&str; 17] = [
        "vicehook", "vise", "vise_core", "scripthookvi", "version", "winmm", "dinput8", "dsound", "winhttp", "wininet",
        "dxgi", "d3d11", "d3d12", "xinput1_3", "xinput1_4", "xinput9_1_0", "opengl32",
    ];
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
        let name = name.to_ascii_lowercase();
        let name = name.strip_suffix(".disabled").unwrap_or(&name);
        NAMES.contains(&name.strip_suffix(".dll").unwrap_or(name))
    })
}

/// Whether the DLL at `path` is loaded for its `DllMain` alone, as other loaders take what is in a mods folder.
#[cfg(windows)]
pub fn starts_itself(path: &std::path::Path) -> bool {
    !is_loader(path) && names(path).is_some_and(|(exports, needs)| alone(&exports, needs.iter().map(String::as_str)))
}

/// [`starts_itself`] of a library that exports and imports these.
#[cfg(windows)]
pub fn alone<'a>(exports: &[String], needs: impl Iterator<Item = &'a str>) -> bool {
    let needs: Vec<&str> = needs.collect();
    !exports.iter().any(|name| OTHERS.contains(&name.as_str()) || ENTRIES.contains(&name.as_str()))
        && !["vicehook.dll", "vise_core.dll", "vise.dll", "scripthookvi.dll"].iter().any(|loader| needs.contains(loader))
}

/// Whether the file at `path` has an entry point of ours: on Linux its name says so.
pub fn has_entry(path: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        exports(path).is_some_and(|names| names.iter().any(|name| ENTRIES.contains(&name.as_str())))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}

/// Whether the library at `path`, in a folder of the mods folder, is that folder's mod without a `mod.toml`: other loaders
/// look for none there, and what offers something to others is a part of a mod.
pub fn is_folders_mod(path: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        has_entry(path) || starts_itself(path) && exports(path)
            .is_some_and(|names| names.iter().all(|name| matches!(name.as_str(), "DllMain" | "_DllMainCRTStartup")))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}

/// Whether the file at `path` can be a mod: one with an entry point of ours, or, on Windows, one that starts itself.
pub fn is_mod(path: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        has_entry(path) || starts_itself(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_library_is_loaded_unless_another_loader_takes_it() {
        let names = |all: &[&str]| all.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
        assert!(alone(&names(&["wsArchivesServing"]), ["dxgi.dll"].into_iter()));
        assert!(alone(&[], ["kernel32.dll"].into_iter()));
        assert!(!alone(&[], ["vicehook.dll"].into_iter()), "VISE loads it");
        assert!(!alone(&names(&["shvi_plugin_load"]), [].into_iter()));
        assert!(!alone(&names(&["pengvin_mod_entry"]), [].into_iter()), "our own kind");
        assert!(is_loader("mods/Version.dll".as_ref()) && is_loader("ViceHook.dll".as_ref()));
        assert!(!is_loader("drivehud.dll".as_ref()));
    }
}
