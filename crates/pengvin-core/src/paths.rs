use std::fmt;
use std::ops::Deref;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};

#[cfg(not(windows))]
const NAME: &str = "WingVIn";

#[cfg(not(windows))]
pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// Windows portable builds keep their root stable across Explorer, shortcuts,
/// command shells and title processes that change their current directory.
#[cfg(windows)]
pub fn home() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let exe = std::env::current_exe().expect("locating PengVIn on Windows");
        exe.parent().expect("directory containing PengVIn").to_owned()
    }).clone()
}

#[cfg(windows)]
pub fn temporary() -> PathBuf {
    home().join("temp")
}

/// Only redirect the process environment. The caller's environment and
/// Windows profile are untouched. Called once at startup before any threads.
#[cfg(windows)]
pub fn prepare_portable() -> std::io::Result<()> {
    std::env::set_current_dir(home())?;
    let temp = temporary();
    std::fs::create_dir_all(&temp)?;
    // The folder may be there while Windows refuses files in it (a copy under Program Files)
    let probe = home().join(format!(".write-{}", std::process::id()));
    std::fs::write(&probe, b"")?;
    let _ = std::fs::remove_file(&probe);
    for name in ["TMP", "TEMP", "TMPDIR"] {
        // SAFETY: Windows supports this and no worker threads have started.
        unsafe { std::env::set_var(name, &temp) };
    }
    Ok(())
}

#[cfg(not(windows))]
fn xdg(variable: &str, fallback: &str) -> PathBuf {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|base| base.is_absolute())
        .unwrap_or_else(|| home().join(fallback))
        .join(NAME)
}

pub fn config_home() -> PathBuf {
    #[cfg(not(windows))]
    { xdg("XDG_CONFIG_HOME", ".config") }
    #[cfg(windows)]
    { home() }
}

pub fn data_home() -> PathBuf {
    #[cfg(not(windows))]
    { xdg("XDG_DATA_HOME", ".local/share") }
    #[cfg(windows)]
    { home() }
}

pub fn mods() -> PathBuf {
    data_home().join("mods")
}

/// Where the title's photo mode saves its photos.
pub fn photos() -> PathBuf {
    data_home().join("photos")
}

/// The resolved cache location that the launcher passes to Windows workers.
#[cfg(windows)]
pub const WINDOWS_CACHE_ENV: &str = "LX_AMD_CACHE_HOME";

pub fn cache_home() -> PathBuf {
    #[cfg(not(windows))]
    { xdg("XDG_CACHE_HOME", ".cache") }
    #[cfg(windows)]
    {
        std::env::var_os(WINDOWS_CACHE_ENV)
            .map(PathBuf::from)
            .filter(|base| base.is_absolute())
            .unwrap_or_else(|| home().join("cache"))
    }
}

pub fn state_home() -> PathBuf {
    #[cfg(not(windows))]
    { xdg("XDG_STATE_HOME", ".local/state") }
    #[cfg(windows)]
    { home().join("state") }
}

pub fn logs_home() -> PathBuf {
    #[cfg(not(windows))]
    { state_home().join("runs") }
    #[cfg(windows)]
    { home().join("logs") }
}

pub fn config_file() -> PathBuf {
    config_home().join("config.toml")
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Place(PathBuf);

impl Place {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let expanded = match path.strip_prefix("~") {
            Ok(rest) => home().join(rest),
            #[cfg(windows)]
            Err(_) if path.is_relative() => home().join(path),
            Err(_) => path,
        };
        Self(std::path::absolute(&expanded).unwrap_or(expanded))
    }
}

impl Deref for Place {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Place {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl From<Place> for PathBuf {
    fn from(place: Place) -> Self {
        place.0
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.display().fmt(f)
    }
}

impl<'de> Deserialize<'de> for Place {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        PathBuf::deserialize(deserializer).map(Self::new)
    }
}

pub fn configured(key: &str) -> Option<PathBuf> {
    let text = std::fs::read_to_string(config_file()).ok()?;
    let mut at = &toml::Value::Table(text.parse().ok()?);
    for part in key.split('.') {
        at = at.get(part)?;
    }
    let path = Place::new(at.as_str()?);
    #[cfg(windows)]
    if key.starts_with("paths.") && !path.starts_with(home()) {
        return None;
    }
    Some(path.into())
}
