//! The page file grown before the title needs it.
//!
//! Windows promises a program no more memory than the RAM and the page file hold. On a PC with 16 GB of RAM the save's loading runs into
//! that limit, and Windows then makes the page file larger in small steps while the thread that asked waits: the picture stood still for
//! 8.8 and 16.7 s as the world appeared (measured 31 Dec). Asked for in one piece while the game starts it takes no time anyone sees.

use std::time::{Duration, Instant};

use crate::mem::{Access, Mapping, room};

const PIECE: usize = 256 << 20;
/// What stays free to promise: a piece of ours goes back as soon as less is left.
const FREE: u64 = 3 << 30;

/// Headroom observed in the 1440p title, including the driver's commit.
pub const NEEDED: u64 = 28 << 30;

pub fn within_reach() -> u64 {
    let [_, now, grows] = room();
    now.saturating_add(grows)
}

/// How many pieces are taken so that `most` bytes can be promised, of which `now` can be already and `grows` by a larger page file.
fn pieces(most: u64, now: u64, grows: u64) -> usize {
    if now >= most || grows < PIECE as u64 { 0 } else { (most.min(now.saturating_add(grows).saturating_sub(FREE)) / PIECE as u64) as usize }
}

/// Sees to it that `most` bytes can be promised from here on. What is taken for it is never touched, so it holds no RAM, and it is
/// given back piece by piece as the title and others ask for theirs.
pub fn grow_ahead(most: u64) {
    let spawned = std::thread::Builder::new().name("page file".into()).spawn(move || {
        let [_, now, grows] = room();
        let started = Instant::now();
        let mut held: Vec<Mapping> = Vec::new();
        for _ in 0..pieces(most, now, grows) {
            match Mapping::anonymous(PIECE, Access::ReadWrite) {
                Ok(piece) => held.push(piece),
                Err(_) => break,
            }
        }
        if held.is_empty() {
            return;
        }
        tracing::info!(
            could_promise_mb = now >> 20,
            took_mb = (held.len() * PIECE) >> 20,
            may_grow_mb = grows >> 20,
            ms = started.elapsed().as_millis() as u64,
            "page file: made larger ahead of the title"
        );
        while !held.is_empty() {
            let short = FREE.saturating_sub(room()[1]).div_ceil(PIECE as u64) as usize;
            held.truncate(held.len() - short.min(held.len()));
            std::thread::sleep(Duration::from_millis(10));
        }
        tracing::info!(after_s = started.elapsed().as_secs(), "page file: all of it is with the title now");
    });
    if let Err(why) = spawned {
        tracing::warn!(%why, "page file: it is not made larger ahead of the title");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_lacks_is_asked_for_and_never_more_than_the_page_file_may_hold() {
        const GIB: u64 = 1 << 30;
        assert_eq!(pieces(24 * GIB, 39 * GIB, 20 * GIB), 0);
        assert_eq!(pieces(24 * GIB, 13 * GIB, 30 * GIB), 96);
        assert_eq!(pieces(24 * GIB, 13 * GIB, 4 * GIB), 56);
        assert_eq!(pieces(24 * GIB, 13 * GIB, 0), 0);
    }
}
