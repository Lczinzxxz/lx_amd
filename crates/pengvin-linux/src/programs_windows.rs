//! Programs for mods on Windows. The title's process has the machine's network and closes no card
//! file by inheritance here, so programs start from it directly: no helper, and
//! `ProgramRun::NETWORK` is a permission the host checks, not a wall around the program.
//!
//! Outputs past the errors are descriptors 3 on in the Microsoft C runtime's way (the start-up
//! block every program linked with it reads), so `ffmpeg pipe:3` writes there as on Linux.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use crate::winapi::{self, BOOL, HANDLE};

pub const HELPER: &str = "programs-helper";
pub const OFFLINE: &str = "offline";
pub const MOST_EXTRA: usize = 8;
pub const MOST_ARGUMENTS: usize = 64 << 10;

pub struct Started {
    pub pid: u32,
    pub output: std::fs::File,
    pub errors: std::fs::File,
    pub extra: Vec<std::fs::File>,
}

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: *mut c_void,
    inherit: BOOL,
}

#[repr(C)]
struct StartupInfo {
    size: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    place: [u32; 7],
    flags: u32,
    show: u16,
    runtime_bytes: u16,
    runtime: *mut u8,
    input: HANDLE,
    output: HANDLE,
    errors: HANDLE,
    attributes: *mut c_void,
}

#[repr(C)]
struct ProcessInformation {
    process: HANDLE,
    thread: HANDLE,
    pid: u32,
    tid: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreatePipe(read: *mut HANDLE, write: *mut HANDLE, attributes: *const SecurityAttributes, size: u32) -> BOOL;
    fn CreateFileW(name: *const u16, access: u32, share: u32, attributes: *const SecurityAttributes, how: u32, flags: u32, template: HANDLE) -> HANDLE;
    fn DuplicateHandle(from: HANDLE, handle: HANDLE, to: HANDLE, made: *mut HANDLE, access: u32, inherit: BOOL, options: u32) -> BOOL;
    fn SetHandleInformation(handle: HANDLE, mask: u32, flags: u32) -> BOOL;
    fn InitializeProcThreadAttributeList(list: *mut c_void, count: u32, flags: u32, size: *mut usize) -> BOOL;
    fn UpdateProcThreadAttribute(list: *mut c_void, flags: u32, attribute: usize, value: *const c_void, size: usize, old: *mut c_void, returned: *mut usize) -> BOOL;
    fn DeleteProcThreadAttributeList(list: *mut c_void);
    fn CreateProcessW(app: *const u16, line: *mut u16, process: *const c_void, thread: *const c_void, inherit: BOOL, flags: u32, environment: *const c_void, folder: *const u16, startup: *const StartupInfo, made: *mut ProcessInformation) -> BOOL;
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> HANDLE;
    fn SetInformationJobObject(job: HANDLE, class: u32, info: *const c_void, size: u32) -> BOOL;
    fn AssignProcessToJobObject(job: HANDLE, process: HANDLE) -> BOOL;
}

fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: a handle a successful call just made, owned by no one else.
    unsafe { OwnedHandle::from_raw_handle(handle.cast()) }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    handle.as_raw_handle().cast()
}

/// Our read end, and the program's write end, which it alone inherits.
fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    const INHERIT: u32 = 1;
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: both are written on success.
    if unsafe { CreatePipe(&mut read, &mut write, null(), 1 << 16) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let (read, write) = (owned(read), owned(write));
    // SAFETY: a live handle.
    if unsafe { SetHandleInformation(raw(&write), INHERIT, INHERIT) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((read, write))
}

fn input_of(input: Option<BorrowedHandle<'_>>) -> io::Result<OwnedHandle> {
    let mut made = null_mut();
    if let Some(input) = input {
        const SAME_ACCESS: u32 = 2;
        // SAFETY: the pseudo handle of this process, and a handle the caller holds open.
        let ok = unsafe {
            let here = winapi::GetCurrentProcess();
            DuplicateHandle(here, input.as_raw_handle().cast(), here, &mut made, 0, 1, SAME_ACCESS)
        };
        return if ok != 0 { Ok(owned(made)) } else { Err(io::Error::last_os_error()) };
    }
    const READ: u32 = 0x8000_0000;
    let inherited = SecurityAttributes { length: size_of::<SecurityAttributes>() as u32, descriptor: null_mut(), inherit: 1 };
    let name = winapi::to_wide("NUL");
    // SAFETY: a name ended by a zero, and attributes that live for the call.
    let made = unsafe { CreateFileW(name.as_ptr(), READ, 3, &inherited, 3, 0, null_mut()) };
    if made == winapi::INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) } else { Ok(owned(made)) }
}

