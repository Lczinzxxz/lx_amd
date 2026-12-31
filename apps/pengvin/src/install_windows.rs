//! Windows: what `install.rs` is to the rest of the program. There is no building and no installing: the program is
//! a folder, and an update is its new files from the project's page on the Radicle network (`pengvin-update`), read
//! over HTTPS, so that nobody needs Radicle. `update.toml` beside the program can name another place. Settings, saves,
//! mods and caches are never part of an update.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use pengvin_core::paths;
use pengvin_update::{Fetch as Remote, List, Source};

use crate::revision;
use crate::run::Reporter;
use crate::run::failure::Failure;

/// The running program's files were replaced: what runs is no longer what is installed, until a restart.
static REPLACED: AtomicBool = AtomicBool::new(false);

pub(crate) fn versions() -> PathBuf {
    paths::home().join("versions")
}

pub fn current() -> PathBuf {
    paths::home()
}

#[derive(clap::Args)]
pub struct Args {
    #[arg(long, value_name = "FOLDER", hide = true)]
    pub source: Option<PathBuf>,
    #[arg(long, hide = true)]
    staged: bool,
    #[arg(long, value_name = "FOLDER", hide = true)]
    pub kerosene: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub commit: String,
    pub exe: PathBuf,
    pub channel: Channel,
}

/// A locally built LX launcher uses its own executable instead of WingVIn's update channel.
pub(crate) fn local_launcher() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.file_name().map(|name| name != pengvin_update::PROGRAM))
        .unwrap_or(true)
}

pub fn installed() -> Option<Installed> {
    if local_launcher() {
        return Some(Installed {
            commit: short(revision::COMMIT).to_owned(),
            exe: std::env::current_exe().ok()?,
            channel: Channel::Stable,
        });
    }
    let root = paths::home();
    let exe = root.join(pengvin_update::PROGRAM);
    let list = pengvin_update::installed(&root);
    let channel = if list.as_ref().is_some_and(|list| list.nightly) { Channel::Unstable } else { Channel::Stable };
    let commit = list.map_or_else(|| short(revision::COMMIT).to_owned(), |list| list.version);
    exe.is_file().then_some(Installed { commit, exe, channel })
}

/// Whether this process is a stable release, rather than a nightly.
pub fn stable_release() -> bool {
    runs_installed() && !runs_nightly()
}

pub fn runs_nightly() -> bool {
    installed().is_some_and(|installed| installed.channel == Channel::Unstable)
}

pub fn runs_installed() -> bool {
    !REPLACED.load(Ordering::Relaxed) && installed().is_some()
}

pub(crate) fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

pub fn install(args: &Args) -> Result<Installed, Failure> {
    let _ = (&args.source, args.staged, &args.kerosene);
    Err(Failure::Requirement("There is nothing to install: WingVIn runs from its own folder".into()))
}

/// An update cut off while its files were being moved is finished, and settings an older build could not read
/// come back. Run once when the launcher starts, before anything else uses the folder.
pub fn at_start() {
    if local_launcher() { return; }
    let root = paths::home();
    // Another launcher may be moving the same files right now; then it finishes them.
    let lock = pengvin_update::staged(&root).then(crate::mod_builds::lock);
    if let Some(Err(why)) = &lock {
        tracing::warn!(%why, "update: another launcher is at it");
        return;
    }
    match pengvin_update::finish(&root) {
        Ok(true) => tracing::info!("update: a move that was cut off is finished"),
        Ok(false) => {}
        Err(why) => tracing::warn!(%why, "update: could not be finished"),
    }
    if let Err(failure) = crate::settings::aside::bring_back(&paths::config_file()) {
        tracing::warn!(why = %failure.message(), "update: kept settings could not be brought back");
    }
}

pub fn roll_back(failed: &Path) -> bool {
    let root = paths::home();
    if failed != root.join(pengvin_update::PROGRAM) || pengvin_update::go_back(&root).is_err() {
        return false;
    }
    true
}

pub fn from_host(command: &str) -> String {
    command.to_owned()
}

/// The Start menu is left alone: the program is a folder that can be moved or deleted.
pub fn has_shortcut() -> bool {
    false
}

pub fn add_shortcut() -> Result<(), Failure> {
    Err(Failure::Requirement("Not available on Windows".into()))
}

pub fn remove_shortcut() -> Result<(), Failure> {
    Ok(())
}

