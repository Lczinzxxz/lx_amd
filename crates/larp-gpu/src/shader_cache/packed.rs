use std::io;
use std::path::Path;
use std::sync::OnceLock;

use larp_pipeline::Cache;

use super::{CACHE, decode};
use crate::grouped_cache::{self, Reader};

const NAME: &str = "lx-shaders";
static READER: OnceLock<Option<Reader>> = OnceLock::new();

fn reader(cache: &Cache) -> Option<&'static Reader> {
    if !std::ptr::eq(CACHE.get()?, cache) {
        return None;
    }
    READER.get_or_init(|| Reader::open(cache.root(), NAME)).as_ref()
}

pub(super) fn read(cache: &Cache, path: &Path) -> io::Result<Vec<u8>> {
    if let Some(index) = reader(cache)
        && let Some(prefix) = path.parent().and_then(Path::file_name).and_then(|part| part.to_str())
        && let Some(suffix) = path.file_name().and_then(|part| part.to_str())
        && let Some(key) = grouped_cache::key(prefix, suffix, 32)
        && let Some(bytes) = index.read(&key, usize::MAX)
    {
        return Ok(bytes);
    }
    std::fs::read(path)
}

pub(crate) fn refresh() {
    if let Some(cache) = CACHE.get() {
        grouped_cache::refresh(cache.root(), NAME, 32, |bytes| decode(bytes).is_some());
    }
}

pub(crate) fn report() {
    if let Some(Some(index)) = READER.get() {
        index.report(NAME);
    }
}
