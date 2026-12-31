//! Drag-and-drop and file-picker mod installer for the launcher's Mods page.
//!
//! Handles native WingVIn `.dll`/`.so` mods, Windows VISE / ScriptHookVI / ViceHook `.asi`
//! plugins, VISE `.luau` scripts, and `.zip` archives (packaged WingVIn mods with `mod.toml`,
//! VISE `.asi` plugin releases like the ViceGarage suite, VISE packages/scripts, and
//! installer-backed archive+ASI mods like Leonida Outfitters). Never loads any binary into the GUI.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use pengvin_gui::locale::en;
use pengvin_runtime::mods::{self, packages::Manifest};
use tempfile::NamedTempFile;

const MAX_ARCHIVE_SIZE: u64 = 512 << 20;
const MAX_SCRIPT_SIZE: u64 = 16 << 20;
const MAX_ZIP_ENTRIES: usize = 16_384;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Built-in VISE compat marker filenames staged in `.pengvin/data/vise/plugins/` by `vise.dll`.
const BUILTIN_VISE_SHIMS: [&str; 5] = [
    "vise-vfs.asi",
    "vise-textures.asi",
    "vise-menu.asi",
    "vise-luau.asi",
    "vise-console.asi",
];

/// Non-asset documentation/license folders in release zips that should not clutter `plugins/`.
const DOC_DIRS: [&str; 4] = ["licenses", "license", "docs", "images"];

/// Files in installer-backed archive mods that hook Win32 `NtCreateFile` on external runners and
/// are superseded by WingVIn's built-in `file_overlay`.
const SUPERSEDED_ARCHIVE_HOOKS: [&str; 1] = ["wardrobestudioarchives.dll"];

/// Result of importing one mod file or archive.
#[derive(Debug, Clone)]
pub(super) struct ImportOutcome {
    /// Relative row key in the Mods list to select after refreshing, if any.
    pub select: Option<String>,
    /// Short status message for the launcher banner.
    pub message: String,
}

/// Whether `path` has a file extension that drag-and-drop on the launcher window accepts.
pub(super) fn supports_drop(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    ext.eq_ignore_ascii_case("zip")
        || ext.eq_ignore_ascii_case("luau")
        || ext.eq_ignore_ascii_case(mods::library_name::EXT)
        || (cfg!(windows) && ext.eq_ignore_ascii_case("asi"))
}

pub(super) fn is_builtin_vise_shim(name: &str) -> bool {
    BUILTIN_VISE_SHIMS.iter().any(|shim| name.eq_ignore_ascii_case(shim))
}

