//! Adversarial tests for the world restore record. Files only under unique temp dirs; never the game folders.

use cac_core::worldrec::{self, assess, checksum, clear, format, parse, parse_bytes, read_file, validate, write_atomic, MAX_FILE, MAX_LINE};
use cac_core::{Assessment, CameraMode, Environment, Facet, FacetValue, Pose, ReadError, RecordError, Staleness, WorldRecord, WorldSubject};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

struct Tmp(PathBuf);
impl Tmp {
    fn new(tag: &str) -> Tmp {
        static N: AtomicU32 = AtomicU32::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = std::env::temp_dir().join(format!("vw-worldrec-{tag}-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn file(&self) -> PathBuf {
        self.0.join("villain-wear-world.rec")
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sample() -> WorldRecord {
    WorldRecord {
        version: 1,
        protagonist: cac_core::LUCIA_KEY,
        model: 0xaa,
        environment: Environment::DogIsland,
        written_at_ms: 1_000_000,
        boot_id: 0xfeed_beef_dead_c0de,
        studio_pose: Some(Pose { pos: [10.5, -20.25, 3.0], heading: 1.5 }),
        original: vec![
            FacetValue::Pose(Pose { pos: [-1234.5, 99.0, 12.75], heading: -3.1 }),
            FacetValue::Clock { frozen: false, hour: 17, minute: 42, second: 9 },
            FacetValue::Weather { id: 7, locked: true },
            FacetValue::Entities { frozen: false, population_stopped: true },
            FacetValue::Input { blocked: false },
            FacetValue::Camera(CameraMode::Studio { pos: [1.0, 2.0, 3.0], target: [4.0, 5.0, 6.0], fov_deg: 45.0 }),
        ],
        ledger: vec![Facet::Pose, Facet::Clock, Facet::Camera],
    }
}

/// Recompute the trailer so a deliberately edited body reaches the body parser.
fn seal(body: &str) -> String {
    format!("{body}end {:016x}\n", checksum(body.as_bytes()))
}
/// Edit the body of a valid text (everything before the end line) and reseal.
fn edit(f: impl Fn(&str) -> String) -> String {
    let t = format(&sample()).unwrap();
    let cut = t[..t.len() - 1].rfind('\n').unwrap() + 1;
    seal(&f(&t[..cut]))
}
fn line_of(e: &RecordError) -> Option<usize> {
    match e {
        RecordError::Line { line, .. } | RecordError::LineTooLong { line } | RecordError::BadChecksum { line } => Some(*line),
        _ => None,
    }
}
fn refused_reason(text: &str) -> String {
    match parse(text) {
        Ok(_) => panic!("accepted but should be refused:\n{text}"),
        Err(e) => e.to_string(),
    }
}
fn bits(v: &FacetValue) -> Vec<u32> {
    match v {
        FacetValue::Pose(p) => vec![p.pos[0].to_bits(), p.pos[1].to_bits(), p.pos[2].to_bits(), p.heading.to_bits()],
        FacetValue::Camera(CameraMode::Studio { pos, target, fov_deg }) => {
            let mut b: Vec<u32> = pos.iter().chain(target.iter()).map(|f| f.to_bits()).collect();
            b.push(fov_deg.to_bits());
            b
        }
        _ => vec![],
    }
}

fn assert_exact_round_trip(rec: &WorldRecord) {
    let text = format(rec).unwrap();
    let back = parse(&text).unwrap();
    assert_eq!(&back, rec);
    // bit-exact, including negative zero which == compares equal to positive zero
    for (a, b) in rec.original.iter().zip(back.original.iter()) {
        assert_eq!(bits(a), bits(b));
    }
    assert_eq!(rec.studio_pose.map(|p| (p.pos.map(f32::to_bits), p.heading.to_bits())), back.studio_pose.map(|p| (p.pos.map(f32::to_bits), p.heading.to_bits())));
    assert_eq!(format(&back).unwrap(), text);
}

#[test]
fn round_trip_sample_and_every_environment() {
    assert_exact_round_trip(&sample());
    for e in Environment::ALL {
        let mut r = sample();
        r.environment = e;
        assert_exact_round_trip(&r);
    }
}

#[test]
fn round_trip_every_variant_and_awkward_floats() {
    let awkward = [0.0f32, -0.0, 1.0e-45, -1.0e-45, f32::MIN_POSITIVE, 99999.99, -100000.0, 100000.0, 0.1, f32::EPSILON];
    for &a in &awkward {
        for &h in &[0.0f32, -0.0, 1.0e-45, f32::MAX, f32::MIN, 3.4e38, -7.0] {
            let rec = WorldRecord {
                studio_pose: Some(Pose { pos: [a, -a, a], heading: h }),
                original: vec![
                    FacetValue::Pose(Pose { pos: [-a, a, 0.0], heading: h }),
                    FacetValue::Camera(CameraMode::Studio { pos: [a, a, -0.0], target: [-a, 100000.0, a], fov_deg: 1.0 }),
                ],
                ledger: vec![Facet::Camera],
                ..sample()
            };
            assert_exact_round_trip(&rec);
        }
    }
    for fov in [1.0f32, 1.000_000_1, 90.0, 178.999_99, 179.0] {
        let mut r = sample();
        r.original = vec![FacetValue::Camera(CameraMode::Studio { pos: [0.0; 3], target: [0.0; 3], fov_deg: fov })];
        r.ledger = vec![];
        assert_exact_round_trip(&r);
    }
    let all_small = [
        FacetValue::Clock { frozen: true, hour: 0, minute: 0, second: 0 },
        FacetValue::Clock { frozen: false, hour: 23, minute: 59, second: 59 },
        FacetValue::Weather { id: 0, locked: false },
        FacetValue::Weather { id: u32::MAX, locked: true },
        FacetValue::Entities { frozen: true, population_stopped: true },
        FacetValue::Entities { frozen: false, population_stopped: false },
        FacetValue::Input { blocked: true },
        FacetValue::Input { blocked: false },
        FacetValue::Camera(CameraMode::Gameplay),
    ];
    for v in all_small {
        let mut r = sample();
        r.original = vec![v];
        r.ledger = vec![v.facet()];
        r.studio_pose = None;
        r.written_at_ms = u64::MAX;
        r.boot_id = u64::MAX;
        r.protagonist = 0;
        r.model = u64::MAX;
        assert_exact_round_trip(&r);
    }
    let mut empty = sample();
    empty.original.clear();
    empty.ledger.clear();
    assert_exact_round_trip(&empty);
}

#[test]
fn format_is_deterministic_and_bounded() {
    let a = format(&sample()).unwrap();
    assert_eq!(a, format(&sample()).unwrap());
    assert!(a.starts_with("villain-wear-world 1\n"));
    assert!(a.ends_with('\n'));
    assert!(a.len() < MAX_FILE / 4);
    for l in a.lines() {
        assert!(l.len() <= MAX_LINE);
    }
}

#[test]
fn format_refuses_invalid_records() {
    let mut r = sample();
    r.version = 2;
    assert!(matches!(format(&r), Err(RecordError::Invalid(_))));
    let mut r = sample();
    r.original.push(FacetValue::Input { blocked: true });
    assert!(format(&r).is_err(), "duplicate facet");
    let mut r = sample();
    r.ledger = vec![Facet::Weather, Facet::Weather];
    assert!(format(&r).is_err(), "duplicate ledger");
    let mut r = sample();
    r.original.retain(|v| v.facet() != Facet::Clock);
    assert!(format(&r).is_err(), "ledger without original");
    let mut r = sample();
    r.studio_pose = Some(Pose { pos: [f32::NAN, 0.0, 0.0], heading: 0.0 });
    assert!(format(&r).is_err());
    let mut r = sample();
    r.original[0] = FacetValue::Pose(Pose { pos: [0.0; 3], heading: f32::INFINITY });
    assert!(format(&r).is_err());
    for bad in [FacetValue::Clock { frozen: false, hour: 24, minute: 0, second: 0 }, FacetValue::Clock { frozen: false, hour: 0, minute: 60, second: 0 }, FacetValue::Clock { frozen: false, hour: 0, minute: 0, second: 60 }] {
        let mut r = sample();
        r.original[1] = bad;
        assert!(validate(&r).is_err());
    }
    for fov in [0.99f32, 179.01, 0.0, 180.0, f32::NAN, f32::INFINITY, -5.0] {
        let mut r = sample();
        r.original[5] = FacetValue::Camera(CameraMode::Studio { pos: [0.0; 3], target: [0.0; 3], fov_deg: fov });
        assert!(validate(&r).is_err(), "fov {fov}");
    }
    let mut r = sample();
    r.original[0] = FacetValue::Pose(Pose { pos: [100000.01, 0.0, 0.0], heading: 0.0 });
    assert!(validate(&r).is_err());
}

#[test]
fn truncation_at_every_offset_is_refused() {
    for rec in [sample(), WorldRecord { original: vec![], ledger: vec![], studio_pose: None, ..sample() }] {
        let text = format(&rec).unwrap();
        for cut in 0..text.len() {
            assert!(parse(&text[..cut]).is_err(), "prefix of {cut} bytes accepted");
            assert!(parse_bytes(&text.as_bytes()[..cut]).is_err());
        }
        assert!(parse(&text).is_ok());
        // extra bytes after the record are refused too
        assert!(parse(&format!("{text}\n")).is_err());
        assert!(parse(&format!("{text}x")).is_err());
        assert!(parse(&format!("{text}{text}")).is_err());
    }
}

#[test]
fn every_single_byte_substitution_is_refused() {
    // For every byte position and every other byte value (all 255): the result must be an error. FNV-1a is a bijection
    // per input byte, so a change in any covered byte changes the checksum; a change in the trailer breaks the match.
    let text = format(&sample()).unwrap();
    let orig = text.as_bytes().to_vec();
    let mut tried = 0usize;
    for i in 0..orig.len() {
        for v in 0..=255u8 {
            if v == orig[i] {
                continue;
            }
            let mut m = orig.clone();
            m[i] = v;
            tried += 1;
            if let Ok(r) = parse_bytes(&m) {
                panic!("flip at {i} to {v:#x} accepted (record equal to original: {})", r == sample());
            }
        }
    }
    assert_eq!(tried, orig.len() * 255);
}

#[test]
fn single_bit_flips_are_refused() {
    let text = format(&sample()).unwrap();
    for i in 0..text.len() {
        for bit in 0..8 {
            let mut m = text.as_bytes().to_vec();
            m[i] ^= 1 << bit;
            assert!(parse_bytes(&m).is_err(), "bit {bit} of byte {i}");
        }
    }
}

#[test]
fn byte_insertion_and_deletion_refused() {
    let text = format(&sample()).unwrap();
    let orig = text.as_bytes();
    for i in 0..orig.len() {
        let mut d = orig.to_vec();
        d.remove(i);
        assert!(parse_bytes(&d).is_err(), "deleting byte {i}");
        for v in [b' ', b'\n', b'0', b'#', b'a'] {
            let mut ins = orig.to_vec();
            ins.insert(i, v);
            assert!(parse_bytes(&ins).is_err(), "inserting {v} at {i}");
        }
    }
}

const POOL: &[&str] = &[
    " ", "  ", "\n", "\r\n", "\r", "#", "\u{feff}", "\t", "facet ", "ledger ", "end ", "end 0000000000000000\n", "villain-wear-world 2\n", "villain-wear-world 1\n",
    "protagonist ", "model ", "boot_id ", "written_at_ms ", "environment ", "studio_pose ", "pose", "clock", "weather", "entities", "input", "camera",
    "studio", "gameplay", "frozen", "running", "7fc00000", "7f800000", "ff800000", "80000000", "00000001", "ffffffff", "00000000", "0", "1", "24", "60",
    "99999999999999999999", "-1", "+1", "é", "\u{0}", "\u{202e}", "unknown", "ledger pose\n", "facet input 1\n", "facet pose 00000000 00000000 00000000 00000000\n",
];

fn mutate(seed: &str, rng: &mut Lcg) -> Vec<u8> {
    let mut b = seed.as_bytes().to_vec();
    for _ in 0..1 + rng.below(4) {
        if b.is_empty() {
            b.extend_from_slice(b"x");
        }
        let at = rng.below(b.len());
        match rng.below(6) {
            0 => b[at] = rng.next() as u8,
            1 => {
                b.remove(at);
            }
            2 => {
                let p = POOL[rng.below(POOL.len())].as_bytes();
                let tail = b.split_off(at);
                b.extend_from_slice(p);
                b.extend_from_slice(&tail);
            }
            3 => {
                let end = (at + 1 + rng.below(12)).min(b.len());
                b.drain(at..end);
            }
            4 => {
                let end = (at + 1 + rng.below(20)).min(b.len());
                let chunk = b[at..end].to_vec();
                let ins = rng.below(b.len());
                for (k, c) in chunk.iter().enumerate() {
                    b.insert(ins + k, *c);
                }
            }
            _ => b.truncate(at),
        }
        if b.len() > 6000 {
            b.truncate(6000);
        }
    }
    b
}

/// Replace the trailer so the checksum is right again (when the bytes are text with a final newline).
fn reseal_bytes(b: &[u8]) -> Vec<u8> {
    let s = match std::str::from_utf8(b) {
        Ok(s) => s,
        Err(_) => return b.to_vec(),
    };
    let trimmed = s.strip_suffix('\n').unwrap_or(s);
    match trimmed.rfind('\n') {
        Some(p) => seal(&s[..p + 1]).into_bytes(),
        None => b.to_vec(),
    }
}

fn check_accepted(rec: &WorldRecord) {
    assert!(validate(rec).is_ok());
    let t = format(rec).unwrap();
    assert!(t.len() <= MAX_FILE);
    assert_eq!(&parse(&t).unwrap(), rec, "accepted input does not round trip");
    assert_eq!(format(&parse(&t).unwrap()).unwrap(), t);
}

#[test]
fn thirty_thousand_mutations_never_panic_and_accepted_round_trip() {
    let seeds = [
        format(&sample()).unwrap(),
        format(&WorldRecord { original: vec![FacetValue::Camera(CameraMode::Gameplay)], ledger: vec![], studio_pose: None, ..sample() }).unwrap(),
    ];
    let mut rng = Lcg(0x57a7e);
    let (mut accepted_raw, mut accepted_sealed) = (0usize, 0usize);
    for n in 0..30_000 {
        let m = mutate(&seeds[n % seeds.len()], &mut rng);
        if let Ok(r) = parse_bytes(&m) {
            accepted_raw += 1;
            check_accepted(&r);
        }
        // sealed variant: the body parser sees the mutation instead of the checksum stopping it
        let sealed = reseal_bytes(&m);
        if let Ok(r) = parse_bytes(&sealed) {
            accepted_sealed += 1;
            check_accepted(&r);
        }
    }
    // an unmutated-equivalent mutation (e.g. a no-op or comment edit) must exist among sealed ones: the sealed path is exercised
    assert!(accepted_sealed > 0, "sealed mutations never reached acceptance, test is blind");
    eprintln!("raw accepted {accepted_raw}, sealed accepted {accepted_sealed}");
    // unsealed accepts are only possible if the mutation was a no-op
}

#[test]
fn raw_noise_never_panics() {
    let mut rng = Lcg(99);
    for _ in 0..5_000 {
        let n = rng.below(600);
        let b: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
        if let Ok(r) = parse_bytes(&b) {
            check_accepted(&r);
        }
        let t: String = (0..n).map(|_| (0x20 + rng.below(95) as u8) as char).collect();
        if let Ok(r) = parse(&t) {
            check_accepted(&r);
        }
        let t2 = format!("villain-wear-world 1\n{t}\n");
        let _ = parse(&reseal_str(&t2));
    }
    for t in ["", "\n", "\n\n", "end", "end \n", "villain-wear-world", "villain-wear-world\n", "villain-wear-world 1", "villain-wear-world 1\n", "villain-wear-world 1\nend 0000000000000000\n"] {
        assert!(parse(t).is_err(), "{t:?}");
    }
}
fn reseal_str(s: &str) -> String {
    String::from_utf8(reseal_bytes(s.as_bytes())).unwrap_or_default()
}

#[test]
fn size_and_line_limits() {
    let base = format(&sample()).unwrap();
    let cut = base[..base.len() - 1].rfind('\n').unwrap() + 1;
    let body = &base[..cut];
    // pad with comment lines to exactly MAX_FILE
    let pad_to = |total: usize| -> String {
        let mut b = body.to_string();
        let trailer = "end 0000000000000000\n".len();
        while b.len() + trailer < total {
            let room = total - trailer - b.len();
            let n = room.min(MAX_LINE + 1); // line incl. newline
            if room - n == 1 {
                // avoid leaving a 1-byte remainder that cannot be a line
                let n2 = n - 1;
                b.push('#');
                b.push_str(&"x".repeat(n2 - 2));
                b.push('\n');
            } else {
                b.push('#');
                b.push_str(&"x".repeat(n - 2));
                b.push('\n');
            }
        }
        seal(&b)
    };
    let exact = pad_to(MAX_FILE);
    assert_eq!(exact.len(), MAX_FILE);
    assert!(parse(&exact).is_ok(), "exactly the cap must be accepted");
    let over = pad_to(MAX_FILE + 1);
    assert_eq!(over.len(), MAX_FILE + 1);
    assert!(matches!(parse(&over), Err(RecordError::TooLarge { len }) if len == MAX_FILE + 1));
    assert!(matches!(parse_bytes(&vec![b'a'; 1_000_000]), Err(RecordError::TooLarge { .. })));

    // line length: 256 ok, 257 refused with the line number
    let ok_line = format!("#{}\n", "c".repeat(MAX_LINE - 1));
    assert_eq!(ok_line.len(), MAX_LINE + 1);
    assert!(parse(&seal(&format!("{body}{ok_line}"))).is_ok());
    let long = format!("#{}\n", "c".repeat(MAX_LINE));
    let t = seal(&format!("{body}{long}"));
    let e = parse(&t).unwrap_err();
    assert!(matches!(e, RecordError::LineTooLong { line } if line == body.lines().count() + 1), "{e}");
    // a long line cannot hide before the trailer or in the header
    assert!(matches!(parse(&format!("villain-wear-world 1{}\n", " ".repeat(300))), Err(RecordError::LineTooLong { line: 1 })));
}

#[test]
fn structural_refusals_with_plain_reasons_and_lines() {
    // duplicate facet
    let t = edit(|b| format!("{b}facet input 1\n"));
    let e = parse(&t).unwrap_err();
    assert!(e.to_string().contains("input appears twice"), "{e}");
    assert!(line_of(&e).is_some());
    // ledger facet without original
    let t = edit(|b| b.replace("ledger pose\n", "ledger weather\n").replace("facet weather 7 1\n", ""));
    assert!(refused_reason(&t).contains("no entry in original"));
    // duplicate ledger
    assert!(refused_reason(&edit(|b| format!("{b}ledger pose\n"))).contains("appears twice"));
    // unknown key, unknown facet, unknown environment
    assert!(refused_reason(&edit(|b| format!("{b}teleport 1\n"))).contains("unknown key 'teleport'"));
    assert!(refused_reason(&edit(|b| format!("{b}end 1\n"))).contains("unknown key 'end'"));
    assert!(refused_reason(&edit(|b| format!("{b}facet sky 1\n"))).contains("unknown facet"));
    assert!(refused_reason(&edit(|b| b.replace("dog-island", "moon"))).contains("unknown environment"));
    // duplicate scalar keys, missing keys
    assert!(refused_reason(&edit(|b| format!("{b}model 00000000000000bb\n"))).contains("appears twice"));
    assert!(refused_reason(&edit(|b| format!("{b}studio_pose 00000000 00000000 00000000 00000000\n"))).contains("appears twice"));
    for k in ["protagonist", "model", "environment", "written_at_ms", "boot_id"] {
        let t = edit(|b| b.lines().filter(|l| !l.starts_with(k)).map(|l| format!("{l}\n")).collect());
        assert!(matches!(parse(&t), Err(RecordError::Missing(m)) if m == k), "{k}");
    }
    // spacing and number syntax
    assert!(parse(&edit(|b| b.replace("model 00", "model  00"))).is_err());
    assert!(parse(&edit(|b| b.replace("written_at_ms 1000000", "written_at_ms 01000000"))).is_err());
    assert!(parse(&edit(|b| b.replace("written_at_ms 1000000", "written_at_ms +1000000"))).is_err());
    assert!(parse(&edit(|b| b.replace("written_at_ms 1000000", "written_at_ms 99999999999999999999"))).is_err());
    assert!(parse(&edit(|b| b.replace("model 00000000000000aa", "model 00000000000000AA"))).is_err());
    assert!(parse(&edit(|b| b.replace("model 00000000000000aa", "model 0xaa"))).is_err());
    assert!(parse(&edit(|b| b.replace("facet input 0", "facet input true"))).is_err());
    assert!(parse(&edit(|b| b.replace("facet input 0\n", "facet input 0 0\n"))).is_err());
    assert!(parse(&edit(|b| b.replace("facet input 0\n", "facet input 0 \n"))).is_err());
    assert!(parse(&edit(|b| b.replace("facet input 0\n", "\tfacet input 0\n"))).is_err());
    assert!(parse(&edit(|b| b.replace("facet weather 7 1", "facet weather 4294967296 1"))).is_err());
    assert!(parse(&edit(|b| b.replace("facet weather 7 1", "facet weather 4294967295 1"))).is_ok());
}

#[test]
fn higher_and_lower_versions_refused() {
    for (v, ok) in [("2", false), ("3", false), ("99999999999", false), ("0", false), ("1", true), ("01", false), ("1x", false), ("-1", false)] {
        let t = edit(|b| b.replacen("villain-wear-world 1", &format!("villain-wear-world {v}"), 1));
        assert_eq!(parse(&t).is_ok(), ok, "version {v}");
    }
    // a future version is reported as such even when its trailer cannot be checked by this build
    let t = "villain-wear-world 2\nsomething new\nend 0000000000000000\n";
    assert_eq!(parse(t), Err(RecordError::UnsupportedVersion(2)));
    assert!(RecordError::UnsupportedVersion(2).to_string().contains("newer"));
    assert_eq!(parse("villain-wear-world 2\ngarbage"), Err(RecordError::UnsupportedVersion(2)));
    assert_eq!(parse("villain-wear-world 99999999999\n"), Err(RecordError::UnsupportedVersion(u32::MAX)));
    assert_eq!(parse("not a record\n"), Err(RecordError::NotARecord));
    assert_eq!(parse("villain-wear-world1\n"), Err(RecordError::NotARecord));
}

#[test]
fn nan_inf_and_out_of_range_refused() {
    let sw = |from: &str, to: &str| edit(|b| b.replacen(from, to, 1));
    let sample_text = format(&sample()).unwrap();
    let pose_line = sample_text.lines().find(|l| l.starts_with("facet pose")).unwrap().to_string() + "\n";
    let pose_line = pose_line.as_str();
    let orig_toks: Vec<&str> = pose_line.trim_end().split(' ').skip(2).collect();
    for bad in ["7fc00000", "ffc00000", "7f800000", "ff800000", "7f800001"] {
        for (i, tok) in orig_toks.iter().enumerate() {
            let mut toks: Vec<&str> = orig_toks.clone();
            toks[i] = bad;
            let line = format!("facet pose {}\n", toks.join(" "));
            let t = sw(pose_line, &line);
            let r = refused_reason(&t);
            assert!(r.contains("NaN or infinity"), "{bad} in slot {i} ({tok}): {r}");
        }
        assert!(refused_reason(&edit(|b| b.replacen("studio_pose 41280000", &format!("studio_pose {bad}"), 1))).contains("NaN or infinity"));
    }
    assert!(parse(&sw("facet clock running 17 42 9", "facet clock running 24 42 9")).is_err());
    assert!(parse(&sw("facet clock running 17 42 9", "facet clock running 23 60 9")).is_err());
    assert!(parse(&sw("facet clock running 17 42 9", "facet clock running 23 59 60")).is_err());
    assert!(parse(&sw("facet clock running 17 42 9", "facet clock running 23 59 59")).is_ok());
    assert!(parse(&sw("facet clock running 17 42 9", "facet clock running 1 2")).is_err());
    assert!(parse(&sw("facet clock running 17 42 9", "facet clock paused 1 2 3")).is_err());
    assert!(parse(&sw("facet clock running 17 42 9", "facet clock running -1 2 3")).is_err());
    assert!(parse(&sw("facet clock running 17 42 9", "facet clock running 256 2 3")).is_err());
    // camera: fov and positions
    let cam = |pos: f32, fov: f32| WorldRecord {
        original: vec![FacetValue::Camera(CameraMode::Studio { pos: [pos, 0.0, 0.0], target: [0.0; 3], fov_deg: fov })],
        ledger: vec![],
        ..sample()
    };
    for (pos, fov, ok) in [(0.0, 1.0, true), (0.0, 179.0, true), (0.0, 0.9999, false), (0.0, 179.0001, false), (100000.0, 45.0, true), (-100000.0, 45.0, true), (100000.02, 45.0, false), (-100000.02, 45.0, false)] {
        assert_eq!(validate(&cam(pos, fov)).is_ok(), ok, "pos {pos} fov {fov}");
        // the parser must agree with the validator: hand-seal the same values
        let t = edit(|b| {
            let mut out = String::new();
            for l in b.lines() {
                if l.starts_with("facet camera") {
                    out.push_str(&format!("facet camera studio {:08x} 00000000 00000000 00000000 00000000 00000000 {:08x}\n", pos.to_bits(), fov.to_bits()));
                } else if l == "ledger camera" {
                } else {
                    out.push_str(l);
                    out.push('\n');
                }
            }
            out
        });
        assert_eq!(parse(&t).is_ok(), ok, "parse pos {pos} fov {fov}: {:?}", parse(&t).err());
    }
    let bits_line = |h: u32| edit(|b| b.replacen("c0466666", &format!("{h:08x}"), 1));
    assert!(parse(&bits_line(0x7f7fffff)).is_ok(), "max finite heading is allowed");
    assert!(parse(&bits_line(0x7f800000)).is_err());
    // position range in the pose facet and studio pose
    let big = 100_001.0f32.to_bits();
    assert!(refused_reason(&sw("facet pose c49a5000", &format!("facet pose {big:08x}"))).contains("outside"));
    assert!(refused_reason(&sw("studio_pose 41280000", &format!("studio_pose {big:08x}"))).contains("outside"));
}

#[test]
fn crlf_and_bom_policy_is_strict() {
    let t = format(&sample()).unwrap();
    let crlf = t.replace('\n', "\r\n");
    let e = parse(&crlf).unwrap_err();
    assert!(e.to_string().contains("carriage return"), "{e}");
    assert_eq!(line_of(&e), Some(1));
    // even a CRLF file whose checksum was recomputed over the CRLF bytes is refused
    assert!(parse(&reseal_str(&crlf)).is_err());
    let bom = format!("\u{feff}{t}");
    let e = parse(&bom).unwrap_err();
    assert!(e.to_string().contains("byte order mark"), "{e}");
    assert!(parse(&reseal_str(&bom)).is_err());
    assert!(parse(&t.replacen("# villain", "# vill\u{e9}in", 1)).is_err(), "non-ASCII");
    assert!(parse(&t.replacen("# villain", "# vill\u{0}in", 1)).is_err(), "NUL");
    assert!(parse(&t.replacen("# villain", "# vill\tin", 1)).is_err(), "tab");
    assert!(matches!(parse_bytes(&[0xff, 0xfe, 0x00]), Err(RecordError::NotText)));
    // comments and blank lines are allowed, and covered by the checksum
    let with_comments = edit(|b| b.replacen("\n", "\n\n# extra\n", 1) + "\n");
    assert!(parse(&with_comments).is_ok());
    assert!(parse(&with_comments.replace("# extra", "# extrA")).is_err());
}

#[test]
fn atomic_write_read_and_clear() {
    let d = Tmp::new("atomic");
    let p = d.file();
    assert!(read_file(&p).unwrap().is_none(), "missing file is Ok(None)");
    write_atomic(&p, &sample()).unwrap();
    assert_eq!(read_file(&p).unwrap().unwrap(), sample());
    assert!(!d.0.join("villain-wear-world.rec.new").exists(), "no temp left");
    let mut second = sample();
    second.written_at_ms += 5;
    write_atomic(&p, &second).unwrap();
    assert_eq!(read_file(&p).unwrap().unwrap(), second);

    // an invalid record is refused and the old file stays
    let mut bad = sample();
    bad.version = 9;
    assert!(write_atomic(&p, &bad).is_err());
    assert_eq!(read_file(&p).unwrap().unwrap(), second);

    // a stale half-written .new from a crash is replaced by the next write
    fs::write(d.0.join("villain-wear-world.rec.new"), b"villain-wear-world 1\nhalf").unwrap();
    write_atomic(&p, &sample()).unwrap();
    assert_eq!(read_file(&p).unwrap().unwrap(), sample());

    clear(&p).unwrap();
    assert!(!p.exists());
    assert!(read_file(&p).unwrap().is_none());
    clear(&p).unwrap(); // clearing nothing is fine
}

#[test]
fn failed_atomic_write_leaves_the_old_record() {
    let d = Tmp::new("fail");
    let p = d.file();
    write_atomic(&p, &sample()).unwrap();
    let before = fs::read(&p).unwrap();
    // make the temp path a directory so creating it fails
    fs::create_dir(d.0.join("villain-wear-world.rec.new")).unwrap();
    let mut newer = sample();
    newer.written_at_ms = 42;
    assert!(write_atomic(&p, &newer).is_err());
    assert_eq!(fs::read(&p).unwrap(), before, "old record must be byte-identical");
    assert_eq!(read_file(&p).unwrap().unwrap(), sample());
    // a fresh path whose write fails leaves no main file at all
    let d2 = Tmp::new("fail2");
    let p2 = d2.file();
    fs::create_dir(d2.0.join("villain-wear-world.rec.new")).unwrap();
    assert!(write_atomic(&p2, &sample()).is_err());
    assert!(!p2.exists());
    // a missing parent directory fails cleanly
    assert!(write_atomic(&d.0.join("nope").join("x.rec"), &sample()).is_err());
    // the target being a directory fails and leaves it alone
    let d3 = Tmp::new("fail3");
    let p3 = d3.file();
    fs::create_dir(&p3).unwrap();
    assert!(write_atomic(&p3, &sample()).is_err());
    assert!(p3.is_dir());
    assert!(!d3.0.join("villain-wear-world.rec.new").exists(), "temp removed after a failed rename");
}

#[test]
fn corrupt_and_oversized_files_are_reported_and_kept() {
    let d = Tmp::new("corrupt");
    let p = d.file();
    let good = format(&sample()).unwrap();
    // corrupt
    let mut bytes = good.clone().into_bytes();
    bytes[40] ^= 1;
    fs::write(&p, &bytes).unwrap();
    match read_file(&p) {
        Err(ReadError::Corrupt(e)) => assert!(!e.to_string().is_empty()),
        other => panic!("{other:?}"),
    }
    assert_eq!(fs::read(&p).unwrap(), bytes, "corrupt file must stay on disk");
    // truncated
    fs::write(&p, &good.as_bytes()[..good.len() / 2]).unwrap();
    assert!(matches!(read_file(&p), Err(ReadError::Corrupt(RecordError::Truncated))));
    assert!(p.exists());
    // empty file
    fs::write(&p, b"").unwrap();
    assert!(matches!(read_file(&p), Err(ReadError::Corrupt(_))));
    // not text
    fs::write(&p, [0xffu8, 0xfe, 0x00]).unwrap();
    assert!(matches!(read_file(&p), Err(ReadError::Corrupt(RecordError::NotText))));
    assert!(p.exists());
    // oversized: a sparse 1 GiB file is refused from its metadata, quickly, never read
    let f = fs::File::create(&p).unwrap();
    f.set_len(1 << 30).unwrap();
    drop(f);
    let t = std::time::Instant::now();
    match read_file(&p) {
        Err(ReadError::TooLarge { len }) => assert_eq!(len, 1 << 30),
        other => panic!("{other:?}"),
    }
    assert!(t.elapsed() < std::time::Duration::from_secs(1));
    assert!(p.exists());
    // exactly cap+1 is refused, exactly the cap is read
    fs::write(&p, vec![b'#'; MAX_FILE + 1]).unwrap();
    assert!(matches!(read_file(&p), Err(ReadError::TooLarge { len }) if len == MAX_FILE as u64 + 1));
    fs::write(&p, vec![b'#'; MAX_FILE]).unwrap();
    assert!(matches!(read_file(&p), Err(ReadError::Corrupt(_))));
    // a directory
    fs::remove_file(&p).unwrap();
    fs::create_dir(&p).unwrap();
    assert!(matches!(read_file(&p), Err(ReadError::NotAFile)));
    assert!(p.is_dir());
}

fn subj() -> WorldSubject {
    WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 0xaa }
}

#[test]
fn assess_table() {
    let rec = sample(); // written 1_000_000, boot feedbeef..., studio pose (10.5, -20.25, 3.0)
    let earlier_boot = 0x1111u64;
    let at = Pose { pos: [10.5, -20.25, 3.0], heading: 0.0 };
    let max_age = 3_600_000u64;
    let go = |r: &WorldRecord, now: u64, boot: u64, subj: WorldSubject, pose: Option<Pose>, radius: f32| -> Assessment { assess(r, now, boot, max_age, subj, pose, radius) };

    // fresh
    let a = go(&rec, 1_060_000, earlier_boot, subj(), Some(at), 5.0);
    assert_eq!(a.staleness, Staleness::Fresh);
    assert!(a.may_restore());
    assert!(!a.reason.is_empty());
    // age boundary: exactly max_age is fresh, one more is too old
    assert_eq!(go(&rec, 1_000_000 + max_age, earlier_boot, subj(), Some(at), 5.0).staleness, Staleness::Fresh);
    let a = go(&rec, 1_000_000 + max_age + 1, earlier_boot, subj(), Some(at), 5.0);
    assert_eq!(a.staleness, Staleness::TooOld);
    assert!(!a.may_restore());
    // now == written is fresh (age 0), now < written is from the future
    assert_eq!(go(&rec, 1_000_000, earlier_boot, subj(), Some(at), 5.0).staleness, Staleness::Fresh);
    let a = go(&rec, 999_999, earlier_boot, subj(), Some(at), 5.0);
    assert_eq!(a.staleness, Staleness::FromTheFuture);
    assert!(!a.may_restore());
    // same boot: a live session, never recovery, even when everything else fits
    let a = go(&rec, 1_060_000, rec.boot_id, subj(), Some(at), 5.0);
    assert_eq!(a.staleness, Staleness::SameBoot);
    assert!(!a.may_restore());
    // different subject: protagonist or model
    assert_eq!(go(&rec, 1_060_000, earlier_boot, WorldSubject { protagonist: cac_core::WorldProtagonist::Jason, model_key: 0xaa }, Some(at), 5.0).staleness, Staleness::DifferentSubject);
    assert_eq!(go(&rec, 1_060_000, earlier_boot, WorldSubject { protagonist: subj().protagonist, model_key: 0xab }, Some(at), 5.0).staleness, Staleness::DifferentSubject);
    // pose near / far, boundary, 3D distance
    let near = Pose { pos: [13.5, -20.25, 7.0], heading: 0.0 }; // distance 5 exactly
    assert_eq!(go(&rec, 1_060_000, earlier_boot, subj(), Some(near), 5.0).staleness, Staleness::Fresh);
    assert_eq!(go(&rec, 1_060_000, earlier_boot, subj(), Some(near), 4.99).staleness, Staleness::FarFromStudio);
    let far = Pose { pos: [500.0, 0.0, 0.0], heading: 0.0 };
    let a = go(&rec, 1_060_000, earlier_boot, subj(), Some(far), 5.0);
    assert_eq!(a.staleness, Staleness::FarFromStudio);
    assert!(!a.may_restore());
    // unknown player pose, NaN pose, bad radius: refuse, never guess
    assert_eq!(go(&rec, 1_060_000, earlier_boot, subj(), None, 5.0).staleness, Staleness::PoseUnknown);
    assert_eq!(go(&rec, 1_060_000, earlier_boot, subj(), Some(Pose { pos: [f32::NAN, 0.0, 0.0], heading: 0.0 }), 5.0).staleness, Staleness::PoseUnknown);
    for r in [f32::NAN, f32::INFINITY, -1.0] {
        assert_eq!(go(&rec, 1_060_000, earlier_boot, subj(), Some(at), r).staleness, Staleness::PoseUnknown, "radius {r}");
    }
    // no studio pose recorded: the pose check is skipped
    let mut nopose = sample();
    nopose.studio_pose = None;
    assert_eq!(go(&nopose, 1_060_000, earlier_boot, subj(), None, 5.0).staleness, Staleness::Fresh);
    assert_eq!(go(&nopose, 1_060_000, earlier_boot, subj(), Some(far), 5.0).staleness, Staleness::Fresh);
    // everything else still applies without a pose
    assert_eq!(go(&nopose, 1_060_000, nopose.boot_id, subj(), None, 5.0).staleness, Staleness::SameBoot);
    assert_eq!(go(&nopose, 1_060_000, earlier_boot, WorldSubject { protagonist: cac_core::WorldProtagonist::Unknown, model_key: 9 }, None, 5.0).staleness, Staleness::DifferentSubject);
    // extreme clock values do not overflow
    let mut huge = sample();
    huge.written_at_ms = u64::MAX;
    assert_eq!(assess(&huge, 0, earlier_boot, u64::MAX, subj(), Some(at), 5.0).staleness, Staleness::FromTheFuture);
    assert_eq!(assess(&rec, u64::MAX, earlier_boot, u64::MAX, subj(), Some(at), 5.0).staleness, Staleness::Fresh);
}

#[test]
fn checksum_is_fnv1a_64() {
    // published FNV-1a 64 test vectors
    assert_eq!(checksum(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(checksum(b"a"), 0xaf63_dc4c_8601_ec8c);
    assert_eq!(checksum(b"foobar"), 0x8594_4171_f739_67e8);
    let _ = worldrec::VERSION;
}
