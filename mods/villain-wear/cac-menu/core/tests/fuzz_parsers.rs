//! The parsers read files a person can edit and the DLL reads them inside the game process, so none
//! may panic on any input. Deterministic mutation fuzzing: no dependency, same inputs every run.
//! A failed round trip or a panic fails the test.

use cac_core::{Appearance, Catalog, Outfit, Piece, SlotBook};

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() as usize) % n.max(1)
    }
}

const POOL: &[&str] = &[
    "\t", "\n", "\r\n", " ", "#", ";", "0x", "0X", "slot", "slot\t", "model\t", "height\t", "slider\t", "cac-outfits 1", "cac-outfits 2",
    "cac-outfits 99", "nan", "NaN", "inf", "-inf", "1e999", "-0", "ffffffff", "100000000", "00000000", "kerosene", "menyoo", ",", "\u{feff}",
    "é", "\u{0}", "\u{202e}", "M", "F", "U", "Q", "-", "9", "f", "z", "\\", "\"",
];

fn mutate(seed: &str, rng: &mut Lcg) -> String {
    let mut s: Vec<char> = seed.chars().collect();
    for _ in 0..1 + rng.below(6) {
        match rng.below(5) {
            0 if !s.is_empty() => {
                let i = rng.below(s.len());
                s.remove(i);
            }
            1 => {
                let i = rng.below(s.len() + 1);
                for (k, c) in POOL[rng.below(POOL.len())].chars().enumerate() {
                    s.insert((i + k).min(s.len()), c);
                }
            }
            2 if !s.is_empty() => {
                let i = rng.below(s.len());
                s[i] = char::from_u32(rng.below(0x3000) as u32).unwrap_or('?');
            }
            3 if s.len() > 2 => {
                let (a, b) = (rng.below(s.len()), rng.below(s.len()));
                s.truncate(a.max(b));
            }
            _ => {
                let i = rng.below(s.len() + 1);
                let chunk: Vec<char> = s.iter().skip(rng.below(s.len() + 1)).take(rng.below(12)).copied().collect();
                for (k, c) in chunk.into_iter().enumerate() {
                    s.insert((i + k).min(s.len()), c);
                }
            }
        }
    }
    s.into_iter().collect()
}

fn valid_book() -> String {
    let mut a = Appearance::new();
    a.outfit = Outfit::from_pieces([Piece::new(0x9d40f390), Piece { item: 5, pack: 0xdead_beef }]);
    a.model = Some("cs_vicki".into());
    a.set_height(171.5);
    a.set_slider(0x2a, 0.75);
    let mut b = SlotBook::new();
    b.set("Beach day", a.clone());
    b.set("Other", a);
    b.serialize()
}

const VALID_TSV: &str = "# c\n89a8d826\tF\thair\tAfro\n0xc04c0dec\tU\tshirts\t247 Big Chug\tBright Green\tkerosene,menyoo\n1111aaaa\tM\tshoes\tBoots\t\tmenyoo\n";

#[test]
fn slot_files_never_panic_and_what_parses_round_trips() {
    let mut rng = Lcg(1);
    let seed = valid_book();
    let mut parsed = 0;
    for _ in 0..30_000 {
        let text = mutate(&seed, &mut rng);
        if let Ok(book) = SlotBook::parse(&text) {
            parsed += 1;
            let again = SlotBook::parse(&book.serialize()).expect("what we write we can read");
            assert_eq!(again, book, "{text:?}");
        }
    }
    assert!(parsed > 100, "the fuzzer should still reach valid files ({parsed})");
}

#[test]
fn catalog_files_never_panic_and_parsed_items_are_findable() {
    let mut rng = Lcg(2);
    for _ in 0..30_000 {
        let text = mutate(VALID_TSV, &mut rng);
        if let Ok(c) = Catalog::from_tsv(&text) {
            for id in c.iter_ids().collect::<Vec<_>>() {
                assert!(c.get(id).is_some());
            }
            let _ = c.search(None, None, "a b");
            let _ = c.categories();
        }
    }
}

#[test]
fn legacy_outfit_files_never_panic() {
    let mut rng = Lcg(3);
    let seed = "; saved\n9d40f390 44e21c90\nc84d8134 44e21c90\n";
    for _ in 0..30_000 {
        let _ = Outfit::from_legacy(&mutate(seed, &mut rng));
    }
}

#[test]
fn raw_noise_never_panics() {
    let mut rng = Lcg(4);
    for _ in 0..20_000 {
        let n = rng.below(300);
        let text: String = (0..n).map(|_| char::from_u32(rng.below(0x800) as u32).unwrap_or('x')).collect();
        let _ = SlotBook::parse(&text);
        let _ = Catalog::from_tsv(&text);
        let _ = Outfit::from_legacy(&text);
    }
}
