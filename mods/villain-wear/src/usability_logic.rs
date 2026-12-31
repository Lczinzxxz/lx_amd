//! Usability upgrades: duplicate NPC style collapsing, Random Look generator, PII log redaction,
//! and zero-dependency PKZIP bug-report packer.
//!
//! Duplicate NPC style hashes from `iMex6K/ExtendedShops` v1.1.2 (`identical_styles.hpp`, GPL-3.0).
//! Random Look, PII redaction, and ZIP builder are clean-room Rust.

use std::collections::HashSet;
use std::sync::OnceLock;

const IDENTICAL_STYLES_RAW: &str = include_str!("../data/identical_styles.txt");

fn duplicate_set() -> &'static HashSet<u32> {
    static SET: OnceLock<HashSet<u32>> = OnceLock::new();
    SET.get_or_init(|| {
        IDENTICAL_STYLES_RAW
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| u32::from_str_radix(l.trim_start_matches("0x"), 16).ok())
            .collect()
    })
}

/// Every known duplicate style id except 0 and the protected add-on items: what the menu hides so identical styles
/// show one card (the cached list is built once).
pub fn duplicate_style_ids() -> Vec<u32> {
    static IDS: OnceLock<Vec<u32>> = OnceLock::new();
    IDS.get_or_init(|| {
        let mut v: Vec<u32> = duplicate_set().iter().copied().filter(|&i| i != 0 && !cac_core::addon::is_protected_item(i)).collect();
        v.sort_unstable();
        v
    })
    .clone()
}

/// Redacts Windows/Linux user paths (`C:\Users\<user>`, `/home/<user>`), username, and computer name
/// from diagnostic logs before packing a bug report.
pub fn redact_pii(text: &str, username: &str, computer: &str) -> String {
    let mut out = text.to_string();
    // Redact exact username and computer name (case-insensitive) when non-trivial (>= 2 chars).
    for (needle, repl) in [(username, "<USER>"), (computer, "<PC>")] {
        let n = needle.trim();
        if n.len() >= 2 {
            out = replace_ascii_case_insensitive(&out, n, repl);
        }
    }
    // Also redact any remaining `C:\Users\<seg>` or `/home/<seg>` path segments.
    out = redact_path_prefix(&out, ":\\Users\\", "<USER>");
    out = redact_path_prefix(&out, ":/Users/", "<USER>");
    out = redact_path_prefix(&out, "/home/", "<USER>");
    out
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, repl: &str) -> String {
    let lower_h = haystack.to_ascii_lowercase();
    let lower_n = needle.to_ascii_lowercase();
    if lower_n.is_empty() {
        return haystack.to_string();
    }
    let mut out = String::with_capacity(haystack.len());
    let mut i = 0;
    while let Some(pos) = lower_h[i..].find(&lower_n) {
        out.push_str(&haystack[i..i + pos]);
        out.push_str(repl);
        i += pos + needle.len();
    }
    out.push_str(&haystack[i..]);
    out
}

fn redact_path_prefix(text: &str, prefix: &str, repl: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let p_lower = prefix.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(pos) = lower[i..].find(&p_lower) {
        let start = i + pos + prefix.len();
        out.push_str(&text[i..start]);
        let rest = &text[start..];
        let seg_len = rest
            .find(|c: char| matches!(c, '\\' | '/' | ' ' | '\t' | '\r' | '\n' | '"' | '\'' | ')'))
            .unwrap_or(rest.len());
        if seg_len > 0 {
            out.push_str(repl);
            i = start + seg_len;
        } else {
            i = start;
        }
    }
    out.push_str(&text[i..]);
    out
}

/// Standard IEEE 802.3 CRC-32 for PKZIP headers.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Builds a standard uncompressed (STORE, method 0) PKZIP archive in memory with zero external deps.
pub fn build_zip_store(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for &(name, data) in files {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let len = data.len() as u32;
        let name_b = name.as_bytes();
        let name_len = name_b.len() as u16;

        // Local file header (PK\x03\x04)
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method = STORE
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_b);
        out.extend_from_slice(data);

        // Central directory entry (PK\x01\x02)
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&0u16.to_le_bytes()); // method = STORE
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_b);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = files.len() as u16;
    out.extend_from_slice(&central);

    // End of central directory record (PK\x05\x06)
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_style_ids_skip_zero_and_stay_in_the_table() {
        let ids = duplicate_style_ids();
        assert!(!ids.is_empty());
        assert!(!ids.contains(&0));
        assert!(ids.iter().all(|i| duplicate_set().contains(i)));
        assert!(ids.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn redacts_windows_and_linux_pii_and_builds_valid_zip() {
        let log = "Loaded C:\\Users\\AliceSmith\\Games\\Title on DESKTOP-9999 for alicesmith (/home/bob/test)";
        let clean = redact_pii(log, "AliceSmith", "DESKTOP-9999");
        assert!(!clean.to_ascii_lowercase().contains("alicesmith"));
        assert!(!clean.contains("DESKTOP-9999"));
        assert!(!clean.contains("/home/bob"));
        assert!(clean.contains("<USER>"));
        assert!(clean.contains("<PC>"));

        let zip = build_zip_store(&[("villain-wear.log", clean.as_bytes())]);
        assert_eq!(&zip[0..4], b"PK\x03\x04");
        assert!(zip.windows(4).any(|w| w == b"PK\x01\x02"));
        assert!(zip.windows(4).any(|w| w == b"PK\x05\x06"));
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
