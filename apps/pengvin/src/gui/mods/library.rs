//! File operations for the launcher's Mods page. Never load a plug-in into the GUI.
use std::fs::File;
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use object::read::{ReadCache, elf::ElfFile64};
use object::{Architecture, Object, ObjectKind, ObjectSection, ObjectSymbol, SymbolKind};
use pengvin_gui::locale::en;
use pengvin_runtime::mods::{self, LastLoad, ModFile};
#[cfg(unix)]
use rustix::fs::{CWD, RenameFlags, renameat_with};
use tempfile::NamedTempFile;

const MAX_SIZE: u64 = 256 << 20;

#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub(super) struct Metadata {
    pub name: String,
    pub author: String,
    pub version: String,
    pub description: String,
}

impl Metadata {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let m: Self = serde_json::from_slice(bytes.strip_suffix(&[0]).unwrap_or(bytes)).ok()?;
        let fits = [(&m.name, 64), (&m.author, 64), (&m.version, 32), (&m.description, 320)]
            .into_iter()
            .all(|(v, max)| v.chars().count() <= max && !v.chars().any(char::is_control));
        fits.then_some(m)
    }
}

#[derive(Default)]
pub(super) struct Entry {
    pub file: String,
    pub label: &'static str,
    pub meta: Metadata,
    pub problem: String,
    pub enabled: bool,
    pub switchable: bool,
    /// What the title did with it at its last start with mods.
    pub last: Option<LastLoad>,
    /// Kerosene's own settings, when this is Kerosene.
    pub kerosene: Option<super::kerosene::Settings>,
    /// Where its README is, when it has one.
    pub readme: Option<PathBuf>,
    /// The folder a package keeps its files in, `.pengvin/data/<id>`.
    pub data: Option<PathBuf>,
    /// Its programs may use the network.
    pub network: bool,
    /// Browse installed it, so it can be removed here and installed again from there.
    pub removable: bool,
    /// Its package's icon, or the one PengVIn keeps for a mod it builds.
    pub icon: Option<super::icon::Icon>,
    /// The name the title keeps its settings under, when it has one.
    pub id: String,
    /// Its own settings, as it registered them at the title's last start with it.
    pub settings: Vec<mods::SavedSetting>,
}

fn regular(path: &Path) -> Result<File> {
    #[cfg(unix)]
    let file = File::options().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    #[cfg(windows)]
    let file = {
        ensure!(!path.symlink_metadata()?.is_symlink(), "Choose a regular file up to 256 MiB.");
        File::open(path)?
    };
    let info = file.metadata()?;
    ensure!(info.is_file() && info.len() <= MAX_SIZE, en("Choose a regular file up to 256 MiB."));
    Ok(file)
}

fn native(path: &Path) -> bool {
    path.extension().is_some_and(|s| s == mods::library_name::EXT || s == "disabled")
}

pub(super) fn disabled(path: &Path) -> bool {
    path.extension().is_some_and(|s| s == "disabled")
}

const APIS: [(&[&str], &str); 3] = [
    (&["pengvin_mod_entry"], "PengVIn Native"),
    (&["pengvin_mod_v2", "pengvin_mod_v1"], "PengVIn Native (compat)"),
    (&["villain_wear_addon_v1"], "Villain Wear Add-on"),
];
const LEGACY: [&str; 5] = ["pengvin_mod_load_v1", "shvi_plugin_load", "vicehook_init", "vh_plugin_init", "vise_plugin_init"];

