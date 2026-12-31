#[cfg(unix)]
use std::ffi::CString;
use pengvin_core::config::en;
use std::fs;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;

use pengvin_gpu::vk::dlssnr;
use pengvin_win32::version;

use super::sdk::{self, Download};
use super::tool;
use crate::run::Reporter;
use crate::run::failure::{At, Failure, Refusal};

#[cfg(windows)]
mod model;

const COMMIT: &str = "94190508acf079c8aa330c7bd2d778fdc0ca24b9";
const SOURCE_SHA: &str = "14af6ba92cb4ff3e87918278bbb9d72dfc14c7d286d1bc3fa20a36879781dec3";
const RELEASE_SHA: &str = "d68af89d679b77299e7554256717c7a66b256a7e439983c9b2631f5022764b13";
const BRIDGE: &str = include_str!("../../../../crates/pengvin-vk/src/vk/dlssnr/bridge.cpp");
/// Upstream runs RDNA 3 on Windows only. This gives its Linux runtime the same support.
const RDNA3_PATCH: &str = include_str!("dlssnr/rdna3.patch");
/// glslang 14 refuses the cooperative matrices in the RDNA 3 shaders.
const GLSLANG_OLDEST: u32 = 15;
const RDNA3_LEVELS: [&str; 3] = [
    "CC_SMALL_FP8_OPTIMIZED",
    "CC_SMALL_FP8_OPTIMIZED-performance",
    "CC_SILVER_AARDWOLD_OPTIMIZED",
];
const PROJECT: &str = "https://gitlab.com/api/v4/projects/88319462";
const MODEL: &str = "https://github.com/RankFTW/rhi-repo/releases/download/dlssnr-310.9.16-nvidia/nvngx_dlssnr_310.9.16-nvidia.zip";
const MODEL_SHA: &str = "5277355f0578d36f2a25413d8c7ff4c6f9966cea5bad714305f23b20173e09f6";

pub const VERSIONS: &str = en("310.9.16 or 310.8.0");
const ORIGINALS: [(&str, &str); 2] = [
    (
        "310.9.16",
        "2bc19bc09a7b89dd44f73e2ac0108fcc586e2154bdd0830f242f4f040e28789f",
    ),
    (
        "310.8.0",
        "e16bcf15e16e13f527491cdf7845b2fe6521a738d8f7c9c721866a8496e1fc8e",
    ),
];
const DLL_BYTES: u64 = 1 << 30;
#[cfg(not(windows))]
const UNZIP: &str = r#"
import sys, zipfile
from pathlib import PurePath
path, most, many, none, unreadable = sys.argv[1], int(sys.argv[2]), *sys.argv[3:]
if not zipfile.is_zipfile(path):
    sys.exit()
try:
    with zipfile.ZipFile(path) as archive:
        found = [entry for entry in archive.infolist() if PurePath(entry.filename).name.lower() == "nvngx_dlssnr.dll"]
        if len(found) != 1:
            sys.exit(many if found else none)
        with archive.open(found[0]) as dll:
            sys.stdout.buffer.write(dll.read(most))
except Exception:
    sys.exit(unreadable)
"#;

#[cfg(not(windows))]
const PYTHON: tool::Need = tool::tool("python3", "python", "python3", "python3");
#[cfg(not(windows))]
const NEEDS: &[tool::Need] = &[
    tool::tool("tar", "tar", "tar", "tar"),
    PYTHON,
    tool::tool("c++", "gcc", "gcc-c++", "g++"),
    tool::header(
        "vulkan/vulkan.h",
        "vulkan-headers",
        "vulkan-headers",
        "libvulkan-dev",
    ),
    tool::module(
        "vulkan",
        "vulkan-icd-loader",
        "vulkan-loader-devel",
        "libvulkan-dev",
    ),
];

const RDNA3_NEEDS: &[tool::Need] = &[
    tool::tool("patch", "patch", "patch", "patch"),
    tool::tool("glslangValidator", "glslang", "glslang", "glslang-tools"),
];

/// Weights that upstream's generator makes for the int4 layers of an optimized model.
struct Int4 {
    model: &'static str,
    sink: bool,
    weights: &'static str,
}