/// `argument` as `CommandLineToArgvW` and the C runtime read it back, in quotes only where it needs them: some
/// programs (`cmd`) do not know their own options in quotes.
fn quote(line: &mut Vec<u16>, argument: &str) {
    if !line.is_empty() {
        line.push(u16::from(b' '));
    }
    if !argument.is_empty() && !argument.contains([' ', '\t', '\n', '\u{b}', '"']) {
        line.extend(argument.encode_utf16());
        return;
    }
    line.push(u16::from(b'"'));
    let mut slashes = 0;
    for unit in argument.encode_utf16() {
        if unit == u16::from(b'\\') {
            slashes += 1;
        } else {
            if unit == u16::from(b'"') {
                line.extend(std::iter::repeat_n(u16::from(b'\\'), slashes + 1));
            }
            slashes = 0;
        }
        line.push(unit);
    }
    line.extend(std::iter::repeat_n(u16::from(b'\\'), slashes));
    line.push(u16::from(b'"'));
}

/// The start-up block of the Microsoft C runtime: how many descriptors, what each is, its handle.
fn runtime_block(handles: &[HANDLE]) -> Vec<u8> {
    const OPEN: u8 = 0x01;
    const PIPE: u8 = 0x08;
    let mut block = (handles.len() as u32).to_le_bytes().to_vec();
    block.extend(handles.iter().map(|_| OPEN | PIPE));
    for &handle in handles {
        block.extend((handle as usize).to_le_bytes());
    }
    block
}

/// Ends the programs still running when this process ends, however it ends.
fn job() -> Option<HANDLE> {
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| {
        const EXTENDED: u32 = 9;
        const KILL_ON_CLOSE: u32 = 0x2000;
        // `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`: 144 bytes, `LimitFlags` at 16.
        let mut limits = [0u64; 18];
        limits[2] = u64::from(KILL_ON_CLOSE);
        // SAFETY: `limits` has the size and the alignment asked for.
        unsafe {
            let job = CreateJobObjectW(null(), null());
            if !job.is_null() && SetInformationJobObject(job, EXTENDED, limits.as_ptr().cast(), size_of_val(&limits) as u32) == 0 {
                winapi::CloseHandle(job);
                return 0;
            }
            job as usize
        }
    });
    (job != 0).then_some(job as HANDLE)
}

