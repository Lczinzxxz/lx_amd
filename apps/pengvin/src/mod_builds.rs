//! The mods PengVIn builds from its source once a player wants them, or with the install when they
//! are on for everybody. [`SPECS`] is all PengVIn knows about them: where their source is, what
//! their build depends on, and how each sits in a mods folder. Once built, they are mods like any
//! other.
//!
//! Switching one on in the launcher builds it into the mods folder the Mods page lists, and an
//! update builds again only the ones switched on whose source changed. An installed PengVIn keeps
//! each build under `<data home>/mod-builds/<id>/<key>/`, where the key names the source the build
//! came from (the trees of the mod's folder and of what it is built with), so a build carries over
//! to every later release that leaves that source alone.
mod spotify;

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use pengvin_core::paths;

/// The built-in mods the mods folder has been given once.
#[cfg(windows)]
const STOCKED: &str = ".pengvin/built-in.txt";

/// How a mod sits in a mods folder.
pub enum Form {
    /// A package folder `<mods>/<id>/` holding the library and `extras` from the mod's source
    /// folder. The loader takes the package's id from the folder's name, so the folder's switch
    /// (`.pengvin/state.toml`) and data (`.pengvin/data/<id>/`) are keyed by it.
    Package { extras: &'static [&'static str] },
}

pub struct Spec {
    /// Its folder in a mods folder, which is its id there, and its folder of kept builds.
    pub id: &'static str,
    pub name: &'static str,
    pub author: &'static str,
    pub description: &'static str,
    /// Its icon on the Mods page before it is built (the `icon.svg` or `icon.png` a package carries).
    pub icon: &'static [u8],
    /// Cargo's name for it.
    package: &'static str,
    /// The library in the installed package and kept-build store.
    pub library: &'static str,
    /// The artifact Cargo writes, before installation normalizes its filename.
    artifact: &'static str,
    /// Its source folder in the checkout.
    folder: &'static str,
    /// The other files and folders of the checkout its build depends on.
    depends: &'static [&'static str],
    /// Its build compiles C++ too.
    cxx: bool,
    /// Optional prerequisites for compiling this mod; a kept build does not need them.
    build_check: Option<fn() -> Option<String>>,
    /// Recognizes a package created before this mod used the shared ownership marker.
    /// Called only for an existing directory, with the package folder as its argument.
    legacy_package: Option<fn(&Path) -> bool>,
    on_nightly: bool,
    pub form: Form,
}

/// A library's file name on each system.
macro_rules! library {
    ($unix:literal, $windows:literal) => {
        if cfg!(windows) { $windows } else { $unix }
    };
}

pub static SPECS: [Spec; 7] = [
    Spec {
        id: "cheat-menu",
        name: "Cheat Menu",
        author: "PengVIn",
        description: "F11, or Down and Y on a controller, opens player, vehicle, teleport, weather and world options in the title.",
        icon: include_bytes!("../../../mods/cheat-menu/icon.svg"),
        package: "cheat-menu",
        library: library!("libcheat_menu.so", "cheat_menu.dll"),
        artifact: library!("libcheat_menu.so", "cheat_menu.dll"),
        folder: "mods/cheat-menu",
        depends: &["crates/pengvin-mod", "Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo"],
        cxx: false,
        build_check: None,
        legacy_package: None,
        on_nightly: false,
        form: Form::Package { extras: &["mod.toml", "icon.svg"] },
    },
    Spec {
        id: "villain-wear",
        name: "Villain Wear",
        author: "Villain",
        description: "Change outfits, hair, face and body, or switch characters.",
        icon: include_bytes!("../../../mods/villain-wear/icon.svg"),
        package: "villain-wear",
        library: library!("libvillain_wear.so", "villain_wear.dll"),
        artifact: library!("libvillain_wear.so", "villain_wear.dll"),
        folder: "mods/villain-wear",
        depends: &["crates/pengvin-mod", "Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo"],
        cxx: false,
        build_check: None,
        legacy_package: None,
        on_nightly: false,
        form: Form::Package { extras: &["mod.toml", "icon.svg", "release-render.txt", "villain-wear-furcopies", "villain-wear-meshpatch-fur"] },
    },
    Spec {
        id: "spotify-radio",
        name: "Spotify Radio",
        author: "Dot",
        description: "Play Spotify through the title's radio.",
        icon: include_bytes!("../../../mods/spotify-radio/icon.svg"),
        package: "spotify-radio",
        library: library!("spotify-radio.so", "spotify-radio.dll"),
        artifact: library!("libspotify_radio.so", "spotify_radio.dll"),
        folder: "mods/spotify-radio",
        depends: &["Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo"],
        cxx: true,
        build_check: Some(spotify::build_problem),
        legacy_package: Some(spotify::legacy_package),
        on_nightly: false,
        form: Form::Package { extras: &["mod.toml", "icon.svg"] },
    },
    Spec {
        id: "wasted-extender",
        name: "Wasted Extender",
        author: "Wasted Extender contributors",
        description: "Holds the title's Wasted death camera/ragdoll, keeps a smoothed rubber-band orbit camera locked to the ragdoll through the title's camera transitions, hides the WASTED title throughout, ramps slow motion from 0.3× to 0.5× and holds it for the 30 s hold, and skips silently with A/Space.",
        icon: include_bytes!("../../../mods/wasted-extender/icon.svg"),
        package: "wasted-extender",
        library: library!("libwasted_extender.so", "wasted_extender.dll"),
        artifact: library!("libwasted_extender.so", "wasted_extender.dll"),
        folder: "mods/wasted-extender",
        depends: &["crates/pengvin-mod", "Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo"],
        cxx: false,
        build_check: None,
        legacy_package: None,
        on_nightly: false,
        form: Form::Package { extras: &["mod.toml", "icon.svg"] },
    },
    Spec {
        id: "radio-volume",
        name: "Radio volume",
        author: "PengVIn",
        description: "G, or Y on a controller, in the radio wheel sets the volume of the car radio and the headphones.",
        icon: include_bytes!("../../../mods/radio-volume/icon.svg"),
        package: "radio-volume",
        library: library!("libradio_volume.so", "radio_volume.dll"),
        artifact: library!("libradio_volume.so", "radio_volume.dll"),
        folder: "mods/radio-volume",
        depends: &["crates/pengvin-mod", "Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo"],
        cxx: false,
        build_check: None,
        legacy_package: None,
        on_nightly: false,
        form: Form::Package { extras: &["mod.toml", "icon.svg"] },
    },
    Spec {
        id: "lobo-claus",
        name: "lobo claus",
        author: "An Xmas Miracle!",
        description: "They say a snowman near you would do anything for a cookie.",
        icon: include_bytes!("../../../mods/lobo-claus/icon.png"),
        package: "lobo-claus",
        library: library!("liblobo_claus.so", "lobo_claus.dll"),
        artifact: library!("liblobo_claus.so", "lobo_claus.dll"),
        folder: "mods/lobo-claus",
        depends: &["crates/pengvin-mod", "Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo"],
        cxx: false,
        build_check: None,
        legacy_package: None,
        on_nightly: false,
        form: Form::Package { extras: &["mod.toml", "icon.png"] },
    },
    Spec {
        id: "vise",
        name: "VISE",
        author: "letilav0",
        description: "VI Script Extender native host with Luau 0.748 runtime, VISE Menu, VFS/texture overrides, ViceHook bridge, and Windows .asi plugin support.",
        icon: include_bytes!("../../../mods/vise/icon.svg"),
        package: "vise",
        library: library!("libvise.so", "vise.dll"),
        artifact: library!("libvise.so", "vise.dll"),
        folder: "mods/vise",
        depends: &["crates/pengvin-mod", "mods/vise-bridge", "Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo"],
        cxx: true,
        build_check: None,
        legacy_package: None,
        on_nightly: false,
        form: Form::Package { extras: &["mod.toml", "icon.svg", "README.md", "menu", "profiles", "scripts"] },
    },
];