#[cfg(windows)]
fn inspect(file: File, path: &Path) -> Result<(&'static str, Metadata)> {
    use object::read::pe::PeFile64;

    // Exports and one section are read. The DLL is not loaded.
    ensure!(native(path), "Expected a 64-bit Windows DLL.");
    let bytes = ReadCache::new(file);
    let pe = PeFile64::parse(&bytes).context("Expected a 64-bit Windows DLL.")?;
    ensure!(pe.architecture() == Architecture::X86_64, "Expected a 64-bit Windows DLL.");
    let names: Vec<String> = pe.exports().context("Not a mod the title can load.")?
        .flatten()
        .filter_map(|e| match e.name() {
            object::read::NameOrOrdinal::Name(name) => Some(String::from_utf8_lossy(name).into_owned()),
            _ => None,
        }).collect();
    let has = |wanted: &[&str]| names.iter().any(|name| wanted.contains(&name.as_str()));
    let needs: Vec<String> = pe.imports().context("Not a mod the title can load.")?.flatten()
        .map(|i| String::from_utf8_lossy(i.library()).to_ascii_lowercase()).collect();
    let label = match APIS.iter().find(|(entries, _)| has(entries)) {
        Some(&(_, label)) => label,
        None if has(&LEGACY) => bail!("Built for an old WingVIn and will not load."),
        None if !mods::library_name::is_loader(path)
            && mods::library_name::alone(&names, needs.iter().map(String::as_str)) => "Windows Mod",
        None => bail!("Not a mod the title can load."),
    };
    // A PE section name holds 8 bytes: the linker cuts `.pengvin.mod` to `.pengvin`.
    let meta = pe.section_by_name(".pengvin.mod").or_else(|| pe.section_by_name(".pengvin"))
        .filter(|section| section.size() <= 8192)
        .and_then(|section| section.data().ok())
        .map(|data| &data[..data.iter().rposition(|&b| b != 0).map_or(0, |at| at + 1)])
        .and_then(Metadata::parse).unwrap_or_default();
    Ok((label, meta))
}

#[cfg(not(windows))]
fn inspect(file: File, path: &Path) -> Result<(&'static str, Metadata)> {
    // Only fetch header, section and symbol ranges. Do not map a library or call a constructor.
    ensure!(native(path), en("Expected a Linux x86-64 shared object."));
    let bytes = ReadCache::new(file);
    let elf = ElfFile64::<object::LittleEndian, _>::parse(&bytes)
        .context(en("Expected a Linux x86-64 shared object."))?;
    ensure!(elf.architecture() == Architecture::X86_64 && elf.kind() == ObjectKind::Dynamic,
        en("Expected a Linux x86-64 shared object."));
    let mut api: Option<usize> = None;
    let mut legacy = false;
    for symbol in elf.dynamic_symbols().filter(|s| s.is_definition() && s.is_global()) {
        let Ok(name) = symbol.name() else { continue };
        if let Some(at) = APIS.iter().position(|(names, _)| names.contains(&name)) {
            ensure!(symbol.kind() == SymbolKind::Text, en("The mod entry point must be a function."));
            api = Some(api.map_or(at, |best| best.min(at)));
        }
        legacy |= LEGACY.contains(&name);
    }
    let label = match api {
        Some(at) => APIS[at].1,
        None if legacy => bail!(en("Built for an old WingVIn and will not load.")),
        None => bail!(en("Not a mod the title can load.")),
    };
    let meta = elf.section_by_name(".pengvin.mod")
        .filter(|section| section.size() <= 4096)
        .and_then(|section| section.data().ok())
        .and_then(Metadata::parse).unwrap_or_default();
    Ok((label, meta))
}

// The loader ignores a .disabled suffix for loose native files. Packaged libraries
// stay at their manifest paths and toggle via `.pengvin/state.toml`.
pub(super) fn other_name(path: &Path, enabled: bool) -> Result<PathBuf> {
    let _file = path.file_name().and_then(|s| s.to_str()).context(en("Invalid file name."))?;
    ensure!(native(path), en("Expected a Linux shared object."));
    Ok(match (enabled, disabled(path)) {
        (true, false) => path.with_added_extension("disabled"),
        (false, true) => path.with_extension(""),
        _ => path.to_path_buf(),
    })
}

/// The record of `file` from the last start. A disabled loose `.so.disabled` file loaded under its
/// `.so` name; a file written after that start is not the one recorded.
fn last_load(records: &[LastLoad], file: &str, renamed: bool, modified: Option<SystemTime>) -> Option<LastLoad> {
    let loaded_as = if renamed { other_name(Path::new(file), false).ok()? } else { PathBuf::from(file) };
    let record = records.iter().find(|record| Path::new(&record.file) == loaded_as)?;
    let newer = modified
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .is_some_and(|since| since.as_secs() > record.at);
    (!newer).then(|| record.clone())
}

