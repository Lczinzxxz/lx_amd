//! The signed release channel for the LX AMD Windows installer.

use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const API: &str = "https://api.github.com/repos/Lczinzxxz/lx_amd/releases?per_page=25";
const DOWNLOADS: &str = "https://github.com/Lczinzxxz/lx_amd/releases/download";
const MARK: &str = "<!-- lx-amd-update-v1";
const MAX_METADATA: u64 = 4 << 20;
const MAX_INSTALLER: u64 = 1 << 30;
const KEY: &[u8] = include_bytes!("../lx-public-key.der");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct RepositoryRelease {
    tag_name: String,
    draft: bool,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    state: String,
}

#[derive(Deserialize)]
struct SignedInstaller {
    size: u64,
    sha256: String,
    signature: String,
}

fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() || text != format!("{major}.{minor}.{patch}") {
        return None;
    }
    Some([major, minor, patch])
}

fn release_version(tag: &str) -> Option<([u32; 3], u32, &str)> {
    let (name, revision) = tag.split_once("-vulkan.")?;
    let edition: u32 = revision.parse().ok()?;
    if edition == 0 || revision != edition.to_string() {
        return None;
    }
    Some((version(name)?, edition, name))
}

fn signature_bytes(hex: &str) -> Option<Vec<u8>> {
    if hex.len() != 768 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    hex.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

fn verified_release(candidate: RepositoryRelease) -> Option<(([u32; 3], u32), Release)> {
    if candidate.draft {
        return None;
    }
    let (version, edition, number) = release_version(&candidate.tag_name)?;
    let (notes, encoded) = candidate.body.as_deref()?.split_once(MARK)?;
    let signed: SignedInstaller = serde_json::from_str(encoded.split_once("-->")?.0.trim()).ok()?;
    if !(1..=MAX_INSTALLER).contains(&signed.size)
        || signed.sha256.len() != 64
        || !signed
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return None;
    }

    let name = format!("LX-AMD-{number}-Setup.exe");
    let url = format!("{DOWNLOADS}/{}/{name}", candidate.tag_name);
    if !candidate.assets.iter().any(|asset| {
        asset.name == name
            && asset.browser_download_url == url
            && asset.size == signed.size
            && asset.state == "uploaded"
    }) {
        return None;
    }
    let manifest = format!(
        "lx-amd-update 1\n{}\n{name}\n{}\n{}\n",
        candidate.tag_name, signed.size, signed.sha256,
    );
    let signature = signature_bytes(&signed.signature)?;
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, KEY)
        .verify(manifest.as_bytes(), &signature)
        .ok()?;
    Some((
        (version, edition),
        Release {
            version: number.to_owned(),
            notes: notes.trim().to_owned(),
            url,
            size: signed.size,
            sha256: signed.sha256,
        },
    ))
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(25))
        .redirects(5)
        .build()
}

pub fn available(installed: &str) -> Result<Option<Release>, String> {
    let current = version(installed.trim()).ok_or("Invalid LX AMD version")?;
    let response = agent()
        .get(API)
        .set("User-Agent", "LX-AMD-Updater")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|error| error.to_string())?;
    let mut json = Vec::new();
    response
        .into_reader()
        .take(MAX_METADATA + 1)
        .read_to_end(&mut json)
        .map_err(|error| error.to_string())?;
    if json.len() as u64 > MAX_METADATA {
        return Err("LX AMD update index is too large".into());
    }
    select_release(current, &json)
}

fn select_release(current: [u32; 3], json: &[u8]) -> Result<Option<Release>, String> {
    let available: Vec<RepositoryRelease> =
        serde_json::from_slice(json).map_err(|error| error.to_string())?;
    Ok(available
        .into_iter()
        .filter_map(verified_release)
        .filter(|((version, _), _)| *version > current)
        .max_by_key(|(order, _)| *order)
        .map(|(_, release)| release))
}

impl Release {
    /// The manifest's signature covers both length and SHA-256. Keep only a verified installer.
    pub fn download(
        &self,
        folder: &Path,
        progress: impl FnMut(u64, u64) -> bool,
    ) -> Result<PathBuf, String> {
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        let mut temporary = tempfile::Builder::new()
            .prefix("LX-AMD-Update-")
            .suffix(".exe")
            .tempfile_in(folder)
            .map_err(|error| error.to_string())?;
        download_verified(&self.url, self.size, &self.sha256, &mut temporary, progress)?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        let (_, path) = temporary.keep().map_err(|error| error.error.to_string())?;
        Ok(path)
    }
}

/// Stream a package with an expected size and SHA-256. Discard the output on failure.
pub fn download_verified(
    url: &str,
    size: u64,
    sha256: &str,
    mut destination: impl Write,
    mut progress: impl FnMut(u64, u64) -> bool,
) -> Result<(), String> {
    let response = agent()
        .get(url)
        .set("User-Agent", "LX-AMD-Updater")
        .call()
        .map_err(|error| error.to_string())?;
    let mut source = response.into_reader().take(size + 1);
    let mut sha = Sha256::new();
    let mut received = 0;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if !progress(received, size) {
            return Err("LX AMD download cancelled".into());
        }
        let count = source
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        received += count as u64;
        if received > size {
            return Err("The download is larger than the expected package".into());
        }
        destination
            .write_all(&buffer[..count])
            .map_err(|error| error.to_string())?;
        sha.update(&buffer[..count]);
    }
    if received != size || format!("{:x}", sha.finalize()) != sha256 {
        return Err("The download does not match the expected package".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vulkan_tag_version_is_numeric_and_exact() {
        assert_eq!(
            release_version("2.10.1-vulkan.2"),
            Some(([2, 10, 1], 2, "2.10.1"))
        );
        for tag in [
            "0.1.22",
            "2.0.3.50",
            "2.1.1-vulkan.0",
            "2.1.1-vulkan.01",
            "02.1.1-vulkan.1",
            "2.1.1-vulkan.1/other",
        ] {
            assert!(release_version(tag).is_none(), "{tag}");
        }
    }

    #[test]
    fn foreign_and_unsigned_releases_are_ignored() {
        let releases = serde_json::json!([
            {"tag_name":"0.1.22","draft":false,"body":"WingVIn","assets":[]},
            {"tag_name":"2.0.3.50","draft":false,"body":"LX DXR","assets":[]},
            {"tag_name":"9.2.1-vulkan.1","draft":false,"body":"Unsigned","assets":[]}
        ]);
        assert_eq!(
            select_release([2, 1, 1], &serde_json::to_vec(&releases).unwrap()).unwrap(),
            None
        );
    }
}