/// The file in a package folder that marks the package as PengVIn's build of the mod.
const MARK: &str = ".pengvin-build";

pub fn spec(id: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|spec| spec.id == id)
}

/// The mods this system can have.
pub fn offered() -> impl Iterator<Item = &'static Spec> {
    SPECS.iter()
}

/// What a mark names a library by; `None` when the file cannot be read.
fn fingerprint(library: &Path) -> Option<String> {
    fs::read(library).ok().map(|bytes| blake3::hash(&bytes).to_hex().to_string())
}

impl Spec {
    /// Whether it is in the mods folder `mods`, switched on or off.
    pub fn present(&self, mods: &Path) -> bool {
        mods.join(self.id).symlink_metadata().is_ok() || self.loose(mods)
    }

    /// Whether its library is loose in `mods`, switched on or off, as a player who built it
    /// themselves leaves it. The loader takes that for another mod, so it would load beside
    /// the package.
    fn loose(&self, mods: &Path) -> bool {
        [self.library, self.artifact].iter().any(|name| {
            [mods.join(name), mods.join(format!("{name}.disabled"))].iter().any(|file| file.symlink_metadata().is_ok())
        })
    }

    /// Whether the mods folder `mods` has it switched on, whether or not it is there.
    pub fn switched_on(&self, mods: &Path, nightly: bool) -> bool {
        pengvin_runtime::mods::switch(mods, self.id).unwrap_or(nightly && self.on_nightly)
    }

    /// The file a mods folder lists for it once it is there, switched off: what the Mods page
    /// switches on after building it.
    pub fn listed(&self) -> String {
        format!("{}/{}", self.id, self.library)
    }

    /// Whether `file`, as the mods folder `mods` lists it, is PengVIn's build of it there, which
    /// building it again replaces.
    pub fn built(&self, mods: &Path, file: &str) -> bool {
        let bare = |name: &str| name.strip_suffix(".disabled").unwrap_or(name).to_owned();
        bare(file) == bare(&self.listed()) && self.ours(mods)
    }

    /// Whether its package folder in `mods` is PengVIn's build, so PengVIn may replace or remove
    /// it. An unmarked package is left alone unless the spec recognizes it as an older package
    /// of its own. Without a package, PengVIn may add one unless the mod is there loose.
    fn ours(&self, mods: &Path) -> bool {
        let folder = mods.join(self.id);
        match folder.symlink_metadata() {
            Err(why) => why.kind() == io::ErrorKind::NotFound && !self.loose(mods),
            Ok(meta) => meta.is_dir() && match fs::read_to_string(folder.join(MARK)) {
                Ok(placed) => self.still_there(&folder, placed.trim()),
                Err(_) => self.legacy_package.is_some_and(|owns| owns(&folder)),
            },
        }
    }

    /// Whether the library in the package folder `folder` is the one PengVIn put there, `placed` being
    /// what its mark names. Another project's installer can put its own build over PengVIn's (ReVISE
    /// takes VISE's place) and leave the mark. A mark that names nothing is one from before marks did,
    /// or of a copy that was cut short.
    fn still_there(&self, folder: &Path, placed: &str) -> bool {
        placed.is_empty() || fingerprint(&folder.join(self.library)).is_none_or(|now| now == placed)
    }

    /// Takes the files it put into `mods` out of it, and leaves its data and its switch.
    fn remove(&self, mods: &Path) -> Result<()> {
        let Form::Package { extras } = self.form;
        if !self.ours(mods) {
            return Ok(());
        }
        let folder = mods.join(self.id);
        for name in std::iter::once(self.library).chain(extras.iter().copied()) {
            remove_extra(&folder.join(name))?;
        }
        // Left there, still marked as PengVIn's, if something else is in it.
        let only_mark = fs::read_dir(&folder).into_iter().flatten().all(|entry| entry.is_ok_and(|entry| entry.file_name() == MARK));
        if only_mark {
            let _ = fs::remove_file(folder.join(MARK));
            let _ = fs::remove_dir(&folder);
        }
        Ok(())
    }

