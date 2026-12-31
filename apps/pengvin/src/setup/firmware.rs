//! The newer firmware for a small RTX 50 card (GB206, GB207) that does not start on the one Nouveau asks for.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

use pengvin_core::config::en;

use super::{sdk, tool};
use crate::run::Reporter;
use crate::run::failure::{At, Failure};
use crate::settings::Settings;

/// The firmware Nouveau asks for by itself.
pub const STANDARD: &str = "570.144";
pub const NEWER: &str = "580.196.11";
/// The files as Nouveau names them, with their SHA-256.
pub const FILES: [(&str, &str); 3] = [
    (GSP, "aea283fdff102805378392553a2a9824e0a2be0f0190f13b7bfbd990d0da279c"),
    (BOOTLOADER, "462a0e0941f151a199a954332c72ac631f9c68ea81ecdb2b1b3acef802b08c4d"),
    (FMC, "6c7b4f0f7a67904906a372c00b70f6dbbada8afbc208509b796972d2db6be48b"),
];
const GSP: &str = "gsp-580.196.11.bin";
const BOOTLOADER: &str = "bootloader-580.196.11.bin";
const FMC: &str = "fmc-580.196.11.bin";

pub const LICENSE: &str = "https://www.nvidia.com/en-us/drivers/nvidia-license/";
const PACKAGE: &str = "https://us.download.nvidia.com/XFree86/Linux-x86_64/580.196.11/NVIDIA-Linux-x86_64-580.196.11.run";
const PACKAGE_SHA: &str = "ffc99e852d31cc0d01d246a35374c8ff18035b4adb328ead4cd06ef878dac57e";
/// Where the archive starts in the package, and where `firmware/gsp_ga10x.bin` is in the unpacked archive.
const ARCHIVE_AT: u64 = 160_395;
const GSP_AT: u64 = 1024;
const GSP_BYTES: u64 = 74_999_792;

/// NVIDIA's MIT-licensed source, which holds the two small files as C arrays.
const SOURCE: &str = "https://download.nvidia.com/XFree86/NVIDIA-kernel-module-source/NVIDIA-kernel-module-source-580.196.11.tar.xz";
const SOURCE_SHA: &str = "9294efc38f0eda91b42cd226ecc7eab0f7ad6781970435592695f6b97dac031b";
const BOOT: &str = "g_bindata_kgspGetBinArchiveGspRmBoot_GB202.c";
const FMC_SOURCE: &str = "g_bindata_kgspGetBinArchiveGspRmFmcGfwProdSigned_GB202.c";

/// Whether the player accepted NVIDIA's license for what setup downloads into this folder.
pub struct License(pub PathBuf);

impl License {
    fn accepted_in(&self) -> PathBuf {
        self.0.join("license-accepted")
    }

    pub fn accepted(&self) -> bool {
        self.accepted_in().is_file()
    }

    pub fn accept(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.0)?;
        std::fs::write(self.accepted_in(), LICENSE)
    }
}

pub struct Firmware {
    root: PathBuf,
}

impl Firmware {
    pub fn of(settings: &Settings) -> Self {
        Self { root: super::nouveau::root(settings) }
    }

    pub fn folder(&self) -> PathBuf {
        self.root.join("firmware")
    }

    /// Where the driver switch writes the last firmware a small RTX 50 card did not start on, or the kernel it
    /// started on without the newer one.
    pub fn record(&self) -> PathBuf {
        self.root.join("firmware-start")
    }

    fn needed(&self) -> bool {
        std::fs::read_to_string(self.record()).is_ok_and(|record| record.trim() == STANDARD)
    }

    pub fn license(&self) -> License {
        License(self.folder())
    }

    /// Whether the card needs the newer firmware and the player has not accepted NVIDIA's license yet.
    pub fn asks(&self) -> bool {
        self.needed() && !self.license().accepted()
    }

    pub fn wanted(&self) -> bool {
        self.needed() && self.license().accepted()
    }

    pub fn present(&self) -> bool {
        FILES.iter().all(|(name, sha256)| sdk::verified(&self.folder().join(name), sha256))
    }

