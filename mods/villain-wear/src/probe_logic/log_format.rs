// ------------------------------------------------------------------------------------------------ log line format

/// Every probe line starts with this tag; the format version is the number after the slash.
pub const LOG_TAG: &str = "VWPROBE/1";

/// A value as it appears in a line: whitespace and `=` become `_`, empty becomes `-`.
pub fn clean(v: &str) -> String {
    if v.is_empty() {
        return "-".into();
    }
    v.chars().map(|c| if c.is_whitespace() || c == '=' { '_' } else { c }).collect()
}

/// `VWPROBE/1 seq=<n> ts=<local time> ms=<since probe start> frame=<probe frame> ev=<event> k=v ...`
pub fn format_line(seq: u64, ts: &str, ms: u64, frame: u64, ev: &str, kv: &[(&str, String)]) -> String {
    let mut s = format!("{LOG_TAG} seq={seq} ts={} ms={ms} frame={frame} ev={}", clean(ts), clean(ev));
    for (k, v) in kv {
        s.push(' ');
        s.push_str(&clean(k));
        s.push('=');
        s.push_str(&clean(v));
    }
    s
}

/// Parses a probe line back into `(key, value)` pairs in order (the tag excluded). `None` if it is not a probe line.
pub fn parse_line(line: &str) -> Option<Vec<(String, String)>> {
    let rest = line.trim_end().strip_prefix(LOG_TAG)?.strip_prefix(' ')?;
    let mut out = Vec::new();
    for tok in rest.split(' ') {
        let (k, v) = tok.split_once('=')?;
        if k.is_empty() || v.is_empty() {
            return None;
        }
        out.push((k.to_string(), v.to_string()));
    }
    Some(out)
}

pub fn hex32(v: u32) -> String {
    format!("0x{v:08x}")
}

pub fn hex64(v: u64) -> String {
    format!("0x{v:x}")
}

pub fn opt_hex(v: Option<u64>) -> String {
    v.map_or("unreadable".into(), hex64)
}

/// `0xITEM,0xITEM,...` (or `-`).
pub fn item_list(v: &[u32]) -> String {
    if v.is_empty() {
        return "-".into();
    }
    v.iter().map(|x| hex32(*x)).collect::<Vec<_>>().join(",")
}