    fn follow_channel(&self, mods: &Path, nightly: bool) -> Result<()> {
        use pengvin_runtime::mods::{save_enabled_override, switch};

        let folder = mods.join(self.id);
        if !folder.join(MARK).is_file() || !self.ours(mods) {
            return Ok(());
        }
        let path = folder.join("mod.toml");
        if !path.symlink_metadata()?.is_file() {
            return Ok(());
        }
        let mut manifest = fs::read_to_string(&path)?.parse::<toml_edit::DocumentMut>()?;
        let on = manifest.get("enabled").and_then(toml_edit::Item::as_bool) == Some(true);
        if on == nightly {
            return Ok(());
        }
        let maybe_seeded = ["villain-wear", "cheat-menu"].iter().all(|id| switch(mods, id).is_some());
        if on && maybe_seeded && switch(mods, self.id) == Some(true) {
            save_enabled_override(mods, self.id, false)?;
        }
        manifest["enabled"] = toml_edit::value(nightly);
        let file = tempfile::NamedTempFile::new_in(&folder)?;
        fs::write(file.path(), manifest.to_string())?;
        file.persist(path)?;
        Ok(())
    }
}

pub fn follow_channel(mods: &Path, nightly: bool) {
    for spec in SPECS.iter().filter(|spec| spec.on_nightly) {
        if let Err(why) = spec.follow_channel(mods, nightly) {
            tracing::warn!(root = %mods.display(), id = spec.id, %why, "mods: failed to follow the update channel");
        }
    }
}

/// A build: its library, and the folder that holds a package's extras.
struct Built {
    library: PathBuf,
    extras: PathBuf,
}

impl Built {
    fn kept(spec: &Spec, folder: PathBuf) -> Self {
        Self { library: folder.join(spec.library), extras: folder }
    }
}

/// Where a mod is built from.
pub struct Source {
    /// The checkout.
    pub root: PathBuf,
    /// Cargo's target folder.
    target: PathBuf,
    /// The folder of `target` the profile writes to: `release`, `debug`, `quick`.
    profile: String,
    /// Where an installed PengVIn keeps its builds, one folder per mod. A development checkout
    /// keeps none: it leaves them in its own target folder, beside the `pengvin` it built.
    store: Option<PathBuf>,
    nightly: bool,
}

fn from_nightly(root: &Path) -> bool {
    let branches = || -> Result<String> {
        let head = git(root, &["rev-parse", "HEAD"])?;
        let origin = git(root, &["remote", "get-url", "origin"])?;
        let held = ["for-each-ref", "--contains", head.trim(), "--format=%(refname:lstrip=2)", "refs/pengvin", "refs/pengvin-host"];
        git(Path::new(origin.trim()), &held)
    };
    branches().is_ok_and(|held| {
        let on = |branch| held.lines().any(|name| name == branch);
        on("unstable") && !on("main")
    })
}

pub(crate) fn installed_root(dir: &Path) -> PathBuf {
    let root = dir.join("source");
    if root.exists() { root } else { paths::data_home().join("build") }
}

impl Source {
    pub fn installer(root: PathBuf) -> Self {
        Self {
            nightly: from_nightly(&root),
            root,
            target: paths::data_home().join("target"),
            profile: "release".to_owned(),
            store: Some(paths::data_home().join("mod-builds")),
        }
    }

    pub fn verified(root: PathBuf) -> Result<Self> {
        let head = git(&root, &["rev-parse", "HEAD"])
            .map_err(|_| anyhow::anyhow!("WingVIn's source checkout is missing. Update WingVIn, then try again."))?;
        ensure!(head.trim() == crate::revision::COMMIT, "WingVIn's source checkout holds another build. Update WingVIn, then try again.");
        Ok(Self::installer(root))
    }

    /// The source this program's mods can be built from: the installer's checkout, while this
    /// program runs installed and that checkout holds its build, or the checkout a development
    /// build runs from (`<root>/target/<profile>/pengvin`). A preview has none.
    #[cfg(windows)]
    pub fn of_running() -> Result<Self> {
        // Ready-made in the package: `<program folder>/built-in/mods/<id>/`, laid out as the checkout is.
        let root = paths::home().join("built-in");
        ensure!(root.is_dir(), "The folder built-in is missing from WingVIn’s folder.");
        Ok(Self { target: root.clone(), root, profile: String::new(), store: None, nightly: crate::install::runs_nightly() })
    }

    #[cfg(not(windows))]
    pub fn of_running() -> Result<Self> {
        let exe = std::env::current_exe()
            .and_then(fs::canonicalize)
            .context("this program's own file")?;
        let dir = exe.parent().context("this program's folder")?;
        if fs::canonicalize(crate::install::versions()).is_ok_and(|versions| Some(versions.as_path()) == dir.parent()) {
            return Self::verified(installed_root(dir));
        }
        if let Some(target) = dir.parent()
            && let Some(root) = target.parent()
            && root.join("Cargo.toml").is_file()
            && let Some(profile) = dir.file_name().and_then(|name| name.to_str())
        {
            return Ok(Self {
                root: root.to_path_buf(),
                target: target.to_path_buf(),
                profile: profile.to_owned(),
                store: None,
                nightly: false,
            });
        }
        bail!("This WingVIn has no source checkout to build mods from.")
    }

    /// Whether the checkout has `spec`'s crate.
    pub fn has(&self, spec: &Spec) -> bool {
        self.folder(spec).join(if cfg!(windows) { spec.library } else { "Cargo.toml" }).is_file()
    }

