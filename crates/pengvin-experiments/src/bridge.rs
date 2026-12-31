//! The bridge to AMD Ray Regeneration. A build only takes one made from the sources in its own commit, so the bridge
//! installed on this PC serves some builds and the others need their own.

use crate::{
    cache, compiler,
    executor::{Build, cancellable},
    model,
    sandbox::{self, Profile},
    storage,
};
use anyhow::{Context, Result};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tokio::sync::watch;

/// Where a build looks for it among the dependencies.
pub(crate) const FOLDER: &str = "rr";

fn root() -> PathBuf {
    storage::cache().join("bridges")
}

/// Asks the build itself whether it takes the bridge in `folder`.
async fn takes(build: &Build, folder: &Path, profile: &Profile, cancel: &mut watch::Receiver<bool>) -> Result<bool> {
    let mut check = sandbox::bridge(&build.binary, folder, None, profile)?;
    let output = cancellable(cancel, tokio::time::timeout(Duration::from_secs(30), check.output()))
        .await?
        .context("The build did not say which AMD Ray Regeneration it takes")??;
    Ok(String::from_utf8_lossy(&output.stdout).lines().any(|line| {
        line.strip_prefix(sandbox::BRIDGE_STEP).is_some_and(|state| state.trim() == "current")
    }))
}

/// The one installed or kept from an earlier test, if the build takes any of them.
pub(crate) async fn find(build: &Build, profile: &Profile, cancel: &mut watch::Receiver<bool>) -> Result<Option<PathBuf>> {
    let installed = profile.deps.join(FOLDER);
    if takes(build, &installed, profile, cancel).await? {
        return Ok(Some(installed));
    }
    for folder in cache::by_use(&root()) {
        if takes(build, &folder, profile, cancel).await? {
            let _ = File::open(&folder).and_then(|f| f.set_modified(SystemTime::now()));
            return Ok(Some(folder));
        }
    }
    Ok(None)
}

/// Fetches what a bridge is built from beside its sources, each file checked against its hash in this launcher.
pub(crate) async fn download(cancel: &mut watch::Receiver<bool>) -> Result<PathBuf> {
    let folder = root().join("downloads");
    storage::folder(&folder)?;
    let command = sandbox::bridge_downloads(&folder)?;
    compiler::run(command, &folder, cancel, Duration::from_secs(900), None::<fn(u64)>).await?;
    Ok(folder)
}

/// Has the build install its own bridge, in a sandbox without network.
pub(crate) async fn build(
    build: &Build,
    downloads: &Path,
    profile: &Profile,
    cancel: &mut watch::Receiver<bool>,
) -> Result<PathBuf> {
    let draft = tempfile::tempdir_in(root())?;
    let command = sandbox::bridge(&build.binary, draft.path(), Some(downloads), profile)?;
    compiler::run(command, draft.path(), cancel, Duration::from_secs(1800), None::<fn(u64)>).await?;
    for file in fs::read_dir(draft.path())? {
        File::open(file?.path())?.sync_all()?;
    }
    let folder = root().join(model::digest(build.revision.as_bytes()));
    if folder.exists() {
        fs::remove_dir_all(&folder)?;
    }
    fs::rename(draft.path(), &folder)?;
    cache::keep_latest(&root(), &[]);
    Ok(folder)
}
