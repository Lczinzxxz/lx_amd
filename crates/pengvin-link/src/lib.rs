use anyhow::{Context, Result};
pub use iroh::{self, SecretKey};
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::{fs, io::Write, path::Path};

use iroh::{
    Endpoint,
    address_lookup::{DnsAddressLookup, PkarrResolver},
    endpoint::presets,
};

mod access;
pub mod diagnostics;

pub use access::Access;

pub async fn anonymous() -> Result<Endpoint> {
    Access::check()?;
    Ok(Endpoint::builder(presets::N0)
        .clear_address_lookup()
        .address_lookup(PkarrResolver::n0_dns())
        .address_lookup(DnsAddressLookup::n0_dns())
        .bind()
        .await?)
}

pub fn hosts() -> impl Iterator<Item = iroh::EndpointId> {
    include_str!("../hosts")
        .lines()
        .filter_map(|s| s.split_whitespace().next())
        .map(|s| s.parse().expect("invalid experiment host"))
}
/// This build is not PengVIn's: its team gets no reports of it.
pub const REPORTS: bool = false;

pub fn official() -> Result<iroh::EndpointId> {
    anyhow::ensure!(REPORTS, "WingVIn sends no reports");
    hosts().next().context("no experiments host configured")
}
pub fn key(path: &Path) -> Result<SecretKey> {
    let parent = path.parent().context("missing key directory")?;
    // Windows: the folder is under the user's own, which nobody else reads.
    let mut folder = fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    folder.mode(0o700);
    folder.create(parent)?;
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.trim().parse()?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = SecretKey::generate();
            let mut builder = tempfile::Builder::new();
            #[cfg(unix)]
            builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600));
            let mut file = builder.tempfile_in(parent)?;
            write!(
                &mut file,
                "{}",
                key.to_bytes()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            )?;
            file.as_file().sync_all()?;
            match file.persist_noclobber(path) {
                Ok(_) => Ok(key),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    Ok(fs::read_to_string(path)?.trim().parse()?)
                }
                Err(e) => Err(e.into()),
            }
        }
        Err(e) => Err(e.into()),
    }
}
