//! Redacted bug report packer (clean-room Rust).
//!
//! Reads `villain-wear.log`, `protagonist-swap.log`, and `villain-wear-render.txt` beside the DLL,
//! redacts Windows username and PC name, and writes `villain-wear-bug-report.zip`.

use std::path::PathBuf;

use crate::usability_logic::{build_zip_store, redact_pii};

const REPORT_FILES: [&str; 3] = [
    "villain-wear.log",
    "protagonist-swap.log",
    "villain-wear-render.txt",
];

/// Log lines a copied report carries.
pub const REPORT_LOG_LINES: usize = 50;

/// The last `n` non-empty lines of `text`, oldest first, joined by newlines.
pub fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// The clipboard text: version, host, lead, worn items (`id name`) and the log tail.
pub fn format_report(version: &str, host: &str, lead: &str, worn: &[(u32, String)], log_tail: &str) -> String {
    let mut out = format!("Villain Wear {version}\nHost: {host}\nLead: {lead}\nWorn items ({}):\n", worn.len());
    for (id, name) in worn {
        if name.is_empty() {
            out.push_str(&format!("  {id:08x}\n"));
        } else {
            out.push_str(&format!("  {id:08x} {name}\n"));
        }
    }
    out.push_str("Log (last lines):\n");
    out.push_str(log_tail);
    out.push('\n');
    out
}

/// Builds the report from the live state and the log file, redacted of the user and PC name.
pub fn build_report(lead: &str, worn: &[(u32, String)]) -> String {
    let host = if cfg!(windows) { "Windows" } else { "Linux" };
    let log = crate::read_beside("villain-wear.log", 8 * 1024 * 1024).and_then(Result::ok).unwrap_or_default();
    let text = format_report(env!("CARGO_PKG_VERSION"), host, lead, worn, &tail_lines(&log, REPORT_LOG_LINES));
    let username = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
    let computer = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default();
    redact_pii(&text, &username, &computer)
}

pub const REPORT_ZIP_NAME: &str = "villain-wear-bug-report.zip";

/// Packs available diagnostic logs beside the DLL into a PII-redacted ZIP archive.
pub fn pack_bug_report() -> Result<(PathBuf, usize), String> {
    let username = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_default();
    let computer = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();

    let mut owned: Vec<(&'static str, Vec<u8>)> = Vec::new();
    for &name in &REPORT_FILES {
        if let Some(Ok(text)) = crate::read_beside(name, 8 * 1024 * 1024) {
            let redacted = redact_pii(&text, &username, &computer);
            owned.push((name, redacted.into_bytes()));
        }
    }
    if owned.is_empty() {
        return Err("no diagnostic logs found beside the DLL".into());
    }
    let refs: Vec<(&str, &[u8])> = owned.iter().map(|(n, b)| (*n, b.as_slice())).collect();
    let zip_bytes = build_zip_store(&refs);
    let out_path = crate::beside(REPORT_ZIP_NAME).ok_or_else(|| "cannot resolve DLL folder".to_string())?;
    std::fs::write(&out_path, &zip_bytes).map_err(|e| format!("write failed: {e}"))?;
    crate::log(&format!(
        "bug_report: packed {} files ({} bytes) into {}",
        owned.len(),
        zip_bytes.len(),
        out_path.display()
    ));
    Ok((out_path, owned.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_keeps_last_lines_and_skips_blanks() {
        assert_eq!(tail_lines("a\n\nb\nc\n", 2), "b\nc");
        assert_eq!(tail_lines("a\nb", 10), "a\nb");
        assert_eq!(tail_lines("", 3), "");
        assert_eq!(tail_lines("a\nb", 0), "");
    }

    #[test]
    fn report_lists_every_field() {
        let worn = vec![(0x1a2b, "Bomber".to_string()), (0xff, String::new())];
        let r = format_report("0.2.2", "Linux", "Lucia", &worn, "l1\nl2");
        assert!(r.starts_with("Villain Wear 0.2.2\nHost: Linux\nLead: Lucia\nWorn items (2):\n"));
        assert!(r.contains("  00001a2b Bomber\n"));
        assert!(r.contains("  000000ff\n"));
        assert!(r.ends_with("Log (last lines):\nl1\nl2\n"));
    }
}
