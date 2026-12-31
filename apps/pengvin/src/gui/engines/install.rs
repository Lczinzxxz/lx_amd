//! The Windows packages that can travel with the portable launcher.
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Package {
    name: &'static str,
    url: &'static str,
    size: u64,
    sha256: &'static str,
    folder: &'static str,
    contents: &'static str,
    entry: &'static str,
    support: &'static [&'static str],
}

const SHELL: Package = Package {
    name: "PowerShell",
    url: "https://github.com/PowerShell/PowerShell/releases/download/v7.6.11/PowerShell-7.6.11-win-x64.zip",
    size: 109_631_526,
    sha256: "6be9b24d7675e053209e4c7a388f01524d95c8eb083523b45ee40523d91a463a",
    folder: "powershell-7.6.11",
    contents: "",
    entry: "pwsh.exe",
    support: &["pwsh.dll", "pwsh.runtimeconfig.json"],
};

const DXR: Package = Package {
    name: "LX DXR",
    url: "https://github.com/Lczinzxxz/lx_amd/releases/download/2.0.3.50/lx_amd-atualizacao.zip",
    size: 221_909_035,
    sha256: "484dcd00d71c7ba21e0b9564fe1d27478bec914ea28a7949a46e0f818e5a03a2",
    folder: "lx-dxr",
    contents: "versoes/2.0.3.50",
    entry: "Abrir-lx_amd.cmd",
    support: &["launcher/lx_amd.ps1", "versao-portavel.txt", "motores/dxr"],
};

const DIRETO: Package = Package {
    name: "LX Direto",
    url: "https://github.com/ka1qux/clancy-larp/releases/download/v3.1.16/Clancy-3.1.16.zip",
    size: 51_126_756,
    sha256: "0ccfea85a7cdf3c59435d809e3d7dbddd0e0491dc20d9fe2799387c349c9d3b7",
    folder: "lx-direto-3.1.16",
    contents: "",
    entry: "Clancy Launcher.exe",
    support: &["VERSION", "bin"],
};

#[derive(Clone, Copy)]
pub(super) enum Progress {
    Download(&'static str, u64, u64),
    Extract(&'static str),
}

impl Package {
    fn files_present(&self, folder: &Path) -> bool {
        let content = folder.join(self.contents);
        content.join(self.entry).is_file()
            && self.support.iter().all(|name| content.join(name).exists())
    }

    fn entry_at(&self, motors: &Path) -> PathBuf {
        motors
            .join(self.folder)
            .join(self.contents)
            .join(self.entry)
    }
}

pub(super) fn engines(root: &Path) -> [(PathBuf, bool); 2] {
    let motors = root.join("motores");
    [
        (
            DXR.entry_at(&motors),
            DXR.files_present(&motors.join(DXR.folder))
                && SHELL.files_present(&motors.join(SHELL.folder)),
        ),
        (
            DIRETO.entry_at(&motors),
            DIRETO.files_present(&motors.join(DIRETO.folder)),
        ),
    ]
}

pub(super) fn shell(root: &Path) -> Option<PathBuf> {
    let motors = root.join("motores");
    SHELL
        .files_present(&motors.join(SHELL.folder))
        .then(|| SHELL.entry_at(&motors))
}

fn ordinary_folder(folder: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(folder) {
        Ok(item) if item.is_dir() && item.file_attributes() & 0x400 == 0 => Ok(true),
        Ok(_) => Err(format!("Invalid engine folder: {}", folder.display())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn install_all(root: &Path, mut progress: impl FnMut(Progress)) -> Result<(), String> {
    let motors = root.join("motores");
    if !ordinary_folder(&motors)? {
        fs::create_dir_all(&motors).map_err(|error| error.to_string())?;
    }
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let tar = PathBuf::from(system).join("System32/tar.exe");
    let mut errors = Vec::new();
    for package in [&SHELL, &DXR, &DIRETO] {
        if let Err(error) = install_one(package, &motors, &tar, &mut progress) {
            errors.push(format!("{}: {error}", package.name));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

fn install_one(
    package: &Package,
    motors: &Path,
    tar: &Path,
    progress: &mut impl FnMut(Progress),
) -> Result<(), String> {
    let destination = motors.join(package.folder);
    if ordinary_folder(&destination)? {
        return if package.files_present(&destination) {
            Ok(())
        } else {
            Err(format!(
                "Incomplete engine folder: {}",
                destination.display()
            ))
        };
    }

    let stage = tempfile::Builder::new()
        .prefix(".lx-instalar-")
        .tempdir_in(motors)
        .map_err(|error| error.to_string())?;
    let archive = stage.path().join("engine.zip");
    {
        let mut file = File::create_new(&archive).map_err(|error| error.to_string())?;
        let mut last = None;
        pengvin_update::lx::download_verified(
            package.url,
            package.size,
            package.sha256,
            &mut file,
            |received, size| {
                let percent = received * 100 / size;
                if last != Some(percent) {
                    last = Some(percent);
                    progress(Progress::Download(package.name, received, size));
                }
                true
            },
        )?;
    }
    progress(Progress::Extract(package.name));
    let unpacked = stage.path().join("package");
    let files = unpacked.join(package.contents);
    fs::create_dir_all(&files).map_err(|error| error.to_string())?;
    // These exact archives are pinned above. The system extractor does not come from PATH or the portable folder.
    let extracted = Command::new(tar)
        .creation_flags(0x0800_0000)
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(&files)
        .output()
        .map_err(|error| format!("Windows tar: {error}"))?;
    if !extracted.status.success() {
        return Err(String::from_utf8_lossy(&extracted.stderr).trim().to_owned());
    }
    if !package.files_present(&unpacked) {
        return Err("The verified archive has no launcher or runtime files.".into());
    }
    match fs::rename(&unpacked, &destination) {
        Ok(()) => Ok(()),
        // Another copy of the launcher may already have finished installing this exact package.
        Err(_) if ordinary_folder(&destination)? && package.files_present(&destination) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