    /// Why switching `spec` on can't build it into the mods folder `mods` from here; `None` when
    /// it can.
    pub fn refuses(&self, spec: &Spec, mods: &Path) -> Option<String> {
        if cfg!(windows) {
            return (!self.has(spec)).then(|| format!("{} is missing from WingVIn’s folder built-in.", spec.name));
        }
        let installed = crate::install::installed().is_some().then(paths::mods);
        self.refuses_beside(spec, mods, installed.as_deref())
            .or_else(|| self.lacks(spec, &compiler(), &search_path()))
    }

    /// What building `spec` here lacks: what its build check names, else the C++ compiler `cxx`
    /// on `path` that it needs. Nothing when a kept build of it needs no building.
    fn lacks(&self, spec: &Spec, cxx: &str, path: &OsString) -> Option<String> {
        if spec.build_check.is_none() && !spec.cxx {
            return None;
        }
        if let Some(store) = &self.store
            && self.key(spec).ok().and_then(|key| kept(store, spec, &key)).is_some()
        {
            return None;
        }
        spec.build_check.and_then(|check| check()).or_else(|| missing_compiler(spec, cxx, path))
    }

    /// [`Self::refuses`], with `installed` the mods folder an installed PengVIn loads, if there is
    /// one. A development build leaves that folder alone: what it builds would load there.
    fn refuses_beside(&self, spec: &Spec, mods: &Path, installed: Option<&Path>) -> Option<String> {
        if !self.has(spec) {
            return Some(format!("This WingVIn's source has no {}.", spec.name));
        }
        let same = |a: &Path, b: &Path| a == b || fs::canonicalize(a).is_ok_and(|a| fs::canonicalize(b).is_ok_and(|b| a == b));
        (self.store.is_none() && installed.is_some_and(|installed| same(mods, installed)))
            .then(|| pengvin_gui::locale::en("To build these mods, pick another Mods folder in Settings: this one belongs to your installed WingVIn.").to_owned())
    }

    fn folder(&self, spec: &Spec) -> PathBuf {
        self.root.join(spec.folder)
    }

    /// The folder cargo writes the library to.
    fn out(&self) -> PathBuf {
        self.target.join(&self.profile)
    }

    /// Builds `spec` with cargo and returns its library. `log` takes cargo's output; without one,
    /// cargo writes to this program's.
    fn cargo(&self, spec: &Spec, log: Option<&Path>) -> Result<PathBuf> {
        ensure!(self.has(spec), "{} is not in this build's source", spec.name);
        let path = search_path();
        if let Some(why) = spec.build_check.and_then(|check| check()) {
            if let Some(log) = log { fs::write(log, &why)?; }
            bail!("{why}");
        }
        if let Some(why) = missing_compiler(spec, &compiler(), &path) {
            bail!(why);
        }
        ensure!(on_path("cargo", &path), "Building {} needs Rust: install Rustup (https://rustup.rs), then try again.", spec.name);
        // Cargo names the dev profile's folder `debug`.
        let profile = if self.profile == "debug" { "dev" } else { self.profile.as_str() };
        let mut cargo = Command::new("cargo");
        cargo
            .current_dir(&self.root)
            .env("PATH", &path)
            .args(["build", "--locked", "--profile", profile, "-p", spec.package])
            .arg("--target-dir")
            .arg(&self.target)
            .stdin(Stdio::null());
        if let Some(log) = log {
            let file = File::create(log).with_context(|| log.display().to_string())?;
            cargo.stdout(file.try_clone()?).stderr(file);
        }
        let status = cargo.status().context("cargo")?;
        if !status.success() {
            let why = log.and_then(build_error).unwrap_or_else(|| format!("cargo {status}"));
            match log {
                Some(log) => bail!("{} did not build: {why}. The build log is {}.", spec.name, log.display()),
                None => bail!("{} did not build: {why}", spec.name),
            }
        }
        let library = self.out().join(spec.artifact);
        ensure!(library.is_file(), "cargo built no {}", library.display());
        Ok(library)
    }

    /// Names the source a build of `spec` comes from: the git objects of its folder and of what it
    /// depends on at the checkout's HEAD, and the CPU it is built for, since `.cargo` builds for
    /// the host's.
    fn key(&self, spec: &Spec) -> Result<String> {
        let mut args = vec!["ls-tree", "HEAD", "--", spec.folder];
        args.extend(spec.depends);
        let listed = git(&self.root, &args)?;
        ensure!(listed.contains(spec.folder), "{} is not in this build's source", spec.name);
        let cpu = cpu(&fs::read_to_string("/proc/cpuinfo").unwrap_or_default());
        Ok(crate::setup::tool::sha1(&[spec.id.as_bytes(), b"\0", listed.as_bytes(), b"\0", cpu.as_bytes()]))
    }

    /// Keeps `library`, with a package's extras from the checkout, in `store` as the build of
    /// `spec` for `key`, in place of any other.
    fn keep(&self, store: &Path, spec: &Spec, key: &str, library: &Path) -> Result<Built> {
        let folder = store.join(spec.id);
        let partial = folder.join(format!(".{key}.partial"));
        let _ = fs::remove_dir_all(&partial);
        fs::create_dir_all(&partial).with_context(|| partial.display().to_string())?;
        fs::copy(library, partial.join(spec.library)).with_context(|| library.display().to_string())?;
        let Form::Package { extras } = spec.form;
        for extra in extras {
            let from = self.folder(spec).join(extra);
            copy_extra(&from, &partial.join(extra), false)?;
        }
        let kept = folder.join(key);
        let _ = fs::remove_dir_all(&kept);
        fs::rename(&partial, &kept).with_context(|| kept.display().to_string())?;
        prune(store, spec, key);
        Ok(Built::kept(spec, kept))
    }

    /// The build of `spec` for this source: the kept one when there is one, else a new build.
    /// `log` takes cargo's output.
    fn build(&self, spec: &Spec, log: Option<&Path>) -> Result<Built> {
        if cfg!(windows) {
            return Ok(Built { library: self.folder(spec).join(spec.library), extras: self.folder(spec) });
        }
        let Some(store) = &self.store else {
            let library = self.cargo(spec, log)?;
            return Ok(Built { library, extras: self.folder(spec) });
        };
        let key = self.key(spec)?;
        if let Some(kept) = kept(store, spec, &key) {
            return Ok(Built::kept(spec, kept));
        }
        let library = self.cargo(spec, log)?;
        self.keep(store, spec, &key, &library)
    }