fn entry(root: &Path, item: ModFile, records: &[LastLoad]) -> Entry {
    let readme = super::readme::find(root, &item);
    let path = item.path;
    let relative = path.strip_prefix(root).unwrap_or(&path);
    // A name the page can't show or hand back to `toggle` still gets a row, so the others stay usable.
    let Some(file) = relative.to_str().filter(|name| !name.chars().any(char::is_control)) else {
        let shown = relative.to_string_lossy().chars()
            .map(|c| if c.is_control() { char::REPLACEMENT_CHARACTER } else { c }).collect();
        return Entry {
            file: shown,
            label: en("Check file"),
            problem: en("Rename this file in the file manager.").into(),
            enabled: item.enabled,
            ..Entry::default()
        };
    };
    let (label, mut meta, mut problem) = if item.windows {
        // A library of ours is told by its exports there, so this one is another program's.
        if cfg!(windows) {
            (en("Not a WingVIn mod"), Metadata::default(), en("Made for another mod loader. It will not load in WingVIn.").to_owned())
        } else {
            (en("Windows mod"), Metadata::default(), en("Made for Windows and will not load.").to_owned())
        }
    } else {
        match inspect_path(&path) {
            Ok((label, meta)) => (label, meta, item.problem),
            Err(error) => (
                en("Check file"),
                Metadata::default(),
                if item.problem.is_empty() { error.to_string() } else { item.problem },
            ),
        }
    };
    for (field, manifest) in [
        (&mut meta.name, item.manifest_name),
        (&mut meta.author, item.manifest_author),
        (&mut meta.version, item.manifest_version),
        (&mut meta.description, item.manifest_description),
    ] {
        if !manifest.is_empty() {
            *field = manifest;
        }
    }
    let suffixed = disabled(&path);
    let mut switchable = item.mod_id.is_some() && (item.enabled || problem.is_empty());
    if switchable && !item.packaged && item.enabled != suffixed {
        let conflict = other_name(&path, item.enabled).and_then(|other| {
            ensure!(other.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
                en("The other file name is already in use. Resolve the conflict in the mods folder."));
            Ok(())
        });
        if let Err(why) = conflict {
            problem = why.to_string();
            switchable = false;
        }
    }
    let modified = path.symlink_metadata().and_then(|info| info.modified()).ok();
    let last = last_load(records, file, suffixed && !item.packaged, modified);
    let kerosene = super::kerosene::find(root, file, label, &meta);
    let data = item.packaged.then(|| mods::data_dir(root, &path)).flatten();
    let network = item.network;
    let own = item.packaged.then(|| path.parent().and_then(super::icon::Icon::find)).flatten();
    // A build placed before PengVIn's own mods carried their icons.
    let built_in = item.mod_id.as_deref().filter(|_| item.packaged).and_then(crate::mod_builds::spec);
    let icon = own.or_else(|| built_in.map(|spec| super::icon::Icon::built_in(spec.icon)));
    let id = item.mod_id.unwrap_or_default();
    let settings = mods::saved_settings(root, &id);
    let removable = item.packaged && crate::mod_browser::removable(root, &id);
    Entry { file: file.into(), label, meta, problem, enabled: item.enabled, switchable, last, kerosene, readme, data, network, removable, icon, id, settings }
}

