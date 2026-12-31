//! `region.rs` for Windows: the program's heap there (mimalloc) keeps each thread's memory apart already.

pub fn scope<T>(f: impl FnOnce() -> T) -> T {
    f()
}

pub fn trim() {}
