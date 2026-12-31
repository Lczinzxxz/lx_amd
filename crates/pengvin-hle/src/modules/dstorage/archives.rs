use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, TryLockError};

use pengvin_core::diagnostics::FileFault;
use pengvin_game::archives::Host;
use pengvin_win32::fs::{self, HANDLE};

use super::disk::{self, Again};
use super::{Files, HAS_MOD_OVERRIDES, NOTES, ON_FILE_FAULT, OPENED_FILES, noted};

const INDEX: u64 = 1 << 20;
const DIRECT_FILE_SIZE: usize = 0x8;
const DIRECT_FILE_HANDLE: usize = 0x30;

pub const ARCHIVES: Host = Host {
    refused,
    batch_refused,
    unopened,
    pack_refused,
    note,
};

fn direct_file(file: usize) -> Option<fs::Opened> {
    if u32::try_from(file).is_ok() || !file.is_multiple_of(8) || file == usize::MAX {
        return None;
    }
    let object = unsafe { *(file as *const usize) };
    let ours = OPENED_FILES.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(opened, _)| *opened == object);
    ours.then(|| unsafe { *((file + DIRECT_FILE_HANDLE) as *const HANDLE) }).and_then(fs::opened)
}

fn refused(handle: HANDLE, name: &str, retry: &mut dyn FnMut() -> bool) {
    let Some(open) = fs::opened(handle).or_else(|| direct_file(handle as usize)) else {
        let found = if retry() { "was accepted when read again" } else { "was refused twice" };
        let note = format!("{name}: the index {found} (unknown file handle)");
        tracing::warn!("archives: {note}");
        noted(note);
        return;
    };
    if !open.name.eq_ignore_ascii_case(name) {
        let note = format!("{name}: the index was refused (handle opened as {})", open.name);
        tracing::warn!("archives: {note}");
        noted(note);
        return;
    }
    let files = Files::new(open.file);
    let size = files.first.metadata().map_or(0, |file| file.len().min(INDEX));
    let again = Again::read(&files, 0, size as usize);
    let accepted = retry();
    let (found, fault) = match &again {
        Ok(again) if accepted => (format!("was accepted when read again{}", again.cached()), None),
        Ok(again) => (format!("is damaged on the disk{}", again.cached()), Some(FileFault::Damaged)),
        Err(error) => (format!("could not be read again: {error}"), (!accepted).then_some(FileFault::Unreadable)),
    };
    let note = format!("{name}: the index the title refused {found} ({})", disk::filesystem(&files));
    tracing::warn!("archives: {note}");
    if open.edited {
        noted(format!("{note} (modified by a mod)"));
        return;
    }
    noted(note);
    if let Some(fault) = fault {
        tell(name, fault);
    }
}

fn batch_refused(
    handle: HANDLE,
    path: &str,
    at: Option<(u64, usize)>,
    retry: &mut dyn FnMut(&[u8]) -> bool,
) {
    let Some(open) = fs::opened(handle).or_else(|| direct_file(handle as usize)) else {
        batch_note(format!("{path}: the index was refused (unknown file handle)"));
        return;
    };
    let within = format!("{path} in {}: the index the title refused", open.name);
    let edited = open.edited || HAS_MOD_OVERRIDES.load(Ordering::Acquire);
    let (offset, len) = match at {
        Some(at) if !edited => at,
        _ => {
            let why = if at.is_some() {
                "modified by a mod"
            } else {
                "no read of it from the disk was seen"
            };
            batch_note(format!("{within} was not read again ({why})"));
            return;
        }
    };
    let files = Files::new(open.file);
    let again = Again::read(&files, offset, len);
    let accepted = again.as_ref().is_ok_and(|again| retry(&again.bytes));
    let (found, fault) = match &again {
        Ok(again) if accepted => (
            format!("was accepted when read again{}", again.cached()),
            None,
        ),
        Ok(again) => (
            format!("is damaged on the disk{}", again.cached()),
            Some(FileFault::Damaged),
        ),
        Err(error) => (
            format!("could not be read again: {error}"),
            Some(FileFault::Unreadable),
        ),
    };
    batch_note(format!(
        "{within} {found} ({offset:#x}+{len:#x}, {})",
        disk::filesystem(&files)
    ));
    if let Some(fault) = fault {
        static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
        if !told.contains(&open.name) {
            told.push(open.name.clone());
            tell(&open.name, fault);
        }
    }
}