    /// Puts `built` into the mods folder `mods`, in the state the player left it.
    fn place(&self, spec: &Spec, built: &Built, mods: &Path) -> Result<()> {
        let Form::Package { extras } = spec.form;
        let dest = mods.join(spec.id);
        ensure!(spec.ours(mods), "{} has someone else's {}, so it is left as it is", mods.display(), spec.name);
        fs::create_dir_all(&dest).with_context(|| dest.display().to_string())?;
        let mark = dest.join(MARK);
        fs::write(&mark, "").with_context(|| mark.display().to_string())?;
        copy_over(&built.library, &dest.join(spec.library))?;
        for extra in extras {
            let from = built.extras.join(extra);
            copy_extra(&from, &dest.join(extra), true)?;
        }
        // Last, so a copy that was cut short is still PengVIn's to repair.
        if let Some(placed) = fingerprint(&dest.join(spec.library)) {
            fs::write(&mark, placed).with_context(|| mark.display().to_string())?;
        }
        if spec.on_nightly {
            spec.follow_channel(mods, self.nightly)?;
        }
        Ok(())
    }
}

/// The version the source of `spec` in the checkout `root` declares, which its build carries: its
/// `mod.toml`'s.
pub fn declared(root: &Path, spec: &Spec) -> Option<String> {
    let manifest = fs::read_to_string(root.join(spec.folder).join("mod.toml")).ok()?;
    let version = manifest.parse::<toml::Table>().ok()?.get("version")?.as_str()?.to_owned();
    (!version.is_empty()).then_some(version)
}

/// Whether `latest` is a later version than `installed`: their numbers part by part (`1.10.0`
/// after `1.9.0`), then a release after its pre-releases (`0.13.1` after `0.13.1-alpha`). Neither
/// is later when one doesn't read that way, so nothing offers to update to something older.
pub fn newer(latest: &str, installed: &str) -> bool {
    fn read(version: &str) -> Option<(Vec<u64>, Option<&str>)> {
        let version = version.trim();
        let version = version.strip_prefix('v').unwrap_or(version);
        let version = version.split('+').next()?;
        let (numbers, pre) = match version.split_once('-') {
            Some((numbers, pre)) => (numbers, Some(pre)),
            None => (version, None),
        };
        let numbers = numbers.split('.').map(|part| part.parse().ok()).collect::<Option<Vec<u64>>>()?;
        Some((numbers, pre))
    }
    let (Some((latest, latest_pre)), Some((installed, installed_pre))) = (read(latest), read(installed)) else {
        return false;
    };
    let parts = latest.len().max(installed.len());
    let part = |numbers: &[u64], at: usize| numbers.get(at).copied().unwrap_or(0);
    match (0..parts).map(|at| part(&latest, at).cmp(&part(&installed, at))).find(|order| order.is_ne()) {
        Some(order) => order.is_gt(),
        None => match (latest_pre, installed_pre) {
            (None, Some(_)) => true,
            (Some(latest), Some(installed)) => latest > installed,
            _ => false,
        },
    }
}

/// The folder of the build of `spec` kept in `store` for `key`, when there is one.
fn kept(store: &Path, spec: &Spec, key: &str) -> Option<PathBuf> {
    let folder = store.join(spec.id).join(key);
    folder.join(spec.library).is_file().then_some(folder)
}

/// Removes every build of `spec` kept in `store` but the one for `key`.
fn prune(store: &Path, spec: &Spec, key: &str) {
    for entry in fs::read_dir(store.join(spec.id)).into_iter().flatten().flatten() {
        if entry.file_name() != key {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Removes the builds kept in `store` of mods that are no longer in [`SPECS`].
fn prune_gone(store: &Path) {
    for entry in fs::read_dir(store).into_iter().flatten().flatten() {
        let kept = entry.file_name().to_str().is_some_and(|id| spec(id).is_some());
        if !kept && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Replaces `to` with a copy of `from` by renaming a finished copy over it, so the loader never
/// reads half a file.
fn copy_over(from: &Path, to: &Path) -> Result<()> {
    if let (Ok(a), Ok(b)) = (fs::canonicalize(from), fs::canonicalize(to))
        && a == b
    {
        return Ok(());
    }
    let folder = to.parent().context("the destination's folder")?;
    fs::create_dir_all(folder).with_context(|| folder.display().to_string())?;
    let mut partial = tempfile::NamedTempFile::new_in(folder)?;
    io::copy(&mut File::open(from)?, partial.as_file_mut())?;
    partial.persist(to).with_context(|| to.display().to_string())?;
    Ok(())
}

/// Copies an `extra` entry (regular file or directory tree) from `from` to `to`. Missing sources are ignored.
fn copy_extra(from: &Path, to: &Path, atomic: bool) -> Result<()> {
    let Ok(meta) = fs::symlink_metadata(from) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_file() {
        if atomic {
            copy_over(from, to)?;
        } else {
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).with_context(|| parent.display().to_string())?;
            }
            fs::copy(from, to).with_context(|| from.display().to_string())?;
        }
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir_all(to).with_context(|| to.display().to_string())?;
        for entry in fs::read_dir(from).with_context(|| from.display().to_string())? {
            let entry = entry?;
            let name = entry.file_name();
            if name.to_str().is_some_and(|s| s.starts_with('.')) {
                continue;
            }
            copy_extra(&entry.path(), &to.join(name), atomic)?;
        }
    }
    Ok(())
}

/// Removes an installed `extra` entry (file or directory tree), ignoring `NotFound`.
fn remove_extra(path: &Path) -> Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| path.display().to_string()),
    };
    if meta.is_dir() {
        fs::remove_dir_all(path).with_context(|| path.display().to_string())?;
    } else {
        fs::remove_file(path).with_context(|| path.display().to_string())?;
    }
    Ok(())
}

