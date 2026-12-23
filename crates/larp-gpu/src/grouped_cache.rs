use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use larp_pipeline::pack::{Found, Key, Pack};

const MAX_PAYLOAD: usize = 64 << 20;

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LARP_CACHE_PACK"))
}

pub(crate) struct Reader {
    pack: Pack,
    hits: AtomicU64,
}

impl Reader {
    pub(crate) fn open(dir: &Path, name: &str) -> Option<Self> {
        if !enabled() || !dir.join(format!("{name}.index")).is_file() {
            return None;
        }
        match Pack::open_read_only(dir, name) {
            Ok(pack) => {
                tracing::info!(cache = name, "LX grouped cache: reading the prepared index");
                Some(Self { pack, hits: AtomicU64::new(0) })
            }
            Err(error) => {
                tracing::warn!(cache = name, %error, "LX grouped cache: using the loose files");
                None
            }
        }
    }

    pub(crate) fn read(&self, key: &Key, limit: usize) -> Option<Vec<u8>> {
        match self.pack.get_capped(key, limit.min(MAX_PAYLOAD)) {
            Found::Entry(bytes) => {
                self.hits.fetch_add(1, Relaxed);
                Some(bytes)
            }
            Found::Absent | Found::Damaged => None,
        }
    }

    pub(crate) fn contains(&self, key: &Key) -> bool {
        self.pack.contains(key)
    }

    pub(crate) fn report(&self, name: &str) {
        tracing::info!(
            cache = name, hits = self.hits.load(Relaxed), damaged = self.pack.damaged(),
            "LX grouped cache: read counts"
        );
    }
}

/// Build or extend the index only in the explicit preparation command.
/// Interactive runs keep writing new loose entries, so a missing pack or an
/// interrupted preparation always falls back to the same compatible cache.
pub(crate) fn refresh(
    dir: &Path,
    name: &str,
    digest_bytes: usize,
    valid: impl Fn(&[u8]) -> bool,
) {
    if !enabled() {
        return;
    }
    tracing::info!(cache = name, "LX grouped cache: building index");
    let start = Instant::now();
    match Pack::open(dir, name).and_then(|pack| {
        pack.refresh_loose(
            dir,
            MAX_PAYLOAD,
            |prefix, suffix| key(prefix, suffix, digest_bytes),
            |bytes| valid(&bytes).then_some(bytes),
        )
    }) {
        Ok(import) => tracing::info!(
            cache = name, imported = import.taken, existing = import.present, unread = import.folders_unread,
            bytes = import.bytes, ms = start.elapsed().as_millis() as u64,
            "LX grouped cache: prepared index"
        ),
        Err(error) => tracing::warn!(cache = name, %error, "LX grouped cache: preparation left loose entries available"),
    }
}

pub(crate) fn key(prefix: &str, suffix: &str, digest_bytes: usize) -> Option<Key> {
    if prefix.len() + suffix.len() != digest_bytes * 2 || digest_bytes > 32 {
        return None;
    }
    let mut digits = prefix.bytes().chain(suffix.bytes()).map(|b| char::from(b).to_digit(16));
    let mut key = [0; 32];
    for byte in &mut key[..digest_bytes] {
        *byte = (digits.next()?? * 16 + digits.next()??) as u8;
    }
    Some(key)
}

#[test]
fn legacy_grouped_keys_keep_the_exact_digest_and_padding() {
    let short = key("01", "23456789abcdef0123456789abcdef", 16).unwrap();
    assert_eq!(&short[..4], &[1, 0x23, 0x45, 0x67]);
    assert_eq!(&short[16..], &[0; 16]);
    let full = "0123456789abcdef".repeat(4);
    assert_eq!(key(&full[..2], &full[2..], 32), Some(*blake3::Hash::from_hex(full.as_bytes()).unwrap().as_bytes()));
    assert_eq!(key("00", "zz", 2), None);
}