fn batch_note(note: String) {
    static NOTED: AtomicU32 = AtomicU32::new(0);
    tracing::warn!("archives: {note}");
    if NOTED.fetch_add(1, Ordering::Relaxed) < NOTES {
        noted(note);
    }
}

fn pack_refused(path: Option<&str>, mount: Option<&str>, kind: u32) {
    let note = match (path, mount) {
        (Some(path), Some(mount)) => format!("{path}: the title refused this pack (mount {mount}, kind {kind:#010x})"),
        (Some(path), None) => format!("{path}: the title refused this pack (kind {kind:#010x})"),
        (None, Some(mount)) => format!("pack at {mount}: the title refused it (kind {kind:#010x})"),
        (None, None) if kind == 0 => "the title refused a null pack entry".to_owned(),
        (None, None) => format!("the title refused a pack entry (kind {kind:#010x})"),
    };
    tracing::warn!("archives: {note}");
    noted(note);
}

fn note(text: String) {
    noted(text);
}

fn unopened(name: &str, fault: FileFault) {
    let note = match fault {
        FileFault::Missing => format!("{name}: the title needs it and it is missing"),
        FileFault::Damaged | FileFault::Unreadable => format!("{name}: the title needs it and could not open it"),
    };
    tracing::warn!("archives: {note}");
    noted(note);
    tell(name, fault);
}

fn tell(name: &str, fault: FileFault) {
    if let Some(tell) = ON_FILE_FAULT.get() {
        tell(name, fault);
    }
}

fn peek_u64(at: usize) -> Option<u64> {
    let mut bytes = [0u8; size_of::<u64>()];
    pengvin_linux::fault::read(at, &mut bytes).then(|| u64::from_le_bytes(bytes))
}

fn leaf(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn opened_name(object: usize) -> Option<String> {
    let find = |files: &[(usize, String)]| {
        files
            .iter()
            .rev()
            .find(|(opened, _)| *opened == object)
            .map(|(_, path)| leaf(path).to_owned())
    };
    match OPENED_FILES.try_lock() {
        Ok(files) => find(&files),
        Err(TryLockError::Poisoned(poisoned)) => find(&poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

pub fn explain_exhausted_chunks(record: usize, details: &str) -> String {
    let name = peek_u64(record).and_then(|object| opened_name(object as usize));
    let name = name.as_deref().unwrap_or("unknown archive");
    let note = format!("{name}: {details}");
    noted(note.clone());
    note
}

pub fn explain_read_past_end(record: usize, offset: u64, size: u64) -> Option<String> {
    if record == 0 || !record.is_multiple_of(8) {
        return None;
    }
    let object = peek_u64(record)? as usize;
    let recorded = peek_u64(record.checked_add(DIRECT_FILE_SIZE)?)?;
    let handle = peek_u64(record.checked_add(DIRECT_FILE_HANDLE)?)? as HANDLE;

    let opened_name = opened_name(object);

    let open = fs::opened(handle).filter(|open| {
        opened_name
            .as_deref()
            .is_some_and(|name| open.name.eq_ignore_ascii_case(name))
    });

    let Some(open) = open else {
        let note = match opened_name {
            Some(name) => format!("{name}: read of {offset:#x}+{size:#x} passes the recorded size {recorded:#x}"),
            None => format!("dstorage: read of {offset:#x}+{size:#x} passes the recorded size {recorded:#x} (unknown file)"),
        };
        noted(note.clone());
        return Some(note);
    };

    let name = open.name;
    let edited = open.edited || HAS_MOD_OVERRIDES.load(Ordering::Acquire);
    let files = Files::new(open.file);
    let actual = files.first.metadata().ok().map(|meta| meta.len());
    let fs = disk::filesystem(&files);

    let mut note = match actual {
        Some(disk_len) if disk_len == recorded => {
            format!("{name}: read of {offset:#x}+{size:#x} passes the file's end at {recorded:#x} ({fs})")
        }
        Some(disk_len) => format!(
            "{name}: read of {offset:#x}+{size:#x} passes the recorded size {recorded:#x} (file is {disk_len:#x} bytes on disk, {fs})"
        ),
        None => format!("{name}: read of {offset:#x}+{size:#x} passes the recorded size {recorded:#x} ({fs})"),
    };
    if edited {
        note.push_str(" (modified by a mod)");
        noted(note.clone());
        return Some(note);
    }
    noted(note.clone());
    if actual.is_some_and(|disk_len| offset.checked_add(size).is_some_and(|end| end > disk_len)) {
        tell(&name, FileFault::Damaged);
    }
    Some(note)
}