/// Parses the filename of a plugin VISE loads (`Foo.asi`, `Foo.dll`, or either with `.disabled`) into
/// `(stem, active_name, enabled)`. Ignores VISE's own built-in compatibility marker shims.
#[cfg(windows)]
fn parse_vise_plugin_name(name: &str) -> Option<(String, String, bool)> {
    let (active, enabled) = match name.strip_suffix(".disabled") {
        Some(base) => (base, false),
        None => (name, true),
    };
    let stem = active
        .len()
        .checked_sub(4)
        .filter(|&n| n > 0 && active.is_char_boundary(n) && [".asi", ".dll"].iter().any(|ext| active[n..].eq_ignore_ascii_case(ext)))
        .map(|n| &active[..n])?;
    if super::import::is_builtin_vise_shim(active) || active.eq_ignore_ascii_case("ViceHook.dll") {
        return None;
    }
    Some((stem.to_owned(), active.to_owned(), enabled))
}

/// What VISE loads `path` as, or why not. `None` for a `.dll` that VISE leaves alone: it takes those made for ViceHook.
#[cfg(windows)]
fn vise_plugin_kind(path: &Path, active: &str) -> Option<Result<super::import::AsiKind>> {
    let kind = super::import::inspect_asi_pe(path);
    (!active.to_ascii_lowercase().ends_with(".dll")
        || matches!(kind, Ok(super::import::AsiKind::ViceHook)) && !mods::library_name::is_mod(path))
    .then_some(kind)
}