    pub fn fetch(&self, reporter: &Reporter) -> Result<(), Failure> {
        if self.present() {
            return Ok(());
        }
        let temp = tempfile::tempdir_in(&self.root).at(self.root.display())?;
        let temp = temp.path();
        reporter.installing(en("Downloading NVIDIA’s firmware…"));
        let (source, package) = (temp.join("source.tar.xz"), temp.join("package.run"));
        sdk::fetch(SOURCE, SOURCE_SHA, &source, reporter)?;
        sdk::fetch(PACKAGE, PACKAGE_SHA, &package, reporter)?;
        reporter.installing(en("Unpacking NVIDIA’s firmware…"));
        gsp(&package, &temp.join(GSP)).at(package.display())?;
        let mut unpack = Command::new("tar");
        unpack.arg("-xJf").arg(&source).arg("-C").arg(temp).args(["--strip-components=4", "--wildcards"]);
        tool::shows(unpack.args([BOOT, FMC_SOURCE].map(|file| format!("*/{file}"))), reporter).map_err(Failure::Source)?;
        for (source, name, make) in [(BOOT, BOOTLOADER, bootloader as fn(&str) -> Option<Vec<u8>>), (FMC_SOURCE, FMC, elf)] {
            let made = make(&std::fs::read_to_string(temp.join(source)).at(source)?);
            std::fs::write(temp.join(name), made.unwrap_or_default()).at(name)?;
        }
        for (name, sha256) in FILES {
            if !sdk::verified(&temp.join(name), sha256) {
                return Err(Failure::Fetch(format!("SHA-256 mismatch for {name}")));
            }
        }
        for (name, _) in FILES {
            std::fs::rename(temp.join(name), self.folder().join(name)).at(name)?;
        }
        Ok(())
    }
}

fn gsp(package: &Path, to: &Path) -> std::io::Result<()> {
    let mut package = File::open(package)?;
    package.seek(SeekFrom::Start(ARCHIVE_AT))?;
    let mut archive = zstd::stream::read::Decoder::new(package)?;
    std::io::copy(&mut archive.by_ref().take(GSP_AT), &mut std::io::sink())?;
    std::io::copy(&mut archive.take(GSP_BYTES), &mut File::create(to)?)?;
    Ok(())
}

/// The bytes of the C array whose name ends in `label`, unpacked if the comment above it says they are packed.
fn array(source: &str, label: &str) -> Option<Vec<u8>> {
    let (before, after) = source.split_once(&format!("_BINDATA_LABEL_{label}_data[] ="))?;
    let bytes: Vec<u8> = after
        .split_once("};")?
        .0
        .split("0x")
        .skip(1)
        .map(|byte| u8::from_str_radix(byte.get(..2)?, 16).ok())
        .collect::<Option<_>>()?;
    let about = before.rsplit_once("// COMPRESSION: ")?.1;
    if about.starts_with("NO") {
        return Some(bytes);
    }
    let size = about.split_once("DATA SIZE (bytes): ")?.1.lines().next()?.trim().parse().ok()?;
    let mut unpacked = vec![0; size];
    libdeflater::Decompressor::new().deflate_decompress(&bytes, &mut unpacked).ok()?;
    Some(unpacked)
}

fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// The bootloader behind the header Nouveau reads it by (`nvfw_bin_hdr`), with its descriptor in between.
fn bootloader(source: &str) -> Option<Vec<u8>> {
    let (image, descriptor) = (array(source, "UCODE_IMAGE_PROD")?, array(source, "UCODE_DESC_PROD")?);
    let (at, size) = (24 + descriptor.len() as u32, image.len() as u32);
    let header = words(&[0x10de, 1, (at + size).next_multiple_of(256), 24, at, size]);
    Some([header, descriptor, image].concat())
}

/// The boot firmware as the 32-bit ELF file Nouveau reads it from: its hash, signature, key and image.
fn elf(source: &str) -> Option<Vec<u8>> {
    const HEADER: u32 = 52;
    const SECTION: u32 = 40;
    const NAMES: &[u8] = b"\0.shstrtab\0hash\0signature\0publickey\0image\0";
    // SHF_MASKPROC | SHF_MASKOS | SHF_OS_NONCONFORMING | SHF_ALLOC
    const FLAGS: u32 = 0xfff0_0102;
    let mut file = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
    file.extend(words(&[0, 1, 0, 0, HEADER, 0, HEADER, SECTION << 16, 6 | 1 << 16]));
    let mut at = HEADER + 6 * SECTION;
    file.extend(words(&[0; 10]));
    file.extend(words(&[1, 3, 0x20, 0, at, NAMES.len() as u32, 0, 0, 1, 1]));
    let mut data = NAMES.to_vec();
    for (name, label) in [(11, "UCODE_HASH"), (16, "UCODE_SIG"), (26, "UCODE_PKEY"), (36, "UCODE_IMAGE")] {
        data.resize(data.len().next_multiple_of(4), 0);
        at = HEADER + 6 * SECTION + data.len() as u32;
        let bytes = array(source, label)?;
        let crc = libdeflater::crc32(&bytes);
        file.extend(words(&[name, 1, FLAGS, 0, at, bytes.len() as u32, 0, crc, 4, 0]));
        data.extend(bytes);
    }
    data.resize(data.len().next_multiple_of(4), 0);
    file.extend(data);
    Some(file)
}
