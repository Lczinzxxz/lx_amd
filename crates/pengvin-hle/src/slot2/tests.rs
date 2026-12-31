use super::*;

const MIB: u64 = 1 << 20;
const HEAP: u64 = 0x2_0000_0000;
/// Series X's slot 2: 2,199 MiB, 34 chunks and a short one of 23 MiB.
const SERIES_X: u64 = 0x8970_0000;

#[derive(Default)]
struct Fake {
    commits: Vec<(u64, u64, bool)>,
    releases: Vec<(u64, u64, bool)>,
    refuse: bool,
    /// Chunks somebody else's memory took.
    lost: Vec<u64>,
}

impl Backing for Fake {
    fn commit(&mut self, at: u64, len: u64, cpu_only: bool) -> bool {
        if self.refuse || self.lost(at, len) {
            return false;
        }
        self.commits.push((at, len, cpu_only));
        true
    }

    fn release(&mut self, at: u64, len: u64, cpu_only: bool) {
        self.releases.push((at, len, cpu_only));
    }

    fn lost(&self, at: u64, len: u64) -> bool {
        self.lost.iter().any(|&lost| lost < at + len && at < lost + CHUNK)
    }
}

#[test]
fn a_chunk_somebody_else_took_is_passed_over() {
    let (mut h, g) = heap(8 * CHUNK);
    h.backing.lost = vec![HEAP, HEAP + 2 * CHUNK];
    assert_eq!(low(&mut h, &g, MIB, 16), HEAP + CHUNK);
    // Two whole chunks: neither the first nor the third may be among them.
    assert_eq!(low(&mut h, &g, 2 * CHUNK, 16), HEAP + 3 * CHUNK);
    h.backing.refuse = true;
    assert_eq!(low(&mut h, &g, 2 * CHUNK, 16), 0);
}

/// A `sysMemPool2Allocator`: 0xa0 bytes, base at +0x20, capacity at +0x30.
struct Guest(Box<[u64; 20]>);

impl Guest {
    fn new(base: u64, capacity: u64) -> Self {
        let mut g = Box::new([0u64; 20]);
        g[BASE / 8] = base;
        g[CAPACITY / 8] = capacity;
        Guest(g)
    }

    fn at(&self) -> usize {
        self.0.as_ptr() as usize
    }

    fn field(&self, at: usize) -> u64 {
        // SAFETY: the box is live.
        unsafe { read(self.at(), at) }
    }
}

fn heap(capacity: u64) -> (Heap<Fake>, Guest) {
    let mut h = Heap::new(Fake::default());
    h.reserved(HEAP, capacity);
    (h, Guest::new(HEAP, capacity))
}

fn low(h: &mut Heap<Fake>, g: &Guest, size: u64, align: u64) -> u64 {
    // SAFETY: the guest object is live.
    unsafe { h.alloc_low(g.at(), size, align, false) }
}

#[test]
fn small_allocations_share_one_chunk_backed_once_and_given_back_with_the_last() {
    let (mut h, g) = heap(SERIES_X);
    let a = low(&mut h, &g, 0x1000, 0x100);
    let b = low(&mut h, &g, 3 * MIB, 0x10000);
    assert_eq!(a, HEAP);
    assert!(b >= a + 0x1000 && b.is_multiple_of(0x10000) && b + 3 * MIB <= HEAP + CHUNK);
    assert_eq!(h.backing.commits, [(HEAP, CHUNK, false)]);
    assert_eq!(g.field(ALLOCATED), 0x1000 + 3 * MIB);
    assert_eq!(g.field(END_OFFSET), SERIES_X);

    // SAFETY: the guest object is live.
    unsafe { h.free(g.at(), a) };
    assert!(h.backing.releases.is_empty(), "b still lives in the chunk");
    // SAFETY: as above.
    unsafe { h.free(g.at(), b) };
    assert_eq!(h.backing.releases, [(HEAP, CHUNK, false)]);
    assert_eq!(g.field(ALLOCATED), 0);
    let s = h.stats();
    assert_eq!((s.gpu_bytes, s.gpu_peak, s.live), (0, CHUNK, 0));
    assert_eq!(
        low(&mut h, &g, 0x1000, 0x100),
        HEAP,
        "the freed chunk is the first again"
    );
}

#[test]
fn a_chunk_is_four_pools_on_windows() {
    let pools = |mib: u64| pools_of(CHUNK, mib << 20).map(|(at, len)| ((at - CHUNK) >> 20, len >> 20)).collect::<Vec<_>>();
    assert_eq!(pools(8), [(0, 8)]);
    if cfg!(windows) {
        assert_eq!(pools(64), [(0, 16), (16, 16), (32, 16), (48, 16)]);
        assert_eq!(pools(174).len(), 10);
        assert_eq!(pools(174).last(), Some(&(144, 30)));
        assert_eq!(pools(256).iter().map(|pool| pool.1).sum::<u64>(), 256);
    } else {
        assert_eq!(pools(128), [(0, 128)]);
    }
}
