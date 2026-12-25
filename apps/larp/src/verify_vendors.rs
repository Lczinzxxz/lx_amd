//! `larp.exe verify-vendors`: hash the upscaler and frame-generation DLLs
//! this install would load, from their env-var folders and from the folder
//! holding `larp.exe` itself. Reads files only, writes nothing.
//!
//! Known families and the basenames each contributes:
//!
//! | Family     | Env folder                | Basenames                                                      |
//! |------------|---------------------------|----------------------------------------------------------------|
//! | DLSS       | `LARP_DLSS_PATH`          | `nvngx_dlss.dll`                                               |
//! | XeSS       | `LARP_XESS_PATH`          | `libxess.dll`, `libxess_dx12.dll`                              |
//! | FSR 4      | `LARP_FIDELITYFX_DIR`     | `amd_fidelityfx_upscaler_dx12.dll`, `amd_fidelityfx_dx12.dll`  |
//! | DittoSR    | `LARP_DITTOSR_PATH`       | `dittosr.dll`                                                  |
//! | Streamline | `LARP_STREAMLINE_DIR`     | `sl.interposer.dll`, `sl.dlss_g.dll`                           |
//! | OptiScaler | `LARP_OPTISCALER_DIR`     | `OptiScaler.dll`, `OptiScaler.asi`, `nvngx.dll`, `dlss-enabler.dll` |
//!
//! `--dir DIR` adds extra folders (may repeat). `--verbose` prints one line
//! per family even when a family has no hits. `--expect FILE` compares every
//! hash against an allow-list (`basename sha256hex` per line; `#` comments
//! and blank lines are allowed): the first mismatch marks the family FAIL
//! and the process exits with code 1 once every family is scanned.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

struct Family {
    name: &'static str,
    env: &'static str,
    basenames: &'static [&'static str],
}

const FAMILIES: &[Family] = &[
    Family { name: "DLSS",       env: "LARP_DLSS_PATH",      basenames: &["nvngx_dlss.dll"] },
    Family { name: "XeSS",       env: "LARP_XESS_PATH",      basenames: &["libxess.dll", "libxess_dx12.dll"] },
    Family { name: "FSR 4",      env: "LARP_FIDELITYFX_DIR", basenames: &["amd_fidelityfx_upscaler_dx12.dll", "amd_fidelityfx_dx12.dll"] },
    Family { name: "DittoSR",    env: "LARP_DITTOSR_PATH",   basenames: &["dittosr.dll"] },
    Family { name: "Streamline", env: "LARP_STREAMLINE_DIR", basenames: &["sl.interposer.dll", "sl.dlss_g.dll"] },
    Family { name: "OptiScaler", env: "LARP_OPTISCALER_DIR", basenames: &["OptiScaler.dll", "OptiScaler.asi", "nvngx.dll", "dlss-enabler.dll"] },
];

pub(crate) fn run(
    extra_dirs: Vec<PathBuf>,
    verbose: bool,
    expect: Option<PathBuf>,
) -> Result<()> {
    let own_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));

    let expected = match expect.as_deref() {
        Some(path) => Some(load_expected(path).with_context(|| format!("read {}", path.display()))?),
        None => None,
    };

    let mut any_fail = false;
    for family in FAMILIES {
        let roots = roots_for(family, own_dir.as_deref(), &extra_dirs);
        let mut hits = 0usize;
        for root in &roots {
            for basename in family.basenames {
                let path = root.join(basename);
                if !path.is_file() {
                    continue;
                }
                let digest = sha256_file(&path)
                    .with_context(|| format!("hash {}", path.display()))?;
                let hex = hex(&digest);
                let mark = match &expected {
                    Some(allow) => match allow.get(&basename.to_ascii_lowercase()) {
                        Some(want) if want.eq_ignore_ascii_case(&hex) => "OK  ",
                        Some(_) => {
                            any_fail = true;
                            "FAIL"
                        }
                        None => "    ",
                    },
                    None => "    ",
                };
                println!("{mark} {:10} {hex}  {}", family.name, path.display());
                hits += 1;
            }
        }
        if verbose && hits == 0 {
            let roots_s: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
            println!("     {:10} (none)              roots: {}", family.name, roots_s.join(" | "));
        }
    }

    if any_fail {
        std::process::exit(1);
    }
    Ok(())
}

fn roots_for(family: &Family, own_dir: Option<&Path>, extras: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(env) = std::env::var_os(family.env) {
        roots.push(PathBuf::from(env));
    }
    if let Some(d) = own_dir {
        roots.push(d.to_path_buf());
    }
    for d in extras {
        roots.push(d.clone());
    }
    roots
}

fn load_expected(path: &Path) -> Result<std::collections::HashMap<String, String>> {
    let mut map = std::collections::HashMap::new();
    let text = std::fs::read_to_string(path)?;
    for (n, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_ascii_whitespace();
        let (Some(basename), Some(hash)) = (parts.next(), parts.next()) else {
            anyhow::bail!("{}:{}: expected `basename sha256hex`", path.display(), n + 1);
        };
        anyhow::ensure!(
            hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()),
            "{}:{}: not a 64-char hex digest",
            path.display(),
            n + 1
        );
        map.insert(basename.to_ascii_lowercase(), hash.to_ascii_lowercase());
    }
    Ok(map)
}

// -------- SHA-256, FIPS 180-4, inline (no new dependency) --------

const H0: [u32; 8] = [
    0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a,
    0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19,
];
const K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
    0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
    0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
    0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
    0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
    0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
    0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
];

struct Sha256 {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self { h: H0, buf: [0; 64], buf_len: 0, total: 0 }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.saturating_add(data.len() as u64);
        if self.buf_len > 0 {
            let fill = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + fill].copy_from_slice(&data[..fill]);
            self.buf_len += fill;
            data = &data[fill..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            self.compress(&data[..64].try_into().unwrap());
            data = &data[64..];
        }
        self.buf[..data.len()].copy_from_slice(data);
        self.buf_len = data.len();
    }

    fn finalize(mut self) -> [u8; 32] {
        let bits = self.total.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..] {
                *b = 0;
            }
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bits.to_be_bytes());
        let block = self.buf;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (i, word) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
        self.h[5] = self.h[5].wrapping_add(f);
        self.h[6] = self.h[6].wrapping_add(g);
        self.h[7] = self.h[7].wrapping_add(h);
    }
}

fn sha256_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

fn hex(digest: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in digest {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vectors() {
        let empty = Sha256::new().finalize();
        assert_eq!(
            hex(&empty),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let mut h = Sha256::new();
        h.update(b"abc");
        assert_eq!(
            hex(&h.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let mut h = Sha256::new();
        h.update(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq");
        assert_eq!(
            hex(&h.finalize()),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn expected_file_parses_lines_and_rejects_short_hex() {
        let tmp = std::env::temp_dir().join("larp_verify_vendors_expected");
        std::fs::write(
            &tmp,
            "# comment\n\nnvngx_dlss.dll e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n",
        )
        .unwrap();
        let map = load_expected(&tmp).unwrap();
        assert_eq!(
            map.get("nvngx_dlss.dll").unwrap().as_str(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let _ = std::fs::remove_file(&tmp);

        let short = std::env::temp_dir().join("larp_verify_vendors_short");
        std::fs::write(&short, "x.dll deadbeef\n").unwrap();
        assert!(load_expected(&short).is_err());
        let _ = std::fs::remove_file(&short);
    }
}