#[cfg(windows)]
fn same_extra(from: &Path, to: &Path) -> bool {
    let Ok(src_meta) = fs::symlink_metadata(from) else {
        return true;
    };
    if src_meta.file_type().is_symlink() {
        return true;
    }
    if src_meta.is_file() {
        return match fs::metadata(to) {
            Ok(dst_meta) => dst_meta.is_file() && src_meta.len() == dst_meta.len() && fs::read(from).ok() == fs::read(to).ok(),
            Err(_) => false,
        };
    }
    if src_meta.is_dir() {
        if !to.is_dir() {
            return false;
        }
        let Ok(entries) = fs::read_dir(from) else {
            return false;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_str().is_some_and(|s| s.starts_with('.')) {
                continue;
            }
            if !same_extra(&entry.path(), &to.join(name)) {
                return false;
            }
        }
        return true;
    }
    true
}

/// What `pengvin install` does with these mods, built from `source` (the installer's checkout),
/// in each of the mods folders `folders`. Where a mod is switched on, or is there, it gets the
/// build kept for this source; one switched on is built first when none is kept. Where it is
/// switched off and none is kept, its build from other source leaves the folder (its data and
/// switch stay), and the Mods page offers it again. `adopt` is the folder where an installer from
/// before on-demand builds left every mod built at this source: those are kept as they are instead
/// of built again. A package folder PengVIn did not build is left alone, and so is its build of a
/// mod that is no longer in [`SPECS`], whose updates come from the mod catalog. A mod that does not
/// build is reported and left out, and the install stands.
pub fn install(source: &Source, folders: &[PathBuf], adopt: Option<&Path>) {
    let Some(store) = &source.store else { return };
    prune_gone(store);
    for mods in folders {
        follow_channel(mods, source.nightly);
    }
    for spec in &SPECS {
        if !source.has(spec) {
            continue;
        }
        let wanted: Vec<(&Path, bool)> = folders
            .iter()
            .map(|mods| (mods.as_path(), spec.switched_on(mods, source.nightly)))
            .filter(|&(mods, on)| (on || spec.present(mods)) && spec.ours(mods))
            .collect();
        let built = (|| -> Result<Option<Built>> {
            let key = source.key(spec)?;
            if let Some(kept) = kept(store, spec, &key) {
                return Ok(Some(Built::kept(spec, kept)));
            }
            if let Some(library) = adopt.map(|folder| folder.join(spec.artifact)).filter(|library| library.is_file()) {
                return source.keep(store, spec, &key, &library).map(Some);
            }
            if !wanted.iter().any(|&(_, on)| on) {
                prune(store, spec, &key);
                return Ok(None);
            }
            println!("==> Building {}, which is switched on", spec.name);
            let logs = paths::cache_home().join("mod-builds");
            fs::create_dir_all(&logs)?;
            let library = source.cargo(spec, Some(&logs.join(format!("{}.log", spec.id))))?;
            source.keep(store, spec, &key, &library).map(Some)
        })();
        let built = match built {
            Ok(built) => built,
            Err(why) => {
                eprintln!("pengvin: {} was not installed: {why:#}", spec.name);
                continue;
            }
        };
        for (mods, _) in wanted {
            let done = match &built {
                Some(built) => source.place(spec, built, mods).map(|()| println!("installed {} in {}", spec.name, mods.display())),
                None => spec.remove(mods),
            };
            if let Err(why) = done {
                eprintln!("pengvin: {} in {}: {why:#}", spec.name, mods.display());
            }
        }
    }
}

/// What `install` does elsewhere, on Windows at every start, from the ready-made mods of the package: a mod that is
/// switched on, or is in the mods folder `mods`, gets the package's build, so the ones on by default are there from the
/// first start and an update of the package reaches the copies in use. The mods folder beside the program gets every
/// one of them once, switched off: one the player takes out stays out.
#[cfg(windows)]
pub fn install_ready(mods: &Path) {
    let Ok(source) = Source::of_running() else { return };
    install_ready_from(&source, mods, mods == paths::mods());
}

#[cfg(windows)]
fn install_ready_from(source: &Source, mods: &Path, fill: bool) {
    let list = mods.join(STOCKED);
    let mut stocked: Vec<String> = fs::read_to_string(&list).unwrap_or_default().lines().map(str::to_owned).collect();
    let before = stocked.len();
    for spec in &SPECS {
        let first = fill && !stocked.iter().any(|id| id == spec.id);
        if !source.has(spec) || !(first || spec.switched_on(mods, source.nightly) || spec.present(mods)) || !spec.ours(mods) {
            continue;
        }
        if first {
            stocked.push(spec.id.to_owned());
        }
        let Form::Package { extras } = spec.form;
        let (from, to) = (source.folder(spec), mods.join(spec.id));
        if std::iter::once(spec.library).chain(extras.iter().copied()).all(|file| same_extra(&from.join(file), &to.join(file))) {
            continue;
        }
        let placed = source.build(spec, None).and_then(|built| source.place(spec, &built, mods));
        match placed {
            Ok(()) => tracing::info!(id = spec.id, "mods: the package's build put in the mods folder"),
            Err(why) => tracing::warn!(id = spec.id, "mods: the package's build could not be put in the mods folder: {why:#}"),
        }
    }
    if stocked.len() != before
        && let Err(why) = fs::create_dir_all(mods.join(".pengvin")).and_then(|()| fs::write(&list, stocked.join("\n")))
    {
        tracing::warn!("mods: the list of built-in mods put in the mods folder could not be written: {why}");
    }
}

