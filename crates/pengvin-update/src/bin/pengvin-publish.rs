//! Makes what an update is published as (see the library). On the publisher's PC only.
//!
//! `pengvin-publish keygen <private key file>`: a new signing key; prints the public half for `src/update-key.txt`.
//! `pengvin-publish pack <package folder> <out folder> <private key file> <version> [note …]`: `out/update.txt` and its
//! parts (`pack-nightly`: for the Nightly channel, whose files go in the project's `nightly` folder), and `installed.txt` in the package itself, so a copy handed over knows what it has.

use ed25519_dalek::{Signer, SigningKey};
use std::io::{Read, Write};
use std::path::Path;

fn private(path: &Path) -> Result<SigningKey, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bytes: [u8; 32] = pengvin_update::from_hex(text.trim()).and_then(|b| b.try_into().ok()).ok_or("not a signing key")?;
    Ok(SigningKey::from_bytes(&bytes))
}

fn keygen(path: &Path) -> Result<(), String> {
    let mut seed = [0u8; 32];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut seed)).map_err(|e| e.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    // Never over an old key: copies already handed out trust only that one.
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path).and_then(|mut f| writeln!(f, "{}", pengvin_update::hex(&seed))).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("{}", pengvin_update::hex(SigningKey::from_bytes(&seed).verifying_key().as_bytes()));
    Ok(())
}

fn pack(package: &Path, out: &Path, key: &Path, version: &str, nightly: bool, notes: &[String]) -> Result<(), String> {
    let key = private(key)?;
    if pengvin_update::key() != Some(key.verifying_key()) {
        return Err("this key is not the one the program trusts (src/update-key.txt)".into());
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
    let serial = now.max(pengvin_update::installed(package).map_or(0, |l| l.serial) + 1);
    let list = pengvin_update::pack(package, out, serial, version, nightly, notes)?;
    let text = list.text();
    // As the program will read it.
    let signed = format!("{text}sig {}\n", pengvin_update::hex(&key.sign(text.as_bytes()).to_bytes()));
    pengvin_update::verified(&signed, &key.verifying_key())?;
    std::fs::write(out.join("update.txt"), signed).map_err(|e| e.to_string())?;
    std::fs::write(package.join(pengvin_update::INSTALLED), &text).map_err(|e| e.to_string())?;
    let mb = |b: u64| b as f64 / 1_048_576.0;
    println!("{version} (serial {serial}): {} files in {} parts, {:.1} MB in all", list.files().count(), list.parts.len(), mb(list.parts.iter().map(|p| p.size).sum()));
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match words[..] {
        ["keygen", path] => keygen(Path::new(path)),
        [how @ ("pack" | "pack-nightly"), package, out, key, version, ..] => {
            pack(Path::new(package), Path::new(out), Path::new(key), version, how == "pack-nightly", &args[5..])
        }
        _ => Err("pengvin-publish keygen <private key file> | pack[-nightly] <package> <out> <private key file> <version> [note …]".into()),
    };
    if let Err(why) = done {
        eprintln!("{why}");
        std::process::exit(1);
    }
}
