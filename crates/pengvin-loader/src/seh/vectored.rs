use std::ffi::c_void;
use pengvin_probe::Mutex;

struct Handler {
    id: usize,
    routine: usize,
}

static HANDLERS: Mutex<Vec<Handler>> = Mutex::new(Vec::new());
static NEXT: Mutex<usize> = Mutex::new(1);

static HOST: Mutex<Vec<usize>> = Mutex::new(Vec::new());

pub type HostHandler = unsafe extern "win64" fn(pointers: *mut c_void) -> i32;

/// Sees every exception of the title's natively before the title's own vectored handlers, in the order added.
pub fn add_host_exception_handler(handler: HostHandler) {
    HOST.lock().unwrap_or_else(|e| e.into_inner()).push(handler as usize);
}

fn add(first: u32, routine: usize) -> usize {
    if routine == 0 {
        return 0;
    }
    let id = {
        let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
        let id = *next;
        *next += 1;
        id
    };
    let mut handlers = HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
    let at = if first != 0 { 0 } else { handlers.len() };
    handlers.insert(at, Handler { id, routine });
    tracing::warn!(
        routine = format_args!("{:#x}", handlers[at].routine),
        first = first != 0,
        "a vectored exception handler is registered"
    );
    id
}

fn remove(id: usize) -> bool {
    let mut handlers = HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
    let before = handlers.len();
    handlers.retain(|h| h.id != id);
    handlers.len() != before
}

pub(crate) fn routines() -> Vec<usize> {
    let mut routines = HOST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    routines.extend(HANDLERS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|h| h.routine));
    routines
}

extern "win64" fn add_vectored_exception_handler(first: u32, routine: *mut c_void) -> *mut c_void {
    add(first, routine as usize) as *mut c_void
}

extern "win64" fn remove_vectored_exception_handler(handle: *mut c_void) -> u32 {
    u32::from(remove(handle as usize))
}

pub(crate) fn export(function: &str) -> Option<*const c_void> {
    match function {
        "AddVectoredExceptionHandler" => Some(add_vectored_exception_handler as *const c_void),
        "RemoveVectoredExceptionHandler" => Some(remove_vectored_exception_handler as *const c_void),
        _ => None,
    }
}

/// Run only in the disposable check child, with no title handlers installed.
/// Enter through the same Win64 exports as a DLL raising a thread-name notification.
#[cfg(any(windows, test))]
pub fn check_windows_seh() -> anyhow::Result<()> {
    use super::{EXCEPTION_CONTINUE_EXECUTION, ExceptionPointers, ExceptionRecord};
    use anyhow::{Context, ensure};
    use std::sync::atomic::{AtomicU32, Ordering};

    const THREAD_NAME: u32 = 0x406d_1388;
    const SECOND: u32 = 0xe000_1234;
    static SEEN: AtomicU32 = AtomicU32::new(0);
    static NAME: &std::ffi::CStr = c"PengVIn check";

    // THREADNAME_INFO packs the 32-bit thread id and flags into the third word.
    let args = [0x1000usize, NAME.as_ptr() as usize, u32::MAX as usize];
    unsafe extern "win64" fn observe(pointers: *mut ExceptionPointers) -> i32 {
        // SAFETY: synchronous delivery of the live record and caller context.
        let (r, c) = unsafe { (&*(*pointers).record, &*(*pointers).context) };
        if r.address != 0 && r.address == c.rip as usize && c.rsp() != 0 && r.flags == 0 {
            match r.code {
                THREAD_NAME if r.count == 3 && r.information[..3] == [0x1000, NAME.as_ptr() as usize, u32::MAX as usize] => {
                    SEEN.fetch_or(1, Ordering::Relaxed);
                }
                SECOND if r.count == 1 && r.information[0] == 42 => {
                    SEEN.fetch_or(2, Ordering::Relaxed);
                }
                _ => {}
            }
        }
        EXCEPTION_CONTINUE_EXECUTION
    }

    let entry = |name| super::export(name).with_context(|| format!("missing {name}"));
    // SAFETY: these are the Win64 signatures of the named title exports.
    let (raise, rtl, trace) = unsafe {
        (
            std::mem::transmute::<_, unsafe extern "win64" fn(u32, u32, u32, *const usize)>(entry("RaiseException")?),
            std::mem::transmute::<_, unsafe extern "win64" fn(*mut ExceptionRecord)>(entry("RtlRaiseException")?),
            std::mem::transmute::<_, unsafe extern "win64" fn(u32, u32, *mut usize, *mut u32) -> u16>(
                entry("RtlCaptureStackBackTrace")?,
            ),
        )
    };
    SEEN.store(0, Ordering::Relaxed);
    let handler = add_vectored_exception_handler(1, observe as *mut c_void);
    ensure!(!handler.is_null(), "registering the check handler");
    let mut record = ExceptionRecord::new(SECOND, 0, 0, &[42]);
    // SAFETY: all argument words and the record outlive both synchronous calls.
    unsafe {
        raise(THREAD_NAME, 0, args.len() as u32, args.as_ptr());
        rtl(&mut record);
    }
    ensure!(remove_vectored_exception_handler(handler) == 1, "removing the check handler");
    ensure!(SEEN.load(Ordering::Relaxed) == 3, "exception arguments or return context");

    let mut pc = 0;
    let mut hash = 0;
    // SAFETY: space for one return address and its hash.
    let n = unsafe { trace(0, 1, &mut pc, &mut hash) };
    ensure!(n == 1 && pc != 0 && hash == pc as u32, "caller backtrace");
    #[cfg(windows)]
    check_title_callers()?;
    Ok(())
}

// Exercise the host-to-title transition that an all-host trace cannot reach.
// Windows already owns this function's unwind data. Mark just its range as
// title code in our private lookup table for the duration of the check.
#[cfg(windows)]
fn check_title_callers() -> anyhow::Result<()> {
    use super::{RuntimeFunction, dispatch::title_callers, table};
    use anyhow::{Context, ensure};

    unsafe extern "system" {
        fn RtlLookupFunctionEntry(pc: u64, base: *mut u64, history: *mut c_void) -> *const RuntimeFunction;
    }

    #[inline(never)]
    fn guest(max: usize) -> String {
        std::hint::black_box(title_callers(max))
    }

    let mut base = 0;
    // SAFETY: guest is a live non-leaf function of this executable.
    let entry = unsafe { RtlLookupFunctionEntry(guest as *const () as u64, &mut base, std::ptr::null_mut()).as_ref() }
        .context("missing unwind data for the test caller")?;
    // SAFETY: the executable's .pdata remains mapped throughout the check.
    ensure!(unsafe { table::add_function_table(entry, 1, base) }, "registering the test caller");
    let trace = guest(4);
    let empty = guest(0);
    ensure!(table::delete_function_table(entry), "removing the test caller");
    let rva = trace.strip_prefix('+').and_then(|pc| u32::from_str_radix(pc, 16).ok());
    ensure!(rva.is_some_and(|pc| (entry.begin..entry.end).contains(&pc)), "wrong title caller {trace:?}");
    ensure!(empty.is_empty() && guest(4).is_empty(), "unexpected title caller");
    Ok(())
}

#[cfg(test)]
#[test]
fn thread_name_reaches_the_handler_and_resumes() {
    super::tests::passed(super::tests::own_process(
        "seh::vectored::thread_name_reaches_the_handler_and_resumes",
        || check_windows_seh().unwrap(),
    ));
}