// The types below are the same as in `install.rs`: the launcher's preferences store them.

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Unstable,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Host {
    #[default]
    Radicle,
    GitHub,
    GitLab,
    Custom,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fetch {
    #[default]
    Git,
    Gh,
    Custom,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UpdateSource {
    pub host: Host,
    pub address: String,
    pub fetch: Fetch,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    pub commit: String,
    pub date: String,
    pub subject: String,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub commit: String,
    pub notes: String,
    /// Every package offered is signed by us and follows the one installed.
    pub installed_in_history: bool,
    pub lx_release: Option<pengvin_update::lx::Release>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Releases {
    pub offer: Option<Offer>,
    pub installed_notes: String,
    pub previous: Vec<Build>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Updated {
    Already(String),
    To(String),
}

/// A version's changes as the launcher shows them, one point each.
fn listed(notes: &[String]) -> String {
    notes.iter().map(|note| format!("• {note}")).collect::<Vec<_>>().join("\n")
}

/// The first of `sources` with a version newer than the installed one, else the first that has any, with its place in
/// the row. `None` where there is no place for updates, or none has one yet.
fn offered(channel: Channel, sources: &[Source]) -> Result<Option<(usize, Remote, List)>, Failure> {
    let key = pengvin_update::key().ok_or_else(|| Failure::Source("This build has no update key".into()))?;
    let (nightly, installed) = (channel == Channel::Unstable, pengvin_update::installed(&paths::home()));
    let (mut found, mut failed) = (None, None);
    for (at, source) in sources.iter().enumerate() {
        match Remote::new(source.clone()).and_then(|remote| remote.map(|remote| remote.newest(&key, nightly)).transpose()) {
            Ok(Some((remote, list))) => {
                if pengvin_update::replaces(&list, installed.as_ref(), nightly) {
                    return Ok(Some((at, remote, list)));
                }
                found = found.or(Some((at, remote, list)));
            }
            Ok(None) => {}
            Err(why) => {
                tracing::info!(at, why, "updates: this place did not answer");
                failed = failed.or(Some(why));
            }
        }
    }
    match (found, failed) {
        (None, Some(why)) => Err(Failure::Fetch(why)),
        (found, _) => Ok(found),
    }
}

/// As [`available`], while the player does other things.
pub fn available_quietly(channel: Channel, source: &UpdateSource, _ended: impl Fn() -> bool + Sync) -> Result<Releases, Failure> {
    available(channel, source, true)
}

/// Windows has no Distrobox.
pub fn distrobox_command(_command: &str) -> Option<String> {
    None
}

pub fn available(channel: Channel, _source: &UpdateSource, _refresh: bool) -> Result<Releases, Failure> {
    if local_launcher() {
        let offer = pengvin_update::lx::available(pengvin_core::LX_AMD_VERSION)
            .map_err(Failure::Fetch)?
            .map(|release| Offer {
                commit: release.version.clone(),
                notes: release.notes.clone(),
                installed_in_history: false,
                lx_release: Some(release),
            });
        return Ok(Releases { offer, installed_notes: String::new(), previous: Vec::new() });
    }
    // No place for updates, or an empty one, is not an error to show at each start.
    let list = offered(channel, &Source::configured(&paths::home()).map_err(Failure::Config)?)?.map(|(_, _, list)| list);
    let root = paths::home();
    let installed = pengvin_update::installed(&root);
    let offer = list
        .filter(|list| pengvin_update::replaces(list, installed.as_ref(), channel == Channel::Unstable))
        .map(|list| Offer { commit: list.version.clone(), notes: listed(&list.notes), installed_in_history: true, lx_release: None });
    let previous = pengvin_update::previous(&root)
        .map(|l| Build { commit: l.version.clone(), date: String::new(), subject: l.version.clone(), notes: listed(&l.notes) })
        .into_iter()
        .collect();
    Ok(Releases { offer, installed_notes: installed.map_or_else(String::new, |l| listed(&l.notes)), previous })
}

/// A line the Updates page reads (`gui/updates.rs`).
fn step(reporter: &Reporter, line: &str) {
    if reporter.listens() {
        reporter.output(format!("::pengvin::{line}\n").as_bytes());
    }
}

pub fn download_lx(release: &pengvin_update::lx::Release, reporter: &Reporter) -> Result<PathBuf, Failure> {
    step(reporter, "download");
    let mut last = 0;
    release.download(&paths::temporary().join("lx-updates"), |received, total| {
        if received.saturating_sub(last) >= 1 << 20 || received == total {
            last = received;
            step(reporter, &format!("download {received} {total}"));
        }
        !crate::run::child::stopped()
    }).map_err(Failure::Fetch)
}

pub fn update(
    reporter: &Reporter,
    channel: Channel,
    _source: &UpdateSource,
    restore: Option<&str>,
    _clean_builds: bool,
) -> Result<Updated, Failure> {
    if local_launcher() {
        return Err(Failure::Requirement("This LX AMD build is updated from its own source.".into()));
    }
    let _lock = crate::mod_builds::lock().map_err(|why| Failure::Locked(why.to_string()))?;
    let root = paths::home();
    if let Some(version) = restore {
        if pengvin_update::previous(&root).is_none_or(|l| l.version != version) {
            return Err(Failure::Source("That build is not kept any more".into()));
        }
        step(reporter, "install");
        pengvin_update::go_back(&root).map_err(Failure::Build)?;
    } else {
        step(reporter, "sync");
        let sources = Source::configured(&root).map_err(Failure::Config)?;
        let (mut from, mut broken) = (0, None);
        loop {
            let (at, remote, list) = match offered(channel, &sources[from..]) {
                Ok(Some(offer)) => offer,
                Ok(None) => return Err(broken.unwrap_or_else(|| Failure::Fetch("There are no updates to get yet: WingVIn's project was not found".into()))),
                Err(why) => return Err(broken.unwrap_or(why)),
            };
            if !pengvin_update::replaces(&list, pengvin_update::installed(&root).as_ref(), channel == Channel::Unstable) {
                return broken.map_or(Ok(Updated::Already(list.version)), Err);
            }
            step(reporter, &format!("verify {}", list.version));
            reporter.note(&format!("update: downloading {}", list.version));
            let mut shown = u64::MAX;
            let got = pengvin_update::install(
                &root,
                &remote,
                &list,
                &mut |done, all| {
                    // Once per percent, not once per read.
                    let percent = done * 100 / all.max(1);
                    if percent != shown {
                        shown = percent;
                        step(reporter, &format!("download {done} {all}"));
                    }
                },
                &crate::run::child::stopped,
            );
            let Err(why) = got else { break };
            from += at + 1;
            if crate::run::child::stopped() || from >= sources.len() {
                return Err(broken.unwrap_or(Failure::Fetch(why)));
            }
            // The next place has the same signed parts.
            reporter.note(&format!("update: {why}; asking the next place"));
            broken = broken.or(Some(Failure::Fetch(why)));
        }
        step(reporter, "install");
    }
    REPLACED.store(true, Ordering::Relaxed);
    let current = installed().ok_or_else(|| Failure::Build("No installed build found".into()))?;
    fit_config(reporter, &current.exe);
    Ok(Updated::To(current.commit))
}

/// As `install.rs`: settings the new build does not know are set aside, so that it starts.
fn fit_config(reporter: &Reporter, exe: &Path) {
    let config = paths::config_file();
    match crate::settings::aside::fit(&config, |text| refusal(exe, text)) {
        Ok(keys) if keys.is_empty() => {}
        Ok(keys) => reporter.note(&format!(
            "update: kept in {} for a build that has them: {}",
            crate::settings::aside::file(&config).display(),
            keys.join(", ")
        )),
        Err(failure) => reporter.note(&format!("update: config.toml stays as it was: {failure}")),
    }
}

fn refusal(exe: &Path, text: &str) -> Result<Option<usize>, String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
    let file = folder.path().join("config.toml");
    std::fs::write(&file, text).map_err(|error| error.to_string())?;
    let profiles = toml::from_str::<toml::Table>(text)
        .ok()
        .and_then(|table| table.get("profile")?.as_table().map(|profiles| profiles.keys().cloned().collect::<Vec<_>>()))
        .unwrap_or_default();
    let mut profile = "pengvin-probe".to_owned();
    while profiles.contains(&profile) {
        profile.push('_');
    }
    // What it says goes to a file, so a full pipe cannot stop it while it is waited for.
    let errors = folder.path().join("said.txt");
    let mut child = std::process::Command::new(exe)
        .args(["census", "--config"])
        .arg(&file)
        .args(["--profile", &profile])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&errors).map_err(|error| error.to_string())?)
        .spawn()
        .map_err(|error| error.to_string())?;
    let started = std::time::Instant::now();
    while child.try_wait().map_err(|error| error.to_string())?.is_none() {
        if started.elapsed() > std::time::Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("the new build did not answer".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let mut said = Vec::new();
    std::fs::File::open(&errors).and_then(|mut f| f.read_to_end(&mut said)).map_err(|error| error.to_string())?;
    let said = String::from_utf8_lossy(&said);
    if said.contains(&format!("no profile {profile}:")) {
        return Ok(None);
    }
    let place = said.split_once("TOML parse error at line ").and_then(|(_, rest)| {
        let (line, rest) = rest.split_once(", column ")?;
        let column: String = rest.chars().take_while(char::is_ascii_digit).collect();
        Some((line.parse().ok()?, column.parse().ok()?))
    });
    place
        .and_then(|(line, column)| offset(text, line, column))
        .map(Some)
        .ok_or_else(|| format!("{} {}", exe.display(), said.lines().last().unwrap_or("said nothing").trim()))
}

fn offset(text: &str, line: usize, column: usize) -> Option<usize> {
    let start = match line.checked_sub(2) {
        None => 0,
        Some(before) => text.match_indices('\n').nth(before)?.0 + 1,
    };
    let mut chars = text.get(start..)?.char_indices().map(|(at, _)| start + at);
    chars.nth(column.checked_sub(1)?)
}

/// Adding to Steam edits Steam's files as Linux keeps them; the launcher does not offer it on Windows.
pub mod steam {
    use std::path::Path;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Target {
        Launcher,
        Title,
    }

    pub struct Shortcut;

    impl Shortcut {
        pub fn new(_: Target, _: &Path, _: Option<&str>, _: Option<&Path>) -> anyhow::Result<Self> {
            anyhow::bail!("Not available on Windows")
        }

        pub fn add(&self) -> anyhow::Result<()> {
            anyhow::bail!("Not available on Windows")
        }
    }
}