/// Finds a README stored under `<data>/docs/<plugin_stem>/` for a VISE `.asi` plugin.
pub(super) fn vise_plugin_readme(data: &Path, stem: &str) -> Option<PathBuf> {
    let docs_root = data.join("docs");
    if !docs_root.is_dir() {
        return None;
    }
    let wanted = [sanitize_id(stem), stem.to_ascii_lowercase()];
    for folder in wanted {
        let dir = docs_root.join(&folder);
        if !dir.is_dir() {
            continue;
        }
        for candidate in ["README.md", "readme.md", "README.txt", "readme.txt"] {
            let p = dir.join(candidate);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Imports a single `.dll`/`.so`, `.asi`, `.luau`, or `.zip` file into `root`.
pub(super) fn import(root: &Path, source: &Path) -> Result<ImportOutcome> {
    let name = source.file_name().and_then(|v| v.to_str()).context(en("Invalid mod name."))?;
    ensure!(
        !name.starts_with('.') && !name.chars().any(char::is_control),
        en("Choose a visible mod file.")
    );
    let ext = source
        .extension()
        .and_then(|v| v.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if ext == mods::library_name::EXT {
        let disabled = super::library::import_native(root, source)?;
        let select = disabled.strip_prefix(root).ok().and_then(Path::to_str).map(str::to_owned);
        return Ok(ImportOutcome { select, message: added(&[disabled]) });
    }
    if cfg!(windows) && ext == "asi" {
        return import_loose_asi(root, source);
    }
    if ext == "luau" {
        return import_loose_luau(root, source);
    }
    if ext == "zip" {
        return import_zip(root, source);
    }
    if cfg!(windows) {
        bail!("Choose a .zip archive, VISE/ViceHook .asi plugin, WingVIn .dll mod, or .luau script.");
    }
    bail!(en("Choose a native Linux .so mod, .zip archive, or .luau script."));
}

pub(super) fn vise_data_dir(root: &Path) -> PathBuf {
    root.join(".pengvin").join("data").join("vise")
}

fn relative_key(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root).ok().and_then(Path::to_str).map(str::to_owned)
}

fn vise_row_key(root: &Path) -> Option<String> {
    let built_in_lib = root.join("vise").join(if cfg!(windows) { "vise.dll" } else { "libvise.so" });
    if built_in_lib.is_file() {
        relative_key(root, &built_in_lib)
    } else {
        Some("/vise".to_owned())
    }
}

/// Whoever adds a mod for VISE wants it to run: VISE is switched on with it.
fn vise_enable_hint(root: &Path) -> &'static str {
    if mods::switched_on(root, "vise") {
        ""
    } else if mods::save_enabled_override(root, "vise", true).is_ok() {
        " VISE is now switched on."
    } else {
        " Enable VISE in the Mods list to load it."
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(windows)]
pub(super) enum AsiKind {
    Vise,
    Shvi,
    ViceHook,
}

/// Inspects a 64-bit PE `.asi` plugin WITHOUT loading it. Accepts VISE plugins (`vise_plugin_init`
/// or `vise_plugin_start_early`), ScriptHookVI plugins (`shvi_plugin_load`), or ViceHook plugins
/// (importing `ViceHook.dll`).
#[cfg(windows)]
pub(super) fn inspect_asi_pe(path: &Path) -> Result<AsiKind> {
    use object::read::{ReadCache, pe::PeFile64};
    use object::{Architecture, Object};

    let meta = fs::symlink_metadata(path)?;
    ensure!(!meta.file_type().is_symlink() && meta.is_file(), "Choose a regular .asi file.");
    ensure!(meta.len() <= (256 << 20), "Plugin file exceeds 256 MiB.");
    let file = File::open(path)?;
    let cache = ReadCache::new(file);
    let pe = PeFile64::parse(&cache).context("Expected a 64-bit Windows .asi plugin.")?;
    ensure!(pe.architecture() == Architecture::X86_64, "Expected a 64-bit x86-64 .asi plugin.");

    if let Ok(exports) = pe.exports() {
        for export in exports.flatten() {
            if let object::read::NameOrOrdinal::Name(raw) = export.name() {
                let name = String::from_utf8_lossy(raw);
                if name == "vise_plugin_init" || name == "vise_plugin_start_early" {
                    return Ok(AsiKind::Vise);
                }
                if name == "shvi_plugin_load" {
                    return Ok(AsiKind::Shvi);
                }
            }
        }
    }
    if let Ok(imports) = pe.imports() {
        for imp in imports.flatten() {
            if imp.library().eq_ignore_ascii_case(b"vicehook.dll") {
                return Ok(AsiKind::ViceHook);
            }
        }
    }
    bail!(
        "{} is not a recognized VISE, ScriptHookVI, or ViceHook .asi plugin.",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("File")
    );
}

#[cfg(not(windows))]
fn inspect_asi_pe(_path: &Path) -> Result<()> {
    bail!("Windows .asi plugins are only supported on Windows.")
}

/// Verifies a companion helper DLL (like `UiKit.dll`) is a valid 64-bit PE image without loading it.
#[cfg(windows)]
fn is_valid_pe64(path: &Path) -> bool {
    use object::read::{ReadCache, pe::PeFile64};
    use object::{Architecture, Object};

    let Ok(meta) = fs::symlink_metadata(path) else { return false };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > (256 << 20) {
        return false;
    }
    let Ok(file) = File::open(path) else { return false };
    let cache = ReadCache::new(file);
    PeFile64::parse(&cache).is_ok_and(|pe| pe.architecture() == Architecture::X86_64)
}

#[cfg(not(windows))]
fn is_valid_pe64(_path: &Path) -> bool {
    false
}

fn copy_file_atomic(from: &Path, to: &Path) -> Result<()> {
    let parent = to.parent().context("destination parent directory")?;
    fs::create_dir_all(parent).with_context(|| parent.display().to_string())?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    io::copy(&mut File::open(from)?, tmp.as_file_mut())?;
    tmp.persist(to).with_context(|| to.display().to_string())?;
    Ok(())
}

fn copy_tree_atomic(from: &Path, to: &Path) -> Result<usize> {
    let mut count = 0usize;
    let meta = fs::symlink_metadata(from)?;
    ensure!(!meta.file_type().is_symlink(), "refusing symlink {}", from.display());
    if meta.is_file() {
        copy_file_atomic(from, to)?;
        return Ok(1);
    }
    if meta.is_dir() {
        fs::create_dir_all(to).with_context(|| to.display().to_string())?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let name = entry.file_name();
            if name.to_str().is_some_and(|s| s.starts_with('.')) {
                continue;
            }
            count += copy_tree_atomic(&entry.path(), &to.join(name))?;
        }
    }
    Ok(count)
}

/// Where VISE's `name` folder is: in the mods folder itself on Windows, the one place for everything.
fn vise_place(root: &Path, name: &str) -> PathBuf {
    if cfg!(windows) { root.join(name) } else { vise_data_dir(root).join(if name == "scripts" { "user-scripts" } else { name }) }
}

/// Copies a validated `.asi` plugin into `plugins_dir`, preserving an existing `.asi.disabled`
/// toggle if the user previously switched this plugin off.
#[cfg(windows)]
fn copy_asi_preserving_toggle(source: &Path, plugins_dir: &Path, name: &str) -> Result<PathBuf> {
    let active = plugins_dir.join(name);
    let disabled = plugins_dir.join(format!("{name}.disabled"));
    let dest = if !active.exists() && disabled.is_file() { disabled } else { active };
    copy_file_atomic(source, &dest)?;
    Ok(dest)
}

fn import_loose_asi(root: &Path, source: &Path) -> Result<ImportOutcome> {
    let _kind = inspect_asi_pe(source)?;
    let name = source.file_name().and_then(|s| s.to_str()).context("Invalid plugin filename.")?;
    ensure!(
        !is_builtin_vise_shim(name),
        "{name} is already built into WingVIn's VISE."
    );
    #[cfg(windows)]
    let dest = copy_asi_preserving_toggle(source, root, name)?;
    #[cfg(not(windows))]
    let dest = {
        let d = vise_data_dir(root).join("plugins").join(name);
        copy_file_atomic(source, &d)?;
        d
    };
    Ok(ImportOutcome {
        select: relative_key(root, &dest).or_else(|| vise_row_key(root)),
        message: format!("Installed {name}.{}", vise_enable_hint(root)),
    })
}

fn import_loose_luau(root: &Path, source: &Path) -> Result<ImportOutcome> {
    let meta = fs::symlink_metadata(source)?;
    ensure!(!meta.file_type().is_symlink() && meta.is_file(), "Choose a regular .luau script file.");
    ensure!(meta.len() <= MAX_SCRIPT_SIZE, "Script file exceeds 16 MiB.");
    let bytes = fs::read(source)?;
    ensure!(std::str::from_utf8(&bytes).is_ok(), "Script file must be valid UTF-8 text.");
    let name = source.file_name().and_then(|s| s.to_str()).context("Invalid script filename.")?;
    let dest = vise_place(root, "scripts").join(name);
    copy_file_atomic(source, &dest)?;
    Ok(ImportOutcome {
        select: vise_row_key(root),
        message: format!("Installed {name} into VISE scripts.{}", vise_enable_hint(root)),
    })
}

fn validate_entry_paths(listing: &str) -> Result<()> {
    let mut count = 0usize;
    for raw in listing.lines() {
        let entry = raw.trim_end_matches('\r');
        if entry.is_empty() {
            continue;
        }
        count += 1;
        ensure!(count <= MAX_ZIP_ENTRIES, "Archive contains too many entries (limit {MAX_ZIP_ENTRIES}).");
        ensure!(
            !entry.starts_with('/') && !entry.starts_with('\\'),
            "Archive contains an unsafe absolute path: {entry}"
        );
        ensure!(!entry.contains('\0'), "Archive contains an invalid path.");
        let bytes = entry.as_bytes();
        ensure!(
            !(bytes.len() >= 2 && bytes[1] == b':'),
            "Archive contains a drive-qualified path: {entry}"
        );
        for segment in entry.split(['/', '\\']) {
            ensure!(segment != "..", "Archive contains a path traversal entry: {entry}");
        }
    }
    ensure!(count > 0, "Archive is empty.");
    Ok(())
}

fn validate_tar_verbose(listing: &str) -> Result<()> {
    for raw in listing.lines() {
        let line = raw.trim_end_matches('\r');
        let Some(first) = line.chars().next() else { continue };
        match first {
            '-' | 'd' => {}
            'l' | 'h' => bail!("Archive contains a symbolic or hard link, which is not allowed."),
            _ => bail!("Archive contains an unsupported special file entry."),
        }
    }
    Ok(())
}

fn extract_zip_safely(archive: &Path, dest: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(archive)?;
    ensure!(!meta.file_type().is_symlink() && meta.is_file(), "Choose a regular .zip archive.");
    ensure!(meta.len() <= MAX_ARCHIVE_SIZE, "Archive exceeds 512 MiB.");

    #[cfg(windows)]
    {
        let tar_exe = std::env::var_os("SystemRoot")
            .map(|r| PathBuf::from(r).join("System32").join("tar.exe"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from("tar"));
        let run_tar = |args: &[&str]| -> Result<std::process::Output> {
            let mut cmd = Command::new(&tar_exe);
            cmd.args(args)
                .stdin(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW);
            cmd.output().context("Windows tar is required to read .zip archives")
        };
        let archive_str = archive.to_str().context("Archive path must be valid UTF-8.")?;
        let dest_str = dest.to_str().context("Staging path must be valid UTF-8.")?;

        let list = run_tar(&["-tf", archive_str])?;
        ensure!(
            list.status.success(),
            "Invalid .zip archive: {}",
            String::from_utf8_lossy(&list.stderr).trim()
        );
        validate_entry_paths(&String::from_utf8_lossy(&list.stdout))?;

        let verbose = run_tar(&["-tvf", archive_str])?;
        ensure!(
            verbose.status.success(),
            "Invalid .zip archive: {}",
            String::from_utf8_lossy(&verbose.stderr).trim()
        );
        validate_tar_verbose(&String::from_utf8_lossy(&verbose.stdout))?;

        let extract = run_tar(&[
            "-xf",
            archive_str,
            "--no-same-owner",
            "--no-same-permissions",
            "-C",
            dest_str,
        ])?;
        ensure!(
            extract.status.success(),
            "Failed to extract .zip archive: {}",
            String::from_utf8_lossy(&extract.stderr).trim()
        );
    }

    #[cfg(not(windows))]
    {
        let list = Command::new("unzip")
            .args(["-Z1"])
            .arg(archive)
            .stdin(Stdio::null())
            .output()
            .context("unzip is required to inspect .zip archives")?;
        ensure!(
            list.status.success(),
            "Invalid .zip archive: {}",
            String::from_utf8_lossy(&list.stderr).trim()
        );
        validate_entry_paths(&String::from_utf8_lossy(&list.stdout))?;

        let verbose = Command::new("unzip")
            .args(["-Z"])
            .arg(archive)
            .stdin(Stdio::null())
            .output()
            .context("unzip is required to inspect .zip entry types")?;
        ensure!(
            verbose.status.success(),
            "Invalid .zip archive: {}",
            String::from_utf8_lossy(&verbose.stderr).trim()
        );
        for line in String::from_utf8_lossy(&verbose.stdout).lines() {
            if let Some(first) = line.chars().next()
                && matches!(first, 'l' | 'b' | 'c' | 'p' | 's')
            {
                bail!("Archive contains a symbolic link or special file, which is not allowed.");
            }
        }
        let extract = Command::new("unzip")
            .args(["-qq", "-o"])
            .arg(archive)
            .args(["-d"])
            .arg(dest)
            .stdin(Stdio::null())
            .output()
            .context("unzip extraction")?;
        ensure!(
            extract.status.success(),
            "Failed to extract .zip archive: {}",
            String::from_utf8_lossy(&extract.stderr).trim()
        );
    }
    Ok(())
}

/// Strips a single top-level wrapper folder (e.g. `ViceGarage-0.5.1/...`), unless that folder is
/// itself a recognized layout folder (`plugins`, `mods`, `scripts`, `packages`, `files`, `setup`).
fn unwrap_single_root(dir: &Path) -> PathBuf {
    let mut cur = dir.to_path_buf();
    for _ in 0..3 {
        let Ok(entries) = fs::read_dir(&cur) else { break };
        let visible: Vec<_> = entries
            .flatten()
            .filter(|e| {
                let name = e.file_name();
                let s = name.to_string_lossy();
                !s.starts_with('.') && !s.eq_ignore_ascii_case("__MACOSX")
            })
            .collect();
        if visible.len() != 1 {
            break;
        }
        let only = &visible[0];
        if !only.file_type().is_ok_and(|t| t.is_dir()) {
            break;
        }
        let name = only.file_name().to_string_lossy().to_ascii_lowercase();
        if matches!(name.as_str(), "plugins" | "mods" | "scripts" | "packages" | "files" | "setup") {
            break;
        }
        cur = only.path();
    }
    cur
}

fn sanitize_id(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch == ' ') && !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() { "imported-mod".to_owned() } else { trimmed }
}

/// Strips trailing version suffixes like `-0.5.1`, `-v2.3.3` from a zip filename stem to produce a
/// stable mod id/folder name.
fn zip_base_id(archive: &Path) -> String {
    let stem = archive.file_stem().and_then(|s| s.to_str()).unwrap_or("mod");
    let stripped = stem
        .rsplit_once('-')
        .filter(|(_, tail)| {
            let t = tail.strip_prefix('v').or_else(|| tail.strip_prefix('V')).unwrap_or(tail);
            !t.is_empty() && t.chars().next().is_some_and(|c| c.is_ascii_digit())
        })
        .map_or(stem, |(head, _)| head);
    sanitize_id(stripped)
}

fn is_doc_file(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.starts_with("readme")
        || low.starts_with("license")
        || low.starts_with("licence")
        || low.starts_with("third-party")
        || low.starts_with("notice")
        || low.starts_with("sha256")
        || low.ends_with(".md")
        || low.ends_with(".bat")
}

fn import_zip(root: &Path, archive: &Path) -> Result<ImportOutcome> {
    let scratch_parent = root.join(".pengvin");
    fs::create_dir_all(&scratch_parent).with_context(|| scratch_parent.display().to_string())?;
    let staging = tempfile::Builder::new().prefix(".import-").tempdir_in(&scratch_parent)?;
    extract_zip_safely(archive, staging.path())?;
    let content = unwrap_single_root(staging.path());

    // 1. Packaged WingVIn mod (`mod.toml` at root).
    if content.join("mod.toml").is_file() {
        return install_wingvin_package(root, archive, &content);
    }

    // 2. A mod that comes with an installer of its own. Adding a mod never runs a program: the player starts it, and it
    // finds VISE.
    if content.join("setup").join("setup.py").is_file() {
        let _ = vise_enable_hint(root);
        #[cfg(windows)]
        mods::installers::show_vise(root);
        bail!("This mod has its own installer. Unzip it, start its installer and choose WingVIn.exe as the program that runs the game.");
    }

    // 3. VISE / ViceHook `.asi` plugin zip (e.g. ViceGarage, ViceGarageBoats, ViceGaragePics).
    #[cfg(windows)]
    if let Some(outcome) = try_install_vise_asi_zip(root, archive, &content)? {
        return Ok(outcome);
    }

    // 4. VISE package (`vise-package.json`) or Luau scripts archive.
    if content.join("vise-package.json").is_file() {
        let id = zip_base_id(archive);
        let dest = vise_place(root, "packages").join(&id);
        let _ = fs::remove_dir_all(&dest);
        copy_tree_atomic(&content, &dest)?;
        return Ok(ImportOutcome {
            select: vise_row_key(root),
            message: format!("Installed VISE package '{id}'.{}", vise_enable_hint(root)),
        });
    }
    if let Some(outcome) = try_install_luau_zip(root, &content)? {
        return Ok(outcome);
    }

    // 5. Loose native WingVIn `.dll` / `.so` library inside a `.zip`.
    if let Some(outcome) = try_install_native_dll_zip(root, &content)? {
        return Ok(outcome);
    }

    bail!(
        "Could not recognize a WingVIn mod, VISE/ViceHook .asi plugin, or Luau script inside {}.",
        archive.file_name().and_then(|s| s.to_str()).unwrap_or("the archive")
    );
}

fn install_wingvin_package(root: &Path, archive: &Path, content: &Path) -> Result<ImportOutcome> {
    let raw = fs::read_to_string(content.join("mod.toml")).context("reading mod.toml")?;
    let manifest = Manifest::for_install(&raw).map_err(anyhow::Error::msg)?;
    let id = zip_base_id(archive);
    ensure!(
        !root.join(&id).join(".pengvin-build").is_file(),
        "'{id}' is a built-in WingVIn mod and cannot be overwritten from a .zip."
    );
    if let Some(files_dir) = manifest.files.as_deref() {
        ensure!(manifest.library.is_empty(), "mod.toml cannot specify both library and files.");
        ensure!(content.join(files_dir).is_dir(), "mod.toml files folder '{files_dir}' is missing.");
    } else {
        ensure!(!manifest.library.is_empty(), "mod.toml is missing library or files.");
        let lib_path = {
            let direct = content.join(&manifest.library);
            if direct.is_file() {
                direct
            } else {
                let platform = mods::library_name::platform_name(&manifest.library);
                let alt = content.join(&platform);
                if alt.is_file() {
                    alt
                } else if let Some(stripped) = platform.strip_prefix("lib")
                    && content.join(stripped).is_file()
                {
                    content.join(stripped)
                } else {
                    bail!("Library '{}' listed in mod.toml was not found in the archive.", manifest.library);
                }
            }
        };
        // Validate the library without loading it.
        super::library::inspect_native_file(&lib_path)?;
    }

    let dest = root.join(&id);
    if dest.exists() {
        fs::remove_dir_all(&dest).with_context(|| dest.display().to_string())?;
    }
    copy_tree_atomic(content, &dest)?;
    let display = manifest.name.unwrap_or_else(|| id.clone());
    let select = if let Some(files_dir) = manifest.files {
        relative_key(root, &dest.join(&files_dir))
    } else {
        let listed = mods::inventory(root)?
            .into_iter()
            .find(|item| item.mod_id.as_deref() == Some(id.as_str()))
            .and_then(|item| relative_key(root, &item.path));
        listed
    };
    Ok(ImportOutcome { select, message: format!("Installed {display}.") })
}

#[cfg(windows)]
fn try_install_vise_asi_zip(root: &Path, archive: &Path, content: &Path) -> Result<Option<ImportOutcome>> {
    // Locate `.asi` files at root, under `plugins/`, or under `mods/`.
    let mut asi_dirs: Vec<PathBuf> = Vec::new();
    for candidate in [content.to_path_buf(), content.join("plugins"), content.join("mods")] {
        if !candidate.is_dir() {
            continue;
        }
        let has_asi = fs::read_dir(&candidate)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                e.file_type().is_ok_and(|t| t.is_file())
                    && e.path()
                        .extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("asi"))
            });
        if has_asi {
            asi_dirs.push(candidate);
        }
    }
    if asi_dirs.is_empty() {
        return Ok(None);
    }

    // Validate EVERY `.asi` first before copying anything.
    let mut installed_asis = BTreeSet::new();
    for dir in &asi_dirs {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file() {
                continue;
            }
            if path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("asi"))
            {
                let _ = inspect_asi_pe(&path)?;
            }
        }
    }

    let vise_dir = vise_data_dir(root);
    let plugins_dst = root.to_owned();
    let mut first_dest: Option<PathBuf> = None;

    for dir in &asi_dirs {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else { continue };
            if name.starts_with('.') {
                continue;
            }
            let ftype = entry.file_type()?;
            if ftype.is_file() {
                let low = name.to_ascii_lowercase();
                if low.ends_with(".asi") {
                    if is_builtin_vise_shim(name) {
                        continue;
                    }
                    let dest = copy_asi_preserving_toggle(&path, &plugins_dst, name)?;
                    if first_dest.is_none() {
                        first_dest = Some(dest);
                    }
                    installed_asis.insert(name.to_owned());
                } else if low.ends_with(".dll") {
                    if SUPERSEDED_ARCHIVE_HOOKS.iter().any(|s| low == *s) {
                        continue;
                    }
                    if is_valid_pe64(&path) {
                        copy_file_atomic(&path, &plugins_dst.join(name))?;
                    }
                } else if !is_doc_file(name) {
                    // Companion data files beside the `.asi` (e.g. `.ini`, `*_places.txt`).
                    copy_file_atomic(&path, &plugins_dst.join(name))?;
                }
            } else if ftype.is_dir() {
                let low = name.to_ascii_lowercase();
                if DOC_DIRS.contains(&low.as_str())
                    || matches!(low.as_str(), "plugins" | "mods" | "scripts" | "packages" | "setup")
                {
                    continue;
                }
                // Companion asset folder beside the `.asi` (e.g. `WardrobeStudio/`, `fonts/`).
                copy_tree_atomic(&path, &plugins_dst.join(name))?;
            }
        }
    }

    // Route standard VISE subdirectories if the archive carries them.
    if content.join("scripts").is_dir() {
        copy_tree_atomic(&content.join("scripts"), &vise_place(root, "scripts"))?;
    }
    if content.join("packages").is_dir() {
        copy_tree_atomic(&content.join("packages"), &vise_place(root, "packages"))?;
    }
    if content.join("mods").join("textures").is_dir() {
        copy_tree_atomic(
            &content.join("mods").join("textures"),
            &root.join("textures"),
        )?;
    }
    if content.join("mods").join("stream").is_dir() {
        copy_tree_atomic(
            &content.join("mods").join("stream"),
            &root.join("stream"),
        )?;
    }

    // Keep README / licenses tidy in VISE's data folder so multiple mods don't collide.
    let doc_root = vise_dir.join("docs").join(zip_base_id(archive));
    for entry in fs::read_dir(content)?.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else { continue };
        let low = name.to_ascii_lowercase();
        if entry.file_type().is_ok_and(|t| t.is_file()) && is_doc_file(name) && !low.ends_with(".bat") {
            let _ = copy_file_atomic(&path, &doc_root.join(name));
        } else if entry.file_type().is_ok_and(|t| t.is_dir()) && matches!(low.as_str(), "licenses" | "license") {
            let _ = copy_tree_atomic(&path, &doc_root.join(name));
        }
    }

    let list: Vec<String> = installed_asis.into_iter().collect();
    ensure!(!list.is_empty(), "No installable .asi plugins found in archive.");
    Ok(Some(ImportOutcome {
        select: first_dest.as_deref().and_then(|p| relative_key(root, p)).or_else(|| vise_row_key(root)),
        message: format!(
            "Installed {}.{}",
            list.join(", "),
            vise_enable_hint(root)
        ),
    }))
}

