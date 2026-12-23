//! `LARP_SWITCH_FILE=<path>`: memory switches changed while the game runs, to compare them
//! within one session. Off unless set; the file is looked at once a second (the host's sweep,
//! `crate::relief`) and read again when its time or length changes. One `key=value` a line,
//! `#` starting a comment:
//! - `mark=<text>`: nothing but its line in the log;
//! - `release=0|1`: over `LARP_PRESSURE_RELEASE_BUFFERS`;
//! - `compact=0|1`: over `LARP_RT_COMPACT_ON_PRESSURE` (the card's exclusions still rule);
//! - `bufprio=off|high`: over `LARP_RESIDENCY_BUFFER_HEAPS`, on the heaps standing too.
//!
//! A key taken out of the file goes back to what its variable says. Each change is logged as
//! `live switch key=value`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

/// 0: not said, 1: off, 2: on.
static RELEASE: AtomicU8 = AtomicU8::new(0);
static COMPACT: AtomicU8 = AtomicU8::new(0);

/// The longest file read.
const MOST_BYTES: u64 = 4096;

fn said(value: &AtomicU8) -> Option<bool> {
    match value.load(Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

fn code(value: Option<bool>) -> u8 {
    value.map_or(0, |on| 1 + u8::from(on))
}

/// What the file says of releasing, over the variable.
pub(crate) fn release() -> Option<bool> {
    said(&RELEASE)
}

/// What the file says of compaction, over the variable.
pub(crate) fn compact() -> Option<bool> {
    said(&COMPACT)
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Switches {
    mark: Option<String>,
    release: Option<bool>,
    compact: Option<bool>,
    /// `bufprio`: `true` for `high`.
    buffers_high: Option<bool>,
}

/// The switches `text` says, and the lines that say none. A key said twice holds the last.
fn parse(text: &str) -> (Switches, Vec<String>) {
    let mut out = Switches::default();
    let mut unknown = Vec::new();
    let bit = |v: &str| match v {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let known = line.split_once('=').is_some_and(|(key, value)| {
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "mark" => {
                    out.mark = Some(value.to_owned());
                    true
                }
                "release" => bit(value).map(|on| out.release = Some(on)).is_some(),
                "compact" => bit(value).map(|on| out.compact = Some(on)).is_some(),
                "bufprio" => {
                    let high = match value.to_ascii_lowercase().as_str() {
                        "off" => Some(false),
                        "high" => Some(true),
                        _ => None,
                    };
                    high.map(|on| out.buffers_high = Some(on)).is_some()
                }
                _ => false,
            }
        });
        if !known {
            unknown.push(line.to_owned());
        }
    }
    (out, unknown)
}

/// The file's text: UTF-8, or UTF-16 with its mark (PowerShell 5's `>` writes that).
fn decode(bytes: &[u8]) -> String {
    if let Some(wide) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<u16> = wide.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)).into_owned()
}

/// The lines to log for what changed from `old` to `new`.
fn changes(old: &Switches, new: &Switches) -> Vec<String> {
    let bit = |v: Option<bool>| v.map_or("unset", |on| if on { "1" } else { "0" });
    let prio = |v: Option<bool>| v.map_or("unset", |high| if high { "high" } else { "off" });
    let mut out = Vec::new();
    if old.mark != new.mark {
        out.push(format!("mark={}", new.mark.as_deref().unwrap_or("unset")));
    }
    if old.release != new.release {
        out.push(format!("release={}", bit(new.release)));
    }
    if old.compact != new.compact {
        out.push(format!("compact={}", bit(new.compact)));
    }
    if old.buffers_high != new.buffers_high {
        out.push(format!("bufprio={}", prio(new.buffers_high)));
    }
    out
}

struct State {
    stamp: Option<(SystemTime, u64)>,
    now: Switches,
}

/// Once a second, from `crate::relief`.
pub(crate) fn second() {
    static PATH: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        let path = std::env::var_os("LARP_SWITCH_FILE").filter(|v| !v.is_empty()).map(PathBuf::from);
        if let Some(path) = &path {
            tracing::info!(path = %path.display(), "live switches: on (LARP_SWITCH_FILE)");
        }
        path
    });
    static STATE: Mutex<State> =
        Mutex::new(State { stamp: None, now: Switches { mark: None, release: None, compact: None, buffers_high: None } });
    let Some(path) = PATH.as_ref() else { return };
    // A file that is not there (not written yet, or being replaced) changes nothing.
    let Ok(meta) = std::fs::metadata(path) else { return };
    let Ok(time) = meta.modified() else { return };
    let stamp = Some((time, meta.len()));
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.stamp == stamp || meta.len() > MOST_BYTES {
        return;
    }
    let Ok(bytes) = std::fs::read(path) else { return };
    state.stamp = stamp;
    let (new, unknown) = parse(&decode(&bytes));
    for line in unknown {
        tracing::warn!("live switch: line not understood: {line}");
    }
    for change in changes(&state.now, &new) {
        tracing::info!("live switch {change}");
    }
    RELEASE.store(code(new.release), Relaxed);
    COMPACT.store(code(new.compact), Relaxed);
    if state.now.buffers_high != new.buffers_high {
        crate::heaps::set_live_buffer_priority(new.buffers_high);
    }
    state.now = new;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_file_is_read_line_by_line() {
        let (s, unknown) = parse("# a comment\r\n mark = before shop \r\nRELEASE=1\ncompact=0\nbufprio=HIGH\n\n");
        assert_eq!(s, Switches { mark: Some("before shop".into()), release: Some(true), compact: Some(false), buffers_high: Some(true) });
        assert!(unknown.is_empty());
        let (s, unknown) = parse("release=yes\nbufprio=critical\nnoequals\nother=1\ncompact=1\ncompact=0");
        assert_eq!(s, Switches { compact: Some(false), ..Switches::default() });
        assert_eq!(unknown, ["release=yes", "bufprio=critical", "noequals", "other=1"]);
        assert_eq!(parse(""), (Switches::default(), Vec::new()));
    }

    #[test]
    fn the_switch_file_may_carry_a_byte_order_mark() {
        assert_eq!(decode(b"\xef\xbb\xbfrelease=1"), "release=1");
        assert_eq!(decode(b"\xff\xfer\x00=\x001\x00"), "r=1");
        assert_eq!(decode(b"compact=1"), "compact=1");
    }

    #[test]
    fn only_what_changed_is_logged_and_a_key_taken_out_is_unset() {
        let (first, _) = parse("mark=a\nrelease=1");
        let (next, _) = parse("mark=a\nbufprio=off");
        assert_eq!(changes(&Switches::default(), &first), ["mark=a", "release=1"]);
        assert_eq!(changes(&first, &next), ["release=unset", "bufprio=off"]);
        assert_eq!(code(None), 0);
        assert_eq!(code(Some(false)), 1);
        assert_eq!(code(Some(true)), 2);
    }
}