const INT4: [Int4; 3] = [
    Int4 { model: "CC_SMALL_FP8_OPTIMIZED", sink: false, weights: dlssnr::WEIGHTS_SMALL_INT4[0] },
    Int4 { model: "CC_SMALL_FP8_OPTIMIZED", sink: true, weights: dlssnr::WEIGHTS_SMALL_INT4[1] },
    Int4 { model: "CC_SILVER_AARDWOLD_OPTIMIZED", sink: false, weights: dlssnr::WEIGHTS_SILVER_INT4 },
];

#[cfg(not(windows))]
/// Whether `file` has the hash in the release's `<name>.sha256`.
fn matches(file: &Path, sums: &Path) -> Result<bool, Failure> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let sum = sums.join(format!("{name}.sha256"));
    let known = fs::read_to_string(&sum).at(sum.display())?;
    Ok(known.split_whitespace().next() == Some(tool::sha256_of(file).at(file.display())?.as_str()))
}

#[cfg(not(windows))]
/// Make the optimized models from the ones extracted from the DLL. 310.8.0 has only Silver Aardwold.
fn optimize(work: &Path, package: &Path, data: &Path, rdna3: bool, reporter: &Reporter) -> Result<(), Failure> {
    let mut made = Vec::new();
    for (original, optimized) in [
        (dlssnr::MODEL_SMALL, dlssnr::MODEL_SMALL_OPTIMIZED),
        (dlssnr::MODEL_SILVER, dlssnr::MODEL_SILVER_OPTIMIZED),
    ] {
        let original = data.join(original);
        if !original.is_file() {
            continue;
        }
        let name = optimized.trim_end_matches(".bin");
        let from = package.join(name);
        let output = data.join(optimized);
        tool::shows(
            Command::new("python3")
                .arg("-I")
                .arg(from.join("delta_weights.py"))
                .arg("apply")
                .arg(original)
                .arg(from.join(format!("{name}.delta")))
                .arg(&output),
            reporter,
        )
        .map_err(Failure::Build)?;
        if !matches(&output, &from)? {
            return Err(Failure::Build(format!("{optimized} does not match the DLSSNR-AMD release")));
        }
        made.push(name);
    }

    if rdna3 {
        return Ok(());
    }
    let levels = package.join("int4/dlssnr-amd");
    for level in fs::read_dir(&levels).at(levels.display())? {
        let level = level.at(levels.display())?;
        let name = level.file_name();
        if made.iter().any(|model| name.to_string_lossy().starts_with(&format!("{model}-"))) {
            fs::rename(level.path(), data.join(&name)).at(data.display())?;
        }
    }
    let generator = work.join("int4-weights");
    compile(
        work,
        false,
        &["-DNR_INT4=1", "-Ilinux/src/core", "linux/src/tools/nr_int4_weights.cpp", "linux/src/core/nr_native_plan.cpp"],
        &generator,
        reporter,
    )?;
    for int4 in INT4.iter().filter(|int4| made.contains(&int4.model)) {
        let output = data.join(int4.weights);
        let mut make = Command::new(&generator);
        make.args(["--network", int4.model]);
        if int4.sink {
            make.arg("--sink");
        }
        make.arg(data.join(format!("{}.bin", int4.model)))
            .arg(data.join(format!("{}-ultra", int4.model)))
            .arg(&output);
        tool::shows(&mut make, reporter).map_err(Failure::Build)?;
        // Without these weights the runtime stays at a level that has no int4 layers.
        if !matches(&output, &package.join("int4"))? {
            reporter.note(&format!("DLSSNR-AMD: {} does not match the release and is left out", int4.weights));
            fs::remove_file(&output).at(output.display())?;
        }
    }
    prune(data)
}