fn try_install_luau_zip(root: &Path, content: &Path) -> Result<Option<ImportOutcome>> {
    let mut luau_files = Vec::new();
    let script_root = if content.join("scripts").is_dir() {
        content.join("scripts")
    } else {
        content.to_path_buf()
    };
    collect_luau_files(&script_root, &script_root, &mut luau_files)?;
    if luau_files.is_empty() {
        return Ok(None);
    }
    let dst_root = vise_place(root, "scripts");
    for (src, rel) in &luau_files {
        copy_file_atomic(src, &dst_root.join(rel))?;
    }
    Ok(Some(ImportOutcome {
        select: vise_row_key(root),
        message: format!(
            "Installed {} Luau script(s) into VISE.{}",
            luau_files.len(),
            vise_enable_hint(root)
        ),
    }))
}

fn collect_luau_files(base: &Path, dir: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            let name = entry.file_name();
            if !name.to_string_lossy().starts_with('.') {
                collect_luau_files(base, &path, out)?;
            }
        } else if meta.is_file()
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("luau"))
        {
            ensure!(meta.len() <= MAX_SCRIPT_SIZE, "Luau script exceeds 16 MiB.");
            let rel = path.strip_prefix(base)?.to_path_buf();
            // Reject any strange component just in case.
            ensure!(
                rel.components().all(|c| matches!(c, Component::Normal(_))),
                "Invalid script path in archive."
            );
            out.push((path, rel));
        }
    }
    Ok(())
}