/// Starts `argv[0]`, found as Windows finds programs (`PATH` last, `.exe` added), with the rest as its arguments.
pub fn run(argv: &[&str], input: Option<BorrowedHandle<'_>>, extra: usize) -> io::Result<Started> {
    let invalid = || io::Error::from_raw_os_error(libc::EINVAL);
    let program = argv.first().filter(|p| !p.is_empty()).ok_or_else(invalid)?;
    let script = program.rsplit_once('.').is_some_and(|(_, e)| e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd"));
    // `cmd.exe` reads a script's arguments by rules of its own, which no quoting is safe under.
    if script || extra > MOST_EXTRA || argv.iter().any(|a| a.contains('\0')) || program.contains('"') {
        return Err(invalid());
    }
    let mut line = Vec::new();
    for argument in argv {
        quote(&mut line, argument);
    }
    line.push(0);
    // The longest command line Windows takes.
    if line.len() > 32767 {
        return Err(io::Error::from_raw_os_error(libc::E2BIG));
    }
    let input = input_of(input)?;
    let mut ours = Vec::new();
    let mut theirs = vec![input];
    for _ in 0..2 + extra {
        let (read, write) = pipe()?;
        ours.push(std::fs::File::from(read));
        theirs.push(write);
    }
    let handles: Vec<HANDLE> = theirs.iter().map(raw).collect();
    let mut runtime = runtime_block(&handles);

    const HANDLE_LIST: usize = 0x20002;
    let mut size = 0;
    // SAFETY: a null list asks for the size.
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
    let mut list = vec![0u64; size.div_ceil(8)];
    let attributes: *mut c_void = list.as_mut_ptr().cast();
    // SAFETY: `list` has the bytes asked for; `handles` outlives the list.
    unsafe {
        if InitializeProcThreadAttributeList(attributes, 1, 0, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        if UpdateProcThreadAttribute(attributes, 0, HANDLE_LIST, handles.as_ptr().cast(), size_of_val(&handles[..]), null_mut(), null_mut()) == 0 {
            let why = io::Error::last_os_error();
            DeleteProcThreadAttributeList(attributes);
            return Err(why);
        }
    }
    const STD_HANDLES: u32 = 0x100;
    const SUSPENDED: u32 = 0x4;
    const EXTENDED: u32 = 0x8_0000;
    const NO_WINDOW: u32 = 0x0800_0000;
    let startup = StartupInfo {
        size: size_of::<StartupInfo>() as u32,
        reserved: null_mut(),
        desktop: null_mut(),
        title: null_mut(),
        place: [0; 7],
        flags: STD_HANDLES,
        show: 0,
        runtime_bytes: runtime.len() as u16,
        runtime: runtime.as_mut_ptr(),
        input: handles[0],
        output: handles[1],
        errors: handles[2],
        attributes,
    };
    let mut made = ProcessInformation { process: null_mut(), thread: null_mut(), pid: 0, tid: 0 };
    // SAFETY: everything pointed at lives for the call; `line` is writable and ended by a zero.
    let ok = unsafe { CreateProcessW(null(), line.as_mut_ptr(), null(), null(), 1, SUSPENDED | EXTENDED | NO_WINDOW, null(), null(), &startup, &mut made) };
    let why = io::Error::last_os_error();
    // SAFETY: made above.
    unsafe { DeleteProcThreadAttributeList(attributes) };
    if ok == 0 {
        // No such file, path or program: the errno Linux gives.
        return Err(match why.raw_os_error() {
            Some(2 | 3 | 193) => io::Error::from_raw_os_error(libc::ENOENT),
            Some(5) => io::Error::from_raw_os_error(libc::EACCES),
            _ => io::Error::from_raw_os_error(libc::EIO),
        });
    }
    let (process, thread) = (owned(made.process), owned(made.thread));
    // SAFETY: live handles.
    unsafe {
        if let Some(job) = job() {
            AssignProcessToJobObject(job, raw(&process));
        }
        winapi::ResumeThread(raw(&thread));
    }
    let extra = ours.split_off(2);
    let errors = ours.pop().expect("two were made");
    let output = ours.pop().expect("two were made");
    Ok(Started { pid: made.pid, output, errors, extra })
}

pub fn serve(_offline: bool) -> ! {
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn text(mut file: std::fs::File) -> String {
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    }

    #[test]
    fn a_program_runs_with_its_outputs() {
        let started = run(&["cmd", "/c", "echo out& echo err 1>&2"], None, 0).unwrap();
        assert_eq!(text(started.output).trim(), "out");
        assert_eq!(text(started.errors).trim(), "err");
    }

    #[test]
    fn a_missing_program_is_told_apart() {
        let why = run(&["no-such-program-here"], None, 0).err().unwrap();
        assert_eq!(why.raw_os_error(), Some(libc::ENOENT));
        assert!(run(&["x.bat"], None, 0).is_err());
    }

    #[test]
    fn arguments_are_quoted_as_the_runtime_reads_them() {
        let quoted = |argument: &str| {
            let mut line = Vec::new();
            quote(&mut line, argument);
            String::from_utf16(&line).unwrap()
        };
        assert_eq!(quoted("a b"), r#""a b""#);
        assert_eq!(quoted(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quoted(r"C:\a b\"), r#""C:\a b\\""#);
        assert_eq!((quoted("/c").as_str(), quoted("").as_str(), quoted(r"C:\a\").as_str()), ("/c", "\"\"", r"C:\a\"));
        assert_eq!(quoted(r#"\\""#), r#""\\\\\"""#);
    }

    #[test]
    fn input_reaches_the_program_and_extras_open() {
        let (read, write) = pipe().unwrap();
        std::io::Write::write_all(&mut std::fs::File::from(write), b"b\r\na\r\n").unwrap();
        use std::os::windows::io::AsHandle;
        let started = run(&["sort"], Some(read.as_handle()), 2).unwrap();
        assert_eq!(text(started.output), "a\r\nb\r\n");
        assert_eq!(started.extra.len(), 2);
        assert!(started.extra.into_iter().all(|extra| text(extra).is_empty()));
    }
}
