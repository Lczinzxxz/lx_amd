use std::net::{Ipv4Addr, Ipv6Addr};

pub(crate) const WITHHELD: char = '\0';

/// The kernel log without the network's traffic, addresses, serial numbers and the names of the user and the PC.
/// A name stays when `read` would no longer find the same in the log without it, such as a PC called `nouveau`.
pub(crate) fn without_private<T: PartialEq>(log: &[u8], read: impl Fn(&str) -> T) -> String {
    // A firewall's report of what it blocked.
    let blocked = |line: &str| line.contains("SRC=") && line.contains("DST=");
    let log = String::from_utf8_lossy(log);
    let mut cleaned = each_said(log.lines().filter(|line| !blocked(line)), without_addresses);
    let found = read(&cleaned);
    let mut names = identity_secrets();
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    names.dedup();
    for name in names {
        let without = each_said(cleaned.lines(), |said| without_identity(said, std::slice::from_ref(&name)));
        if read(&without) == found {
            cleaned = without;
        }
    }
    cleaned.replace(WITHHELD, "[withheld]")
}

/// Changes what each line says and leaves its time.
fn each_said<'a>(lines: impl Iterator<Item = &'a str>, change: impl Fn(&str) -> String) -> String {
    lines
        .map(|line| {
            let (time, said) = line.split_at(line.find("kernel: ").map_or(0, |at| at + "kernel: ".len()));
            format!("{time}{}\n", change(said))
        })
        .collect()
}

fn without_addresses(said: &str) -> String {
    if let Some((before, _)) = said.split_once("SerialNumber: ") {
        return format!("{before}SerialNumber: {WITHHELD}");
    }
    let apart = |c: char| !c.is_ascii_alphanumeric() && !matches!(c, ':' | '.' | '_' | '-');
    said.split_inclusive(apart)
        .map(|part| {
            let whole = part.trim_end_matches(apart);
            let word = part.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
            match [whole, whole.strip_suffix(':').unwrap_or(whole), word].into_iter().find(|word| is_address(word)) {
                Some(word) => format!("{WITHHELD}{}", &part[word.len()..]),
                None => part.to_owned(),
            }
        })
        .collect()
}

/// A MAC or IP address. Of IPv4 only a local network's: a version such as 1.0.2.1 looks like any other.
fn is_address(word: &str) -> bool {
    let mac = word.split(':').count() == 6
        && word.split(':').all(|byte| byte.len() == 2 && byte.bytes().all(|b| b.is_ascii_hexdigit()));
    mac || word.parse::<Ipv6Addr>().is_ok()
        || word.split(':').next().and_then(|host| host.parse::<Ipv4Addr>().ok())
            .is_some_and(|host| host.is_private() || host.is_link_local())
}

/// Marks each whole-word, case-insensitive occurrence of a secret as withheld; `zen` in `zen1` stays.
pub(crate) fn without_identity(text: &str, secrets: &[String]) -> String {
    let mut text = text.to_owned();
    let mut secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    // Longest first, so `arch.local` goes whole rather than leaving `.local` after `arch`.
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    for secret in secrets {
        if secret.is_empty() {
            continue;
        }
        loop {
            let lower = text.to_ascii_lowercase();
            let bytes = lower.as_bytes();
            let hit = lower.match_indices(secret).find(|&(start, _)| {
                (start == 0 || !bytes[start - 1].is_ascii_alphanumeric())
                    && bytes
                        .get(start + secret.len())
                        .is_none_or(|next| !next.is_ascii_alphanumeric())
            });
            match hit {
                Some((start, _)) => text.replace_range(start..start + secret.len(), &WITHHELD.to_string()),
                None => break,
            }
        }
    }
    text
}

pub(crate) fn identity_secrets() -> Vec<String> {
    let mut secrets: Vec<String> = ["USER", "LOGNAME", "HOSTNAME", "USERNAME", "COMPUTERNAME"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .collect();
    if let Ok(hostname) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
        secrets.push(hostname);
    }
    let secrets: Vec<String> = secrets.into_iter().map(|text| text.trim().to_ascii_lowercase()).collect();
    let labels: Vec<String> = secrets
        .iter()
        .filter(|name| name.contains('.'))
        .flat_map(|name| name.split('.').map(str::to_owned))
        .collect();
    secrets
        .into_iter()
        .chain(labels)
        .filter(|text| !text.is_empty())
        .collect()
}
