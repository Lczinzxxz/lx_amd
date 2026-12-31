use std::ffi::CStr;

pub fn now() -> libc::time_t {
    unsafe { libc::time(std::ptr::null_mut()) }
}

fn format(at: libc::time_t, pattern: &CStr) -> String {
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    let mut text = [0u8; 64];
    #[cfg(unix)]
    let written = unsafe {
        libc::localtime_r(&at, &mut local);
        libc::strftime(text.as_mut_ptr().cast(), text.len(), pattern.as_ptr(), &local)
    };
    #[cfg(windows)]
    let written = unsafe {
        unsafe extern "C" {
            fn _localtime64_s(tm_out: *mut libc::tm, t: *const i64) -> i32;
            fn strftime(buf: *mut i8, max: usize, fmt: *const i8, tm: *const libc::tm) -> usize;
        }
        let secs = at as i64;
        if _localtime64_s(&mut local, &secs) == 0 {
            strftime(text.as_mut_ptr().cast(), text.len(), pattern.as_ptr(), &local)
        } else {
            0
        }
    };
    String::from_utf8_lossy(&text[..written]).into_owned()
}

pub fn compact(at: libc::time_t) -> String {
    format(at, c"%Y%m%d-%H%M%S")
}

pub fn iso(at: libc::time_t) -> String {
    #[cfg(unix)]
    { format(at, c"%Y-%m-%dT%H:%M:%S%z") }
    // Older Windows CRTs print the localized zone name in the system
    // code page for %z. Use UTC in machine-readable session metadata.
    #[cfg(windows)]
    {
        unsafe extern "C" {
            fn _gmtime64_s(tm_out: *mut libc::tm, t: *const i64) -> i32;
        }
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let seconds = at as i64;
        if unsafe { _gmtime64_s(&mut tm, &seconds) } != 0 {
            return String::new();
        }
        format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

/// The day without a leading zero. Windows' own form of it: `%-d` is glibc's, and Windows ends the program over a
/// form it does not know.
#[cfg(unix)]
const DATE: (&CStr, &CStr) = (c"%b %-d", c"%b %-d, %Y");
#[cfg(windows)]
const DATE: (&CStr, &CStr) = (c"%b %#d", c"%b %#d, %Y");

/// "Dec 14" this year, "Dec 14, 2025" before it.
pub fn date(at: libc::time_t) -> String {
    if format(at, c"%Y") == format(now(), c"%Y") { format(at, DATE.0) } else { format(at, DATE.1) }
}

pub fn journal(at: libc::time_t) -> String {
    format(at, c"%Y-%m-%d %H:%M:%S")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_form_is_one_the_system_knows() {
        // 5 March 2020, midday UTC: a day of one figure, in another year, the same day in nearly every zone.
        let at = 1_583_409_600;
        assert_eq!(date(at), "Mar 5, 2020");
        assert!(!date(now()).is_empty() && !date(now()).contains(','));
        assert!(compact(at).starts_with("20200305-") && journal(at).starts_with("2020-03-05 ") && iso(at).starts_with("2020-03-05T"));
    }
}
