use crate::{
    model::{self, Experiment},
    storage,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seal {
    expires: u64,
    audience: String,
    signature: iroh::Signature,
}

pub fn keys(list: &'static str, invalid: &'static str) -> impl Iterator<Item = iroh::PublicKey> {
    list.lines()
        .filter_map(|s| s.split_whitespace().next())
        .map(move |s| s.parse().expect(invalid))
}

pub fn authorities() -> impl Iterator<Item = iroh::PublicKey> {
    keys(include_str!("../signers"), "invalid experiment signer")
}

fn message(id: i64, exp: &Experiment, expires: u64, audience: &str) -> Result<Vec<u8>> {
    let mut public = exp.clone();
    public.seal = None;
    public.target.machines.clear();
    Ok(serde_json::to_vec(&(
        format!("pengvin-experiments/v{}", exp.min_protocol),
        id,
        expires,
        audience,
        public,
    ))?)
}

fn audience(machines: &[String]) -> Result<String> {
    Ok(model::digest(&serde_json::to_vec(machines)?))
}

pub fn identity() -> std::path::PathBuf {
    pengvin_core::paths::config_home().join("experiment-signing/identity")
}

impl Experiment {
    pub fn sign(&mut self, id: i64) -> Result<()> {
        let path = identity();
        let key: iroh::SecretKey = std::fs::read_to_string(&path)
            .context("Experiment signing key unavailable")?
            .trim()
            .parse()?;
        ensure!(
            authorities().any(|k| k == key.public()),
            "Unknown experiment signing key"
        );
        ensure!(
            !crate::hosts().any(|k| k == key.public()),
            "Use a separate signing key"
        );
        let expires = storage::now() + 30 * 86400;
        let audience = audience(&self.target.machines)?;
        let signature = key.sign(&message(id, self, expires, &audience)?);
        self.seal = Some(Seal {
            expires,
            audience,
            signature,
        });
        Ok(())
    }
    pub fn authenticate(&self, id: i64, public: bool) -> Result<()> {
        let seal = self.seal.as_ref().context("Unsigned experiment")?;
        ensure!(
            if public {
                self.target.machines.is_empty()
            } else {
                audience(&self.target.machines)? == seal.audience
            },
            "Invalid experiment audience"
        );
        let bytes = message(id, self, seal.expires, &seal.audience)?;
        ensure!(
            authorities().any(|k| k.verify(&bytes, &seal.signature).is_ok()),
            "Invalid experiment signature"
        );
        Ok(())
    }
    /// Whether only chosen PCs may run this, and `id` isn't the one. The server leaves the list out, but its digest is
    /// in the seal. With several PCs on the list, it doesn't tell whether `id` is among them.
    pub fn reserved(&self, id: Option<&str>) -> Result<bool> {
        let Some(seal) = &self.seal else { return Ok(false) };
        let own = id.map(|id| audience(&[id.to_owned()])).transpose()?;
        Ok(seal.audience != audience(&[])? && own.as_ref() != Some(&seal.audience))
    }
    pub fn current(&self) -> bool {
        self.seal
            .as_ref()
            .is_some_and(|s| s.expires > storage::now())
    }
    pub fn authorize(&self, id: i64) -> Result<()> {
        self.validate()?;
        ensure!(self.current(), "Experiment expired or unsigned");
        self.authenticate(id, true)
    }
}
