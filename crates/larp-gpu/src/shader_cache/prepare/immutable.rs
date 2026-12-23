//! Read the exact cache generation under Windows sharing rules, without repair.
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

#[cfg(test)]
use super::super::HostShader;
use super::valid_entry;

const FILE_SHARE_READ: u32 = 0x1;
#[cfg(test)]
const FILE_SHARE_DELETE: u32 = 0x4;

/// The Prepare proof checks a path, so it also denies rename and replacement.
/// P83's reopen receipt is allowed to keep an older generation after rename.
#[derive(Clone, Copy)]
enum Sharing {
    CurrentPath,
    #[cfg(test)]
    OriginalGeneration,
}

fn open_immutable(path: &Path, sharing: Sharing) -> io::Result<File> {
    let share = match sharing {
        Sharing::CurrentPath => FILE_SHARE_READ,
        #[cfg(test)]
        Sharing::OriginalGeneration => FILE_SHARE_READ | FILE_SHARE_DELETE,
    };
    OpenOptions::new().read(true).share_mode(share).open(path)
}

const MAX_ENTRY_BYTES: usize = 64 << 20;

fn read_entry(file: &File) -> io::Result<Option<Vec<u8>>> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ENTRY_BYTES as u64 {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(meta.len() + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 == meta.len()).then_some(bytes))
}

/// Keeps the verified files at their cache keys until the marker is published.
/// Holding no decoded DXIL here keeps memory use proportional to open handles.
#[derive(Default)]
pub(super) struct ProofFiles(Vec<File>);

/// Bound kernel handles on unusually large catalogs. The marker is optional.
const MAX_PINNED_FILES: usize = 128 * 1024;

impl ProofFiles {
    pub(super) fn pin(&mut self, path: &Path) -> bool {
        if self.0.len() == MAX_PINNED_FILES {
            return false;
        }
        let verified = (|| -> io::Result<Option<File>> {
            let file = open_immutable(path, Sharing::CurrentPath)?;
            Ok(read_entry(&file)?.filter(|bytes| valid_entry(bytes)).map(|_| file))
        })();
        if let Ok(Some(file)) = verified {
            self.0.push(file);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
fn read_verified_generation(path: &Path, expected: &HostShader) -> io::Result<Option<File>> {
    let file = open_immutable(path, Sharing::OriginalGeneration)?;
    let encoded = super::super::encode(expected);
    Ok(read_entry(&file)?.filter(|entry| *entry == encoded).map(|_| file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Barrier;

    const SHARING_VIOLATION: i32 = 32;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let at = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("lx-p83-prepare-{at}-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn prepare_keeps_the_verified_generation_at_its_key_until_publication() {
        let scratch = Scratch::new();
        let path = scratch.0.join("issued-key");
        let moved = scratch.0.join("renamed-key");
        let shader = larp_shader::emit::host::stub_ps();
        let original = super::super::super::encode(&shader);
        std::fs::write(&path, &original).unwrap();

        let mut pinned = ProofFiles::default();
        assert!(pinned.pin(&path));
        let barrier = Barrier::new(9);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    barrier.wait();
                    let mut checked = ProofFiles::default();
                    assert!(checked.pin(&path));
                    assert_eq!(std::fs::read(&path).unwrap(), original);
                });
            }
            barrier.wait();
            assert_eq!(OpenOptions::new().write(true).open(&path).unwrap_err().raw_os_error(), Some(SHARING_VIOLATION));
            assert!(std::fs::rename(&path, &moved).is_err());
        });
        assert!(std::fs::remove_file(&path).is_err());
        assert!(!moved.exists());
        drop(pinned);
        std::fs::rename(&path, &moved).unwrap();
        assert!(!ProofFiles::default().pin(&path));
        assert_eq!(std::fs::read(&moved).unwrap(), original);
    }

    #[test]
    fn p83_original_handle_can_survive_a_rename_but_prepare_proves_the_current_path() {
        let scratch = Scratch::new();
        let path = scratch.0.join("issued-key");
        let old_path = scratch.0.join("old-generation");
        let shader = larp_shader::emit::host::stub_ps();
        let original = super::super::super::encode(&shader);
        std::fs::write(&path, &original).unwrap();
        let held = read_verified_generation(&path, &shader).unwrap().unwrap();
        let denied = OpenOptions::new().write(true).open(&path).unwrap_err();
        assert_eq!(denied.raw_os_error(), Some(SHARING_VIOLATION));

        std::fs::rename(&path, old_path).unwrap();
        let mut damaged = original.clone();
        // Encoded data begins with VSH1, stage, length, then the DXBC digest.
        damaged[16] ^= 1;
        std::fs::write(&path, &damaged).unwrap();
        use std::io::{Seek, SeekFrom};
        (&held).seek(SeekFrom::Start(0)).unwrap();
        assert_eq!(read_entry(&held).unwrap().unwrap(), original);
        assert!(!ProofFiles::default().pin(&path));
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
        assert!(read_verified_generation(&path, &shader).unwrap().is_none());
    }
}