/// Replace the release's RDNA 4 network with the one upstream runs on RDNA 3. The passes in
/// `shaders/runtime` have nothing of either generation in them.
#[cfg(not(windows))]
fn rdna3_shaders(work: &Path, data: &Path, reporter: &Reporter) -> Result<(), Failure> {
    let release = work.join("rdna4-shaders");
    fs::rename(data.join("shaders"), &release).at(release.display())?;
    for entry in fs::read_dir(data).at(data.display())? {
        let entry = entry.at(data.display())?;
        if entry.file_type().at(data.display())?.is_dir() {
            fs::remove_dir_all(entry.path()).at(data.display())?;
        }
    }
    let build = |network: Option<&str>| {
        let root = network.map_or_else(|| data.to_owned(), |name| data.join(name));
        let mut make = Command::new("python3");
        make.current_dir(work).args(["-I", "windows/build/build_aco_network.py", "rdna3"]);
        if let Some(network) = network {
            make.args(["--network", network]);
        }
        make.arg("--out").arg(root.join("shaders"));
        tool::shows(&mut make, reporter).map_err(Failure::Build)
    };
    build(None)?;
    for level in RDNA3_LEVELS {
        build(Some(level))?;
    }
    fs::rename(release.join("runtime"), data.join("shaders/runtime")).at(data.display())
}

/// As on Linux, with the shaders that `dev/win/nr3.sh` made for the package by the same script.
#[cfg(windows)]
fn rdna3_shaders(work: &Path, data: &Path) -> Result<(), Failure> {
    let release = work.join("rdna4-shaders");
    fs::rename(data.join("shaders"), &release).at(release.display())?;
    for entry in fs::read_dir(data).at(data.display())? {
        let entry = entry.at(data.display())?;
        if entry.file_type().at(data.display())?.is_dir() {
            fs::remove_dir_all(entry.path()).at(data.display())?;
        }
    }
    let ours = brought("rdna3");
    copy_all(&ours.join("shaders"), &data.join("shaders"))?;
    for level in RDNA3_LEVELS {
        copy_all(&ours.join(level).join("shaders"), &data.join(level).join("shaders"))?;
    }
    fs::rename(release.join("runtime"), data.join("shaders/runtime")).at(data.display())
}

#[cfg(windows)]
fn copy_all(from: &Path, to: &Path) -> Result<(), Failure> {
    fs::create_dir_all(to).at(to.display())?;
    for entry in fs::read_dir(from).at(from.display())? {
        let entry = entry.at(from.display())?;
        let target = to.join(entry.file_name());
        if entry.file_type().at(from.display())?.is_dir() {
            copy_all(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target).at(target.display())?;
        }
    }
    Ok(())
}