fn try_install_native_dll_zip(root: &Path, content: &Path) -> Result<Option<ImportOutcome>> {
    let mut libs = Vec::new();
    let folders = [content.to_path_buf(), content.join("files"), content.join("mods")];
    for entry in folders.iter().filter(|folder| folder.is_dir()).map(fs::read_dir).collect::<io::Result<Vec<_>>>()?.into_iter().flatten() {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(mods::library_name::EXT))
        {
            if super::library::inspect_native_file(&path).is_ok() {
                libs.push(path);
            }
        }
    }
    if libs.is_empty() {
        return Ok(None);
    }
    let mut last_select = None;
    let mut placed = Vec::new();
    for lib in &libs {
        let disabled = super::library::import_native(root, lib)?;
        last_select = disabled.strip_prefix(root).ok().and_then(Path::to_str).map(str::to_owned);
        placed.push(disabled);
    }
    Ok(Some(ImportOutcome { select: last_select, message: added(&placed) }))
}

/// What the player reads of libraries just placed: PengVIn's own mods wait to be switched on.
fn added(placed: &[PathBuf]) -> String {
    let waits = placed.iter().filter(|path| super::library::disabled(path)).count();
    match (placed.len(), waits) {
        (1, 1) => en("Added as disabled.").to_owned(),
        (all, waits) if all == waits => format!("Added {all} mods as disabled."),
        (1, _) => format!("Installed {}.", placed[0].file_name().unwrap_or_default().to_string_lossy()),
        (all, _) => format!("Installed {all} files."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_slip_paths_are_rejected() {
        assert!(validate_entry_paths("../evil.asi\n").is_err());
        assert!(validate_entry_paths("plugins/../../evil.asi\n").is_err());
        assert!(validate_entry_paths("/abs/evil.asi\n").is_err());
        assert!(validate_entry_paths("C:\\evil.asi\n").is_err());
        assert!(validate_entry_paths("").is_err());
        assert!(validate_entry_paths("ViceGarage.asi\nREADME.md\nlicenses/LICENSE.txt\n").is_ok());
    }

    #[test]
    fn tar_verbose_rejects_symlinks_and_hardlinks() {
        assert!(validate_tar_verbose("-rw-r--r-- 0 0 100 ViceGarage.asi\ndrwxr-xr-x 0 0 0 licenses/\n").is_ok());
        assert!(validate_tar_verbose("lrwxrwxrwx 0 0 0 link -> /etc/passwd\n").is_err());
        assert!(validate_tar_verbose("hrw-r--r-- 0 0 0 hardlink\n").is_err());
    }

    #[test]
    fn zip_base_id_strips_version_suffix() {
        assert_eq!(zip_base_id(Path::new("ViceGarage-0.5.1.zip")), "vicegarage");
        assert_eq!(zip_base_id(Path::new("ViceGarageBoats-v0.3.0.zip")), "vicegarageboats");
        assert_eq!(zip_base_id(Path::new("leonida-outfitters-2.3.3.zip")), "leonida-outfitters");
    }

    #[test]
    fn loose_luau_script_imports_into_vise_user_scripts() {
        let tmp = tempfile::tempdir().unwrap();
        let mods_root = tmp.path().join("mods");
        fs::create_dir_all(&mods_root).unwrap();
        let script = tmp.path().join("hello.luau");
        fs::write(&script, "vise.log('hi')\n").unwrap();

        let out = import(&mods_root, &script).unwrap();
        assert!(out.message.contains("hello.luau"));
        assert!(mods::switched_on(&mods_root, "vise"));
        assert_eq!(
            fs::read_to_string(vise_place(&mods_root, "scripts").join("hello.luau")).unwrap(),
            "vise.log('hi')\n"
        );
    }
}