/// What the Mods page does when a player switches on a mod that is not in the mods folder `mods`:
/// builds `spec` from this program's source and puts it there, switched off.
pub fn build_for_running(spec: &Spec, mods: &Path) -> Result<()> {
    let source = Source::of_running()?;
    if let Some(why) = source.refuses(spec, mods) {
        bail!(why);
    }
    let _lock = if source.store.is_some() { Some(lock()?) } else { None };
    let logs = paths::cache_home().join("mod-builds");
    fs::create_dir_all(&logs).with_context(|| logs.display().to_string())?;
    let built = source.build(spec, Some(&logs.join(format!("{}.log", spec.id))))?;
    source.place(spec, &built, mods)
}

/// Takes the installer's lock, held while the file is open: neither builds into the shared target
/// folder while the other does, and nothing removes from it meanwhile.
pub(crate) fn lock() -> Result<File> {
    let home = paths::data_home();
    fs::create_dir_all(&home).with_context(|| home.display().to_string())?;
    let path = home.join("update.lock");
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path).with_context(|| path.display().to_string())?; // Windows locks no file opened only to append
    // SAFETY: the descriptor is open for as long as `file` lives; the lock goes with it.
    #[cfg(unix)]
    let taken = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    #[cfg(windows)]
    let taken = file.try_lock().is_ok();
    ensure!(taken, "An update is running. Try again when it finishes.");
    Ok(file)
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let mut git = Command::new("git");
    git.arg("-C").arg(root).args(args);
    crate::setup::tool::output(git).map_err(anyhow::Error::msg)
}

/// PATH with rustup's folder in front, as install.sh has it: a launcher started from the
/// application menu often has a PATH without it.
pub(crate) fn search_path() -> OsString {
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .unwrap_or_else(|| paths::home().join(".cargo"));
    let mut folders = vec![cargo_home.join("bin")];
    if let Some(path) = std::env::var_os("PATH") {
        folders.extend(std::env::split_paths(&path));
    }
    std::env::join_paths(folders).unwrap_or_default()
}

/// The C++ compiler a build runs: `CXX`'s program, else `c++`.
fn compiler() -> String {
    std::env::var("CXX").ok().and_then(|cxx| cxx.split_whitespace().next().map(str::to_owned)).unwrap_or_else(|| "c++".to_owned())
}

/// Why `spec` can't be built without the C++ compiler `cxx`, when it needs one and `path` lacks it.
fn missing_compiler(spec: &Spec, cxx: &str, path: &OsString) -> Option<String> {
    (spec.cxx && !on_path(cxx, path)).then(|| format!("{} needs a C++ compiler: install GCC's (g++), then try again.", spec.name))
}

fn on_path(program: &str, path: &OsString) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    std::env::split_paths(path).any(|folder| folder.join(program).is_file())
}

/// The line of a cargo log that says what failed.
pub(crate) fn build_error(log: &Path) -> Option<String> {
    let text = fs::read(log).ok()?;
    let text = String::from_utf8_lossy(&text);
    let error = text.lines().find(|line| line.starts_with("error"));
    let cause = match error {
        // Cargo names only the script here.
        Some(line) if line.starts_with("error: failed to run custom build command") => script_error(&text).or(error),
        Some(_) => error,
        None => text.lines().rev().find(|line| !line.trim().is_empty()),
    };
    cause.map(|line| line.trim().to_owned())
}

/// What the C or C++ compiler of a failed build script said, else what the script did.
fn script_error(text: &str) -> Option<&str> {
    // Cargo shows a compiler's output as warnings of the package: `warning: vise@0.2.3: a.cpp:1:10: fatal error: ...`.
    let compiler = text.lines().find_map(|line| {
        let (package, said) = line.strip_prefix("warning: ")?.split_once(": ")?;
        (package.contains('@') && said.contains("error: ")).then_some(said)
    });
    compiler.or_else(|| {
        let mut said = text
            .lines()
            .map(str::trim)
            .skip_while(|line| *line != "--- stderr")
            .skip(1)
            .filter(|line| !line.is_empty());
        let first = said.next()?;
        // A panic's message is on the line after its place.
        if first.starts_with("thread '") { said.next() } else { Some(first) }
    })
}