/// The runtime never reads the tables that only the generator needs.
fn prune(dir: &Path) -> Result<(), Failure> {
    for entry in fs::read_dir(dir).at(dir.display())? {
        let entry = entry.at(dir.display())?;
        let path = entry.path();
        if entry.file_type().at(path.display())?.is_dir() {
            prune(&path)?;
        } else if [".fix.bin", ".mu.bin"].iter().any(|end| path.to_string_lossy().ends_with(end)) {
            fs::remove_file(&path).at(path.display())?;
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn compile(work: &Path, rdna3: bool, args: &[&str], output: &Path, reporter: &Reporter) -> Result<(), Failure> {
    tool::shows(
        Command::new("bash")
            .current_dir(work)
            .args([
                "-c",
                "set -eu; source linux/build/arch/rdna4.sh; exec c++ \"${NR_PRODUCT_DEFINES[@]}\" \"$@\"",
                "build-dlssnr",
                "-std=c++17",
                "-O2",
                "-DNDEBUG",
            ])
            .args(rdna3.then_some("-DNR_ARCH_RDNA3=1"))
            .args(args)
            .arg("-o")
            .arg(output)
            .args(["-lvulkan", "-pthread"]),
        reporter,
    )
    .map_err(Failure::Build)
}

fn glslang() -> Result<(), Failure> {
    let mut command = Command::new("glslangValidator");
    command.arg("--version");
    let text = tool::output(command).map_err(Failure::Tool)?;
    // `Glslang Version: 11:16.7.0`
    let version = text.lines().next().and_then(|line| line.rsplit([':', ' ']).next()).unwrap_or_default();
    match version.split('.').next().and_then(|major| major.parse::<u32>().ok()) {
        Some(major) if major < GLSLANG_OLDEST => Err(Failure::Requirement(format!(
            "DLSSNR-AMD on RDNA 3 needs glslang {GLSLANG_OLDEST} or newer, and this is {version}"
        ))),
        _ => Ok(()),
    }
}

fn build_stamp(model_hash: &str, bridge: &str, rdna3: bool) -> String {
    let mut inputs = format!("{model_hash}\n{SOURCE_SHA}\n{RELEASE_SHA}\n{bridge}");
    if rdna3 {
        inputs += &format!("\n{RDNA3_PATCH}");
    }
    tool::sha256(inputs.as_bytes())
}

/// What the adapter is made from.
#[cfg(not(windows))]
fn adapter(_rdna3: bool) -> String {
    BRIDGE.to_owned()
}

/// The adapter this package brings, by its hash: an update that has another one makes the installation anew.
#[cfg(windows)]
fn adapter(rdna3: bool) -> String {
    tool::sha256_of(&brought(dlssnr::library(rdna3))).unwrap_or_default()
}

#[cfg(windows)]
fn brought(name: &str) -> std::path::PathBuf {
    pengvin_core::paths::home().join("built-in").join("neural").join(name)
}

fn current(dir: &Path, rdna3: bool, model_hash: Option<&str>) -> bool {
    let Ok(stamp) = fs::read_to_string(dir.join(dlssnr::BUILD_STAMP)) else {
        return false;
    };
    let built_from = |hash: &str| stamp == build_stamp(hash, &adapter(rdna3), rdna3);
    // An incomplete installation is made again by the next setup.
    dlssnr::inspect(dir).is_some_and(|install| install.complete && install.rdna3 == rdna3)
        && match model_hash {
            Some(hash) => built_from(hash),
            None => ORIGINALS.iter().any(|(_, original)| built_from(original)),
        }
}

pub fn downloads() -> [Download; 3] {
    let version = dlssnr::RELEASE;
    let release = format!("DLSSNR-AMD-Vulkan-Linux-{version}-x86_64.tar.gz");
    [
        Download {
            name: MODEL.rsplit('/').next().unwrap_or(MODEL).to_owned(),
            url: MODEL.to_owned(),
            sha256: MODEL_SHA,
        },
        Download {
            name: format!("DLSSNR-AMD-{COMMIT}.tar.gz"),
            url: format!("{PROJECT}/repository/archive.tar.gz?sha={COMMIT}"),
            sha256: SOURCE_SHA,
        },
        Download {
            url: format!("{PROJECT}/packages/generic/dlssnr-amd/{version}/{release}"),
            name: release,
            sha256: RELEASE_SHA,
        },
    ]
}

fn original(hash: &str) -> bool {
    ORIGINALS.iter().any(|(_, known)| *known == hash)
}

#[cfg(not(windows))]
fn unzipped(zip: &Path) -> Result<Vec<u8>, Failure> {
    tool::require("read the ZIP", &[PYTHON])?;
    let read = Command::new("python3")
        .args(["-c", UNZIP])
        .arg(zip)
        .arg(DLL_BYTES.to_string())
        .args([
            en("This ZIP has more than one nvngx_dlssnr.dll."),
            en("This ZIP has no nvngx_dlssnr.dll."),
            en("This ZIP can't be read."),
        ])
        .output()
        .at("python3")?;
    if read.status.success() {
        Ok(read.stdout)
    } else {
        let why = String::from_utf8_lossy(&read.stderr);
        Err(Failure::Requirement(why.trim().to_owned()))
    }
}

#[cfg(windows)]
fn unzipped(zip: &Path) -> Result<Vec<u8>, Failure> {
    let bytes = fs::read(zip).at(zip.display())?;
    if !bytes.starts_with(b"PK") {
        return Ok(Vec::new());
    }
    let refuse = |why: &str| Failure::Requirement(why.to_owned());
    let mut found = model::unzipped(&bytes, "nvngx_dlssnr.dll", DLL_BYTES as usize).ok_or_else(|| refuse(en("This ZIP can't be read.")))?;
    match found.len() {
        0 => Err(refuse(en("This ZIP has no nvngx_dlssnr.dll."))),
        1 => Ok(found.remove(0)),
        _ => Err(refuse(en("This ZIP has more than one nvngx_dlssnr.dll."))),
    }
}

fn refusal(dll: &[u8]) -> Refusal {
    let name: Vec<u8> = "DLSSNR".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let named = version::resource(dll)
        .is_ok_and(|info| info.windows(name.len()).any(|bytes| bytes == name));
    let Some(version) = version::file_version(dll).filter(|_| named) else {
        return Refusal::new(
            en("This file isn't nvngx_dlssnr.dll. Choose version {versions}, or its ZIP."),
            vec![("versions", VERSIONS.to_owned())],
        );
    };
    let version = version.strip_suffix(".0").unwrap_or(&version);
    if ORIGINALS.iter().any(|(known, _)| *known == version) {
        Refusal::new(
            en("This nvngx_dlssnr.dll {version} is modified or damaged. Choose NVIDIA's original file."),
            vec![("version", version.to_owned())],
        )
    } else {
        Refusal::new(
            en("This nvngx_dlssnr.dll is version {version}. Choose version {versions}."),
            vec![("version", version.to_owned()), ("versions", VERSIONS.to_owned())],
        )
    }
}

fn check(model: &Path) -> Result<String, Failure> {
    if !model.is_file() {
        return Err(Failure::Config(format!(
            "DLSSNR-AMD model input is not a file: {}",
            model.display()
        )));
    }
    let hash = tool::sha256_of(model).at(model.display())?;
    if original(&hash) {
        return Ok(hash);
    }
    let mut dll = Vec::new();
    let mut file = fs::File::open(model).at(model.display())?;
    file.by_ref()
        .take(2)
        .read_to_end(&mut dll)
        .at(model.display())?;
    if dll == b"MZ" {
        file.take(DLL_BYTES)
            .read_to_end(&mut dll)
            .at(model.display())?;
    } else {
        dll = unzipped(model)?;
        let inside = tool::sha256(&dll);
        if original(&inside) {
            return Ok(inside);
        }
    }
    Err(Failure::Refused(Box::new(refusal(&dll))))
}

pub fn plan(dir: &Path, rdna3: bool, model: Option<&Path>) -> Result<String, Failure> {
    let hash = model.map(check).transpose()?;
    if current(dir, rdna3, hash.as_deref()) {
        return Ok(format!("current in {}", dir.display()));
    }
    let source = model.map_or_else(|| MODEL.to_owned(), |file| file.display().to_string());
    Ok(format!(
        "would build the Vulkan adapter for {} in {} using {source}",
        if rdna3 { "RDNA 3" } else { "RDNA 4" },
        dir.display()
    ))
}

/// Puts all of the installation but its stamp into `ready`, and answers the hash of the DLL it was made from.
#[cfg(not(windows))]
fn fill(work: &Path, ready: &Path, rdna3: bool, chosen: Option<(std::path::PathBuf, String)>, reporter: &Reporter) -> Result<String, Failure> {
    tool::require("build DLSSNR-AMD", NEEDS)?;
    if rdna3 {
        tool::require("build DLSSNR-AMD", RDNA3_NEEDS)?;
        glslang()?;
    }
    let source = work.join("source.tar.gz");
    let release = work.join("release.tar.gz");
    let [published, code, package] = downloads();
    let (model, hash) = match chosen {
        Some(chosen) => chosen,
        None => {
            let zip = work.join(&published.name);
            reporter.installing(en("Downloading nvngx_dlssnr.dll…"));
            sdk::fetch(&published.url, published.sha256, &zip, reporter)?;
            let hash = check(&zip)?;
            (zip, hash)
        }
    };
    reporter.installing(en("Downloading DLSSNR-AMD…"));
    sdk::fetch(&code.url, code.sha256, &source, reporter)?;
    sdk::fetch(&package.url, package.sha256, &release, reporter)?;
    let root = format!("DLSSNR-AMD-{COMMIT}-{COMMIT}");
    let core = format!("{root}/linux/src/core");
    let license = format!("{root}/LICENSE");
    let tools = format!("{root}/linux/src/tools");
    let target = format!("{root}/linux/build/arch/rdna4.sh");
    let shaders = ["windows/shaders/rdna3", "windows/shaders/passes", "windows/build/build_aco_network.py"]
        .map(|path| format!("{root}/{path}"));
    tool::shows(
        Command::new("tar")
            .arg("-xf")
            .arg(source)
            .args(["--strip-components=1", "-C"])
            .arg(work)
            .args([core, tools, license, target])
            .args(rdna3.then_some(shaders).into_iter().flatten()),
        reporter,
    )
    .map_err(Failure::Build)?;
    if rdna3 {
        let patch = work.join("rdna3.patch");
        fs::write(&patch, RDNA3_PATCH).at(patch.display())?;
        tool::shows(
            Command::new("patch")
                .current_dir(work)
                .args(["--batch", "--fuzz=0", "-s", "-p1", "-i", "rdna3.patch"]),
            reporter,
        )
        .map_err(Failure::Build)?;
    }
    let package = work.join("package");
    fs::create_dir(&package).at(package.display())?;
    tool::shows(
        Command::new("tar")
            .arg("-xf")
            .arg(release)
            .arg("-C")
            .arg(&package)
            .args(["--exclude=./dlssnr-amd/lang", "--exclude=./int4/reshade", "--exclude=./int4/dlssnr-amd/int4"])
            .args(["./dlssnr-amd", "./model-tools", "./int4", "./CC_SMALL_FP8_OPTIMIZED", "./CC_SILVER_AARDWOLD_OPTIMIZED"]),
        reporter,
    )
    .map_err(Failure::Build)?;
    let data = ready.join("dlssnr-amd");
    fs::rename(package.join("dlssnr-amd"), &data).at(data.display())?;

    reporter.installing(en("Extracting the DLSSNR-AMD model…"));
    tool::shows(
        Command::new("bash")
            .arg(package.join("model-tools/extract_model.sh"))
            .arg(model)
            .arg(&data),
        reporter,
    )
    .map_err(Failure::Build)?;
    reporter.installing(en("Preparing the optimized DLSSNR-AMD models…"));
    optimize(work, &package, &data, rdna3, reporter)?;
    if rdna3 {
        rdna3_shaders(work, &data, reporter)?;
    }
    fs::rename(work.join("LICENSE"), ready.join("LICENSE")).at(ready.display())?;
    let bridge = work.join("bridge.cpp");
    fs::write(&bridge, BRIDGE).at(bridge.display())?;
    reporter.installing(en("Building the DLSSNR-AMD Vulkan adapter…"));
    compile(
        work,
        rdna3,
        &[
            "-DNR_NO_MAIN=1",
            "-DNR_INT4=1",
            "-Ilinux/src/core",
            "-fPIC",
            "-fvisibility=hidden",
            "-shared",
            "-Wl,-z,defs",
            "bridge.cpp",
            "linux/src/core/nr_runtime.cpp",
            "linux/src/core/nr_native_plan.cpp",
        ],
        &ready.join(dlssnr::library(rdna3)),
        reporter,
    )?;
    Ok(hash)
}

/// On Windows nothing is compiled on the player's PC and no Python is asked for: the adapter comes ready-made in WingVIn's
/// folder `built-in` (`dev/win/nr.sh`), and `model.rs` does what DLSSNR-AMD's scripts do.
#[cfg(windows)]
fn fill(work: &Path, ready: &Path, rdna3: bool, chosen: Option<(std::path::PathBuf, String)>, reporter: &Reporter) -> Result<String, Failure> {
    for name in [dlssnr::library(rdna3), INT4_LIBRARY, "LICENSE.txt"] {
        let ours = brought(name);
        if !ours.is_file() {
            return Err(Failure::Build(format!("{} is missing. Extract WingVIn’s package again.", ours.display())));
        }
        fs::copy(&ours, ready.join(name)).at(name)?;
    }
    let [published, _, package] = downloads();
    let (file, hash) = match chosen {
        Some(chosen) => chosen,
        None => {
            let zip = work.join(&published.name);
            reporter.installing(en("Downloading nvngx_dlssnr.dll…"));
            sdk::fetch(&published.url, published.sha256, &zip, reporter)?;
            let hash = check(&zip)?;
            (zip, hash)
        }
    };
    reporter.installing(en("Downloading DLSSNR-AMD…"));
    let release = work.join("release.tar.gz");
    sdk::fetch(&package.url, package.sha256, &release, reporter)?;
    let package = work.join("package");
    let unpacked = fs::File::open(&release).at(release.display())?;
    let mut unpacked = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(unpacked)));
    for entry in unpacked.entries().at(release.display())? {
        let mut entry = entry.at(release.display())?;
        let path = entry.path().at(release.display())?.to_string_lossy().trim_start_matches("./").to_owned();
        let wanted = ["dlssnr-amd/", "int4/", "CC_SMALL_FP8_OPTIMIZED/", "CC_SILVER_AARDWOLD_OPTIMIZED/"];
        let left = ["dlssnr-amd/lang/", "int4/reshade/", "int4/dlssnr-amd/int4/"];
        if wanted.iter().any(|w| path.starts_with(w)) && !left.iter().any(|l| path.starts_with(l)) {
            fs::create_dir_all(&package).at(package.display())?;
            // Refuses a path that leaves the folder.
            entry.unpack_in(&package).at(&path)?;
        }
    }
    let data = ready.join("dlssnr-amd");
    fs::rename(package.join("dlssnr-amd"), &data).at(data.display())?;

    reporter.installing(en("Extracting the DLSSNR-AMD model…"));
    let mut dll = fs::read(&file).at(file.display())?;
    if dll.starts_with(b"PK") {
        dll = unzipped(&file)?;
    }
    // 310.8.0 has only Silver Aardwold.
    let both = hash == ORIGINALS[0].1;
    let mut made = Vec::new();
    for (model, optimized) in [(model::SILVER, dlssnr::MODEL_SILVER_OPTIMIZED), (model::SMALL, dlssnr::MODEL_SMALL_OPTIMIZED)] {
        if !both && model.file == dlssnr::MODEL_SMALL {
            continue;
        }
        let whole = model::make(&dll, &model).ok_or_else(|| Failure::Build(format!("{} does not match the DLSSNR-AMD release", model.file)))?;
        fs::write(data.join(model.file), &whole).at(model.file)?;
        let name = optimized.trim_end_matches(".bin");
        let from = package.join(name);
        let changes = fs::read(from.join(format!("{name}.delta"))).at(name)?;
        let sum = first_word(&from.join(format!("{optimized}.sha256")))?;
        let faster = model::faster(&whole, &changes, &sum)
            .ok_or_else(|| Failure::Build(format!("{optimized} does not match the DLSSNR-AMD release")))?;
        fs::write(data.join(optimized), faster).at(optimized)?;
        made.push(name);
    }
    drop(dll);
    reporter.installing(en("Preparing the optimized DLSSNR-AMD models…"));
    if rdna3 {
        rdna3_shaders(work, &data)?;
        let _ = fs::remove_file(ready.join(INT4_LIBRARY));
        prune(&data)?;
        return Ok(hash);
    }
    let levels = package.join("int4/dlssnr-amd");
    for level in fs::read_dir(&levels).at(levels.display())? {
        let level = level.at(levels.display())?;
        let name = level.file_name();
        if made.iter().any(|model| name.to_string_lossy().starts_with(&format!("{model}-"))) {
            fs::rename(level.path(), data.join(&name)).at(data.display())?;
        }
    }
    for int4 in INT4.iter().filter(|int4| made.contains(&int4.model)) {
        let output = data.join(int4.weights);
        let mut words = vec!["dlssnr-int4-weights".to_owned(), "--network".to_owned(), int4.model.to_owned()];
        if int4.sink {
            words.push("--sink".to_owned());
        }
        for path in [data.join(format!("{}.bin", int4.model)), data.join(format!("{}-ultra", int4.model)), output.clone()] {
            words.push(path.to_string_lossy().into_owned());
        }
        let known = first_word(&package.join("int4").join(format!("{}.sha256", int4.weights)))?;
        let fits = four_bits(&ready.join(INT4_LIBRARY), &words)
            .and_then(|()| tool::sha256_of(&output).map_err(|why| why.to_string()))
            .and_then(|sum| if sum == known { Ok(()) } else { Err("it does not match the release".to_owned()) });
        // Without these weights the runtime stays at a level that has no int4 layers.
        if let Err(why) = fits {
            reporter.note(&format!("DLSSNR-AMD: {} is left out: {why}", int4.weights));
            let _ = fs::remove_file(&output);
        }
    }
    let _ = fs::remove_file(ready.join(INT4_LIBRARY));
    prune(&data)?;
    Ok(hash)
}

#[cfg(windows)]
const INT4_LIBRARY: &str = "pengvin-dlssnr-int4.dll";

#[cfg(windows)]
fn first_word(file: &Path) -> Result<String, Failure> {
    let text = fs::read_to_string(file).at(file.display())?;
    Ok(text.split_whitespace().next().unwrap_or_default().to_owned())
}

/// DLSSNR-AMD's own program for the weights with four bits, called in its library; it catches its own errors.
#[cfg(windows)]
fn four_bits(library: &Path, words: &[String]) -> Result<(), String> {
    use pengvin_linux::winapi::{FreeLibrary, GetProcAddress, LoadLibraryW, to_wide};
    let words: Vec<_> = words.iter().map(|w| std::ffi::CString::new(w.as_str()).map_err(|why| why.to_string())).collect::<Result<_, _>>()?;
    let mut list: Vec<*mut std::ffi::c_char> = words.iter().map(|w| w.as_ptr().cast_mut()).collect();
    list.push(std::ptr::null_mut());
    let last = || std::io::Error::last_os_error().to_string();
    // SAFETY: our own library from the package; the words live through the call, and it only reads them.
    unsafe {
        let module = LoadLibraryW(to_wide(&library.to_string_lossy()).as_ptr());
        if module.is_null() {
            return Err(last());
        }
        let run = GetProcAddress(module, c"pengvin_dlssnr_int4_v1".as_ptr().cast());
        if run.is_null() {
            return Err(last());
        }
        let run: unsafe extern "C" fn(i32, *mut *mut std::ffi::c_char) -> i32 = std::mem::transmute(run);
        let code = run(words.len() as i32, list.as_mut_ptr());
        FreeLibrary(module);
        if code == 0 { Ok(()) } else { Err(format!("the weights were not made ({code})")) }
    }
}

pub fn install(dir: &Path, rdna3: bool, model: Option<&Path>, reporter: &Reporter) -> Result<(), Failure> {
    let chosen = match model {
        Some(file) => {
            let file = file.canonicalize().at(file.display())?;
            reporter.installing(en("Checking nvngx_dlssnr.dll…"));
            let hash = check(&file)?;
            Some((file, hash))
        }
        None => None,
    };
    if current(dir, rdna3, chosen.as_ref().map(|(_, hash)| hash.as_str())) {
        reporter.note(&format!("DLSSNR-AMD: current in {}", dir.display()));
        return Ok(());
    }
    let parent = dir.parent().expect("DLSSNR-AMD lives under deps");
    let work = tempfile::tempdir_in(parent).at(parent.display())?;
    let ready = work.path().join("install");
    fs::create_dir(&ready).at(ready.display())?;
    let hash = fill(work.path(), &ready, rdna3, chosen, reporter)?;
    fs::write(ready.join(dlssnr::BUILD_STAMP), build_stamp(&hash, &adapter(rdna3), rdna3)).at(ready.display())?;
    if !dlssnr::installed(&ready, rdna3) || crate::run::child::stopped() {
        return Err(Failure::Build(
            "DLSSNR-AMD installation did not complete".into(),
        ));
    }
    #[cfg(unix)]
    if dir.try_exists().at(dir.display())? {
        let from = CString::new(ready.as_os_str().as_bytes())
            .map_err(|why| Failure::Config(why.to_string()))?;
        let to = CString::new(dir.as_os_str().as_bytes())
            .map_err(|why| Failure::Config(why.to_string()))?;
        // SAFETY: both paths are terminated and on the same filesystem under the setup lock.
        if unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_EXCHANGE,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error()).at(dir.display());
        }
    } else {
        fs::rename(&ready, dir).at(dir.display())?;
    }
    // No exchange of two folders on Windows: the old one steps aside first.
    #[cfg(windows)]
    {
        let old = dir.with_extension("old");
        let _ = fs::remove_dir_all(&old);
        if dir.try_exists().at(dir.display())? {
            fs::rename(dir, &old).at(dir.display())?;
        }
        fs::rename(&ready, dir).at(dir.display())?;
        let _ = fs::remove_dir_all(&old);
    }
    reporter.note(&format!("DLSSNR-AMD: installed in {}", dir.display()));
    Ok(())
}