#[cfg(windows)]
fn vise_plugin_entries(root: &Path, vise_enabled: bool) -> Vec<Entry> {
    let plugins_dir = root.to_owned();
    let Ok(read_dir) = std::fs::read_dir(&plugins_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in read_dir.flatten() {
        let path = item.path();
        let Ok(meta) = path.symlink_metadata() else { continue };
        if !meta.file_type().is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else { continue };
        if name.starts_with('.') || name.chars().any(char::is_control) {
            continue;
        }
        let Some((stem, active, enabled)) = parse_vise_plugin_name(name) else { continue };
        let Some(relative) = path.strip_prefix(root).ok().and_then(Path::to_str) else { continue };

        let Some(kind) = vise_plugin_kind(&path, &active) else { continue };

        let other = if enabled {
            plugins_dir.join(format!("{active}.disabled"))
        } else {
            plugins_dir.join(&active)
        };
        let conflict = other.symlink_metadata().is_ok();

        let (label, mut problem, author, desc) = match kind {
            Ok(super::import::AsiKind::Vise) => (
                "VISE Plugin",
                String::new(),
                if vise_enabled { "VISE plugin" } else { "VISE plugin (enable VISE)" },
                "Loaded by VISE.",
            ),
            Ok(super::import::AsiKind::ViceHook) => (
                "ViceHook Plugin",
                String::new(),
                if vise_enabled { "ViceHook · VISE" } else { "ViceHook · enable VISE" },
                "Made for ViceHook, loaded by VISE.",
            ),
            Ok(super::import::AsiKind::Shvi) => (
                "ScriptHookVI Plugin",
                String::new(),
                if vise_enabled { "ScriptHookVI · VISE" } else { "ScriptHookVI · enable VISE" },
                "Made for ScriptHookVI, loaded by VISE.",
            ),
            Err(why) => ("Check file", why.to_string(), "VISE plugin", ""),
        };

        let mut switchable = enabled || problem.is_empty();
        if conflict {
            problem = en("The other file name is already in use. Resolve the conflict in the mods folder.").to_owned();
            switchable = false;
        }

        let readme = super::import::vise_plugin_readme(&super::import::vise_data_dir(root), &stem);
        let mut description = desc.to_owned();
        if !vise_enabled && problem.is_empty() {
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str("Enable VISE in the Mods list to load this plugin.");
        }

        out.push(Entry {
            file: relative.to_owned(),
            label,
            meta: Metadata {
                name: stem.clone(),
                author: author.to_owned(),
                version: String::new(),
                description,
            },
            problem,
            enabled,
            switchable,
            readme,
            data: Some(plugins_dir.clone()),
            id: format!("vise-plugin:{}", stem.to_ascii_lowercase()),
            ..Entry::default()
        });
    }
    out
}

#[cfg(not(windows))]
fn vise_plugin_entries(_root: &Path, _vise_enabled: bool) -> Vec<Entry> {
    Vec::new()
}

#[cfg(windows)]
fn toggle_vise_plugin(root: &Path, relative: &str, enable: bool) -> Result<Option<PathBuf>> {
    let rel_path = Path::new(relative);
    if rel_path.parent() != Some(Path::new("")) {
        return Ok(None);
    }
    let Some(name) = rel_path.file_name().and_then(|s| s.to_str()) else {
        return Ok(None);
    };
    if name.starts_with('.') || name.chars().any(char::is_control) {
        return Ok(None);
    }
    let Some((_stem, active, currently_enabled)) = parse_vise_plugin_name(name) else {
        return Ok(None);
    };
    let plugins_dir = root.to_owned();
    let source = plugins_dir.join(name);
    if vise_plugin_kind(&source, &active).is_none() {
        return Ok(None);
    }
    let meta = source
        .symlink_metadata()
        .context(en("The mod list changed, so refresh it."))?;
    ensure!(!meta.file_type().is_symlink() && meta.file_type().is_file(), en("The mod list changed, so refresh it."));
    ensure!(currently_enabled != enable, en("The mod list changed, so refresh it."));
    let target = if enable {
        plugins_dir.join(&active)
    } else {
        plugins_dir.join(format!("{active}.disabled"))
    };
    ensure!(target.symlink_metadata().is_err(), "A mod with this name is already there.");
    std::fs::rename(&source, &target)?;
    Ok(Some(target))
}

#[cfg(not(windows))]
fn toggle_vise_plugin(_root: &Path, _relative: &str, _enable: bool) -> Result<Option<PathBuf>> {
    Ok(None)
}

#[derive(Default)]
pub(super) struct Listing {
    pub entries: Vec<Entry>,
    pub problem: String,
}

pub(super) fn list(root: &Path) -> Result<Listing> {
    let inventory = mods::inventory(root)?;
    let vise_enabled = inventory.iter().any(|item| item.mod_id.as_deref() == Some("vise") && item.enabled);
    #[cfg(windows)]
    if vise_enabled {
        mods::installers::show_vise(root);
    }
    let records = mods::last_loads(root);
    let plugins = vise_plugin_entries(root, vise_enabled);
    let mut entries: Vec<_> = inventory
        .into_iter()
        .filter(|item| !plugins.iter().any(|plugin| item.path.strip_prefix(root).is_ok_and(|file| file == Path::new(&plugin.file))))
        .map(|item| entry(root, item, &records))
        .collect();
    entries.extend(plugins);
    entries.sort_by_cached_key(|e| e.file.to_lowercase());
    Ok(Listing { entries, problem: String::new() })
}

fn inspect_path(path: &Path) -> Result<(&'static str, Metadata)> {
    // The folder a mod without code shows over the title's.
    if path.is_dir() && path.parent().is_some_and(|package| package.join("mod.toml").is_file()) {
        return Ok((en("Files only"), Metadata::default()));
    }
    inspect(regular(path)?, path)
}

fn rediscover(root: &Path, relative: &str, wanted: impl Fn(&ModFile) -> bool) -> Result<ModFile> {
    mods::inventory(root)?.into_iter()
        .find(|item| wanted(item) && item.path.strip_prefix(root).ok() == Some(Path::new(relative)))
        .context(en("The mod list changed, so refresh it."))
}

/// What `relative` in `root` is now: its API and metadata, read again from the file.
pub(super) fn inspect_file(root: &Path, relative: &str) -> Result<(&'static str, Metadata)> {
    inspect_path(&rediscover(root, relative, |_| true)?.path)
}

pub(super) fn toggle(root: &Path, relative: &str, enable: bool) -> Result<PathBuf> {
    if let Some(target) = toggle_vise_plugin(root, relative, enable)? {
        return Ok(target);
    }
    // Re-discover at click time. Never build a path directly from a UI string or stale profile.
    let item = rediscover(root, relative, |item| item.enabled != enable)?;
    let mod_id = item.mod_id.as_deref().context(en("Rename this file in the file manager."))?;
    if cfg!(windows) && enable && mod_id == "lx-menu" && item.requires.iter().any(|id| id == "vise") {
        let vise = mods::inventory(root)?.into_iter()
            .find(|candidate| candidate.mod_id.as_deref() == Some("vise") && candidate.packaged)
            .context(en("Install VISE to enable the LX Menu."))?;
        if !vise.enabled {
            mods::save_enabled_override(root, "vise", true)?;
        }
    }
    let kerosene = enable && super::kerosene::carries_kerosene(&inspect_path(&item.path)?.1);
    let target = if item.packaged {
        item.path.clone()
    } else {
        other_name(&item.path, !enable)?
    };
    if target != item.path {
        #[cfg(unix)]
        renameat_with(CWD, &item.path, CWD, &target, RenameFlags::NOREPLACE)?;
        #[cfg(windows)]
        {
            ensure!(target.symlink_metadata().is_err(), "A mod with this name is already there.");
            std::fs::rename(&item.path, &target)?;
        }
    }
    mods::save_enabled_override(root, mod_id, enable)?;
    if kerosene {
        switch_off_kerosene_but(root, &target)?;
    }
    Ok(target)
}

fn kerosene_on(root: &Path) -> Result<Vec<PathBuf>> {
    Ok(mods::inventory(root)?.into_iter()
        .filter(|item| item.enabled && inspect_path(&item.path)
            .is_ok_and(|(_, meta)| super::kerosene::carries_kerosene(&meta)))
        .map(|item| item.path)
        .collect())
}

fn switch_off_kerosene_but(root: &Path, kept: &Path) -> Result<Vec<PathBuf>> {
    let mut off = Vec::new();
    for path in kerosene_on(root)? {
        if path != kept && let Some(relative) = path.strip_prefix(root).ok().and_then(Path::to_str) {
            toggle(root, relative, false)?;
            off.push(path);
        }
    }
    Ok(off)
}

/// With more than one Kerosene switched on, keeps one and switches the others off: any but
/// PengVIn's old `Kerosene.so`, which nothing updates now.
pub(crate) fn keep_one_kerosene(root: &Path) -> Result<Vec<PathBuf>> {
    let on = kerosene_on(root)?;
    let old = root.join(crate::mod_browser::OLD_KEROSENE[0]);
    match on.as_slice() {
        [] | [_] => Ok(Vec::new()),
        [first, ..] => switch_off_kerosene_but(root, on.iter().find(|path| **path != old).unwrap_or(first)),
    }
}

/// Validates a native WingVIn library (`.dll` / `.so`) without loading it.
pub(super) fn inspect_native_file(path: &Path) -> Result<(&'static str, Metadata)> {
    inspect(regular(path)?, path)
}

pub(super) fn import_native(root: &Path, source: &Path) -> Result<PathBuf> {
    let name = source.file_name().and_then(|v| v.to_str()).context(en("Invalid mod name."))?;
    ensure!(!name.starts_with('.') && !name.chars().any(char::is_control), en("Choose a visible mod file."));
    ensure!(source.extension().and_then(|v| v.to_str()) == Some(mods::library_name::EXT), "{}",
        if cfg!(windows) { en("Choose a native WingVIn .dll mod.") } else { en("Choose a native Linux .so mod.") });
    let active = root.join(name);
    let disabled = other_name(&active, true)?;
    ensure!(active.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
        en("A mod with this name is already enabled."));
    let input = regular(source)?;
    let size = input.metadata()?.len();
    let mut tmp = NamedTempFile::new_in(root)?;
    let copied = io::copy(&mut input.take(MAX_SIZE + 1), &mut tmp)?;
    ensure!(copied == size && copied <= MAX_SIZE, en("File changed during import."));
    inspect(tmp.reopen()?, &active)?;
    ensure!(disabled.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound), en("A copy of this mod is already installed."));
    // What needs no loader is on once it is in the folder.
    let placed = if mods::library_name::has_entry(source) { disabled } else { active };
    tmp.persist_noclobber(&placed).context(en("A copy of this mod is already installed."))?;
    Ok(placed)
}