/// The model and features of the first CPU in `cpuinfo`, which a native build depends on.
fn cpu(cpuinfo: &str) -> String {
    let first = cpuinfo.split("\n\n").next().unwrap_or_default();
    first
        .lines()
        .filter(|line| line.starts_with("model name") || line.starts_with("flags"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use pengvin_runtime::mods::save_enabled_override;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> Option<String> {
        fs::read_to_string(path).ok()
    }

    /// A checkout with the crates of `ids`, committed, as a source whose builds `store` keeps,
    /// and two mods folders.
    struct Checkout {
        home: tempfile::TempDir,
        source: Source,
        store: PathBuf,
        mods: PathBuf,
        other: PathBuf,
    }

    impl Checkout {
        fn new(ids: &[&str]) -> Self {
            let home = tempfile::tempdir().unwrap();
            let root = home.path().join("build");
            for id in ids {
                let s = spec(id).unwrap();
                let folder = root.join(s.folder);
                write(&folder.join("Cargo.toml"), "[package]\n");
                write(&folder.join(s.library), "built\n");
                write(&folder.join("mod.toml"), "id\n");
            }
            write(&root.join("Cargo.lock"), "lock\n");
            let checkout = Self {
                store: home.path().join("mod-builds"),
                mods: home.path().join("mods"),
                other: home.path().join("other-mods"),
                source: Source {
                    root,
                    target: home.path().join("target"),
                    profile: "release".to_owned(),
                    store: Some(home.path().join("mod-builds")),
                    nightly: false,
                },
                home,
            };
            checkout.git(&["init", "-q"]);
            checkout.commit();
            checkout
        }

        fn git(&self, args: &[&str]) {
            let status = Command::new("git")
                .arg("-C")
                .arg(&self.source.root)
                // Git commits only with an author, which a machine may not have set.
                .args(["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false"])
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }

        fn commit(&self) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", "source"]);
        }

        /// Changes the source of `id`, so its key changes.
        fn change(&self, id: &str) {
            write(&self.source.root.join(spec(id).unwrap().folder).join("src.rs"), "changed\n");
            self.commit();
        }

        fn install(&self, adopt: Option<&Path>) {
            install(&self.source, &[self.mods.clone(), self.other.clone()], adopt);
        }

        /// The kept builds of `id`.
        fn kept(&self, id: &str) -> Vec<PathBuf> {
            fs::read_dir(self.store.join(id))
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .collect()
        }
    }

    #[test]
    fn another_build_put_over_pengvins_is_left_alone_until_it_is_taken_out() {
        let vw = spec("villain-wear").unwrap();
        let checkout = Checkout::new(&["villain-wear"]);
        let adopt = checkout.home.path().join("old-target");
        write(&adopt.join(vw.artifact), "PengVIn's build");
        save_enabled_override(&checkout.mods, "villain-wear", true).unwrap();
        checkout.install(Some(&adopt));
        let folder = checkout.mods.join("villain-wear");
        assert!(folder.join(MARK).is_file() && vw.ours(&checkout.mods));

        // An installer that copies its files over and knows nothing of the mark.
        write(&folder.join(vw.library), "their build");
        checkout.install(None);
        assert!(!vw.ours(&checkout.mods));
        assert_eq!(read(&folder.join(vw.library)).as_deref(), Some("their build"));

        // Taken out, PengVIn's comes back.
        fs::remove_dir_all(&folder).unwrap();
        checkout.install(None);
        assert_eq!(read(&folder.join(vw.library)).as_deref(), Some("PengVIn's build"));

        // A mark from before it named the build.
        write(&folder.join(MARK), "");
        assert!(vw.ours(&checkout.mods));
    }

    #[test]
    fn a_package_pengvin_did_not_build_is_neither_replaced_nor_removed() {
        let vw = spec("villain-wear").unwrap();
        let lib = vw.library;
        let checkout = Checkout::new(&["villain-wear"]);
        let adopt = checkout.home.path().join("old-target");
        write(&adopt.join(vw.artifact), "PengVIn's build");
        // A player's own build, switched on, beside a folder that wants PengVIn's.
        let theirs = checkout.mods.join("villain-wear");
        write(&theirs.join(lib), "their build");
        write(&theirs.join("mod.toml"), "theirs\n");
        save_enabled_override(&checkout.mods, "villain-wear", true).unwrap();
        save_enabled_override(&checkout.other, "villain-wear", true).unwrap();

        checkout.install(Some(&adopt));

        assert_eq!(read(&theirs.join(lib)).as_deref(), Some("their build"));
        assert_eq!(read(&theirs.join("mod.toml")).as_deref(), Some("theirs\n"));
        assert!(!theirs.join(MARK).exists());
        assert_eq!(read(&checkout.other.join("villain-wear").join(lib)).as_deref(), Some("PengVIn's build"));
        let source = &checkout.source;
        let built = Built::kept(vw, checkout.kept("villain-wear").remove(0));
        assert!(source.place(vw, &built, &checkout.mods).is_err(), "nor by the Mods page");

        // Switched off, with no build kept for the source it is at now.
        save_enabled_override(&checkout.mods, "villain-wear", false).unwrap();
        save_enabled_override(&checkout.other, "villain-wear", false).unwrap();
        checkout.change("villain-wear");
        checkout.install(None);

        assert_eq!(read(&theirs.join(lib)).as_deref(), Some("their build"));
        assert_eq!(read(&theirs.join("mod.toml")).as_deref(), Some("theirs\n"));
        assert!(!checkout.other.join("villain-wear").exists(), "PengVIn's own build leaves");
    }

    #[test]
    fn recursive_package_extras_copy_compare_and_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let dst = tmp.path().join("dst");
        write(&src.join("scripts/lib/ui.luau"), "return {}\n");
        write(&src.join("profiles/1.0.2.1.json"), "{}\n");
        write(&src.join("mod.toml"), "name = \"VISE\"\n");

        copy_extra(&src.join("scripts"), &dst.join("scripts"), true).unwrap();
        copy_extra(&src.join("profiles"), &dst.join("profiles"), true).unwrap();
        copy_extra(&src.join("mod.toml"), &dst.join("mod.toml"), true).unwrap();

        assert_eq!(read(&dst.join("scripts/lib/ui.luau")).as_deref(), Some("return {}\n"));
        assert_eq!(read(&dst.join("profiles/1.0.2.1.json")).as_deref(), Some("{}\n"));
        #[cfg(windows)]
        {
            assert!(same_extra(&src.join("scripts"), &dst.join("scripts")));
            write(&dst.join("scripts/lib/ui.luau"), "changed\n");
            assert!(!same_extra(&src.join("scripts"), &dst.join("scripts")));
        }

        remove_extra(&dst.join("scripts")).unwrap();
        assert!(!dst.join("scripts").exists());
    }

    #[test]
    #[cfg(windows)]
    fn the_mods_folder_gets_each_built_in_mod_once() {
        let home = tempfile::tempdir().unwrap();
        let (root, mods) = (home.path().join("built-in"), home.path().join("mods"));
        let source = Source { target: root.clone(), root, profile: String::new(), store: None, nightly: false };
        let Form::Package { extras } = SPECS[0].form;
        for file in std::iter::once(SPECS[0].library).chain(extras.iter().copied()) {
            write(&source.folder(&SPECS[0]).join(file), "enabled = false\n");
        }

        install_ready_from(&source, &mods, false);
        assert!(!SPECS[0].present(&mods), "a folder of the player's own is left as it is");
        install_ready_from(&source, &mods, true);
        assert!(SPECS[0].present(&mods) && !SPECS[0].switched_on(&mods, false));

        fs::remove_dir_all(mods.join(SPECS[0].id)).unwrap();
        install_ready_from(&source, &mods, true);
        assert!(!SPECS[0].present(&mods), "one the player took out stays out");
    }
}
