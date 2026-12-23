//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding. The exception is
//! [`opt_skip_untouched_lists`], which is off unless `=1` / `=on`.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set LARP_OPT_COPY_BATCH=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
pub(crate) fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

/// The title's threads that record command lists run at least at the
/// priority of its highest job threads (`LARP_RECORD_PRIORITY`, on by
/// default, `0` turns it off; `crate::list` `raise_recording_thread`). On the console the
/// title keeps them on cores of their own; here they share the host's
/// cores with the job threads, which the title runs a step higher and
/// which then take the processor from them while a frame's recording
/// waits. Never lowers a priority.
#[inline]
pub(crate) fn record_priority() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_RECORD_PRIORITY", "the title's recording threads run as high as its job threads")
}

/// Place owned title copies together in shared heaps. Set `LARP_COPY_SLAB=0`
/// to commit each copy separately when investigating memory pressure.
#[inline]
pub(crate) fn copy_slab() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_COPY_SLAB", "owned title copies placed together in shared heaps")
}

/// As [`env_bool`], for an optimization that is off unless the flag is `1`
/// or `on`.
pub(crate) fn env_bool_opt_in(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_opted_in(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether an opt-in flag's value turns its optimization on: `1` or `on`
/// (trimmed, any case).
fn flag_opted_in(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("on"))
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_FAST_HEAP_TABLES", "fast heap table cache")
}

#[inline]
pub(crate) fn opt_copy_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_COPY_BATCH", "copy-upload batching & coalescing")
}

#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_VIEW_MIRROR", "descriptor view mirror fast path")
}

#[inline]
pub(crate) fn opt_list_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_LIST_REUSE", "command-list reset/recycle fast path")
}

#[inline]
pub(crate) fn opt_release_held() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_RELEASE_HELD",
        "non-blocking release_held + bounded COM reaper",
    )
}

/// Whether to install the title's native fence wait detour on supported builds.
pub fn opt_fence_wait() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_FENCE_WAIT", "title fence wait")
}

/// Off unless `LARP_OPT_SKIP_UNTOUCHED_LISTS=1`: with it on, title lists
/// that do work the check does not see are left out of their submission,
/// and the sky showed square blocks and stair-stepped edges the whole time
/// (gone with the flag at 0, on an RTX card at 1440p).
#[inline]
pub(crate) fn opt_skip_untouched_lists() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(
        &ON,
        "LARP_OPT_SKIP_UNTOUCHED_LISTS",
        "skip submitting untouched title command lists",
    )
}

/// `LARP_OPT_RECORD_PRIORITY` (opt-in, unlike the flags above): 1 (`1` or
/// `on`) raises the title's recording threads to `THREAD_PRIORITY_HIGHEST`
/// (`crate::list`'s `recording_priority`); 2 (`ab`) switches that at every
/// frame-rate line, for a measurement in one run; 0 (unset or anything
/// else) leaves them as the title made them.
///
/// Windows only, as the docs say: off Windows the setting is not read here
/// at all and every reader reports 0, so raising the threads and the `ab`
/// line are silent no-ops.
pub(crate) fn opt_record_priority() -> u8 {
    #[cfg(windows)]
    {
        *RECORD_PRIORITY.get_or_init(|| {
            let mode = record_priority_mode(std::env::var_os("LARP_OPT_RECORD_PRIORITY").as_deref());
            tracing::info!(mode, "perf: title recording threads at HIGHEST priority (LARP_OPT_RECORD_PRIORITY)");
            mode
        })
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// [`opt_record_priority`]'s mode, read once.
#[cfg(windows)]
static RECORD_PRIORITY: OnceLock<u8> = OnceLock::new();

/// [`opt_record_priority`]'s mode if it has been read (at the first reset of
/// a title list), else 0, without reading it: a report line asks this and
/// says nothing of the setting before the title has recorded anything.
/// Off Windows this is 0 without reading, like [`opt_record_priority`].
pub(crate) fn record_priority_if_read() -> u8 {
    #[cfg(windows)]
    {
        RECORD_PRIORITY.get().copied().unwrap_or(0)
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// The mode a value of `LARP_OPT_RECORD_PRIORITY` asks for, through the
/// shared switch parser (`larp_core::switch::word_in`): the listed words
/// (`0`, `off`, `1`, `on`, `ab`, case-insensitive, padding ignored) map to
/// 0/0/1/1/2; unset or empty is 0, and any other spelling warns and is 0.
/// See [`opt_record_priority`]. Compiled where it is used: Windows builds
/// read it; tests anywhere exercise the parser (off Windows no reader calls
/// it, so a non-Windows build without tests would leave it dead).
#[cfg(any(windows, test))]
fn record_priority_mode(value: Option<&std::ffi::OsStr>) -> u8 {
    match larp_core::switch::word_in(
        "LARP_OPT_RECORD_PRIORITY",
        value,
        &["0", "off", "1", "on", "ab"],
    ) {
        Some("1" | "on") => 1,
        Some("ab") => 2,
        _ => 0,
    }
}

/// Keep descriptor tables alive across resets so their pages do not churn
/// (`LARP_PERSISTENT_TABLES=1`/`on`). Off by default: used by patches that
/// wire table slot reuse.
#[allow(dead_code)]
#[inline]
pub(crate) fn persistent_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(&ON, "LARP_PERSISTENT_TABLES", "persistent descriptor tables")
}

/// Coalesce barrier flushes at stage boundaries instead of per-draw
/// (`LARP_STAGE_BARRIERS=1`/`on`). Off by default.
#[allow(dead_code)]
#[inline]
pub(crate) fn stage_barriers() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(&ON, "LARP_STAGE_BARRIERS", "coalesced barriers at stage boundaries")
}

/// Refresh write-watch pages lazily rather than at every list reset
/// (`LARP_REFRESH_PAGES=1`/`on`). Off by default.
#[allow(dead_code)]
#[inline]
pub(crate) fn refresh_pages() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(&ON, "LARP_REFRESH_PAGES", "lazy write-watch page refresh")
}

/// Issue upload copies ahead of their consumers
/// (`LARP_UPLOAD_AHEAD=1`/`on`). Off by default.
#[allow(dead_code)]
#[inline]
pub(crate) fn upload_ahead() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(&ON, "LARP_UPLOAD_AHEAD", "upload copies ahead of consumers")
}

/// Pack shader cache entries into shared blobs on load
/// (`LARP_PACKED_SHADERS=1`/`on`). Off by default. Read-only at load time;
/// does not change the shader cache key.
#[allow(dead_code)]
#[inline]
pub(crate) fn packed_shaders() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(&ON, "LARP_PACKED_SHADERS", "packed shader cache entries on load")
}

#[cfg(test)]
mod tests {
    use super::{flag_on, flag_opted_in};
    use std::ffi::OsStr;

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }

    #[test]
    fn opt_in_flags_are_on_only_for_one_or_on() {
        assert!(!flag_opted_in(None));
        for v in ["0", "off", "", "yes", "2"] {
            assert!(!flag_opted_in(Some(OsStr::new(v))), "{v:?} should leave it off");
        }
        for v in ["1", " 1 ", "on", "ON", "On\r\n"] {
            assert!(flag_opted_in(Some(OsStr::new(v))), "{v:?} should turn it on");
        }
    }
}
