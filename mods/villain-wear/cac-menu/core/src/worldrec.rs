//! The durable world restore record: written BEFORE the studio's first world write, deleted only after a verified
//! restore, read on the next launch to recover from a crash (see AB3-state-capture-camera.md, sec 2.4).
//!
//! It is a safety document, so the parser is strict: anything not exactly understood is refused, never ignored,
//! and a half-written or damaged file can never be mistaken for a valid one.
//!
//! ```text
//! villain-wear-world 1
//! # comment
//! protagonist 0123456789abcdef          u64, 16 lowercase hex digits
//! model 00000000000000aa                u64, 16 lowercase hex digits
//! environment dressing-room             dressing-room | dog-island | character-studio | floating-platform | current-location
//! written_at_ms 123456                  decimal u64, no leading zeros
//! boot_id fedcba9876543210              u64, 16 lowercase hex digits
//! studio_pose <x> <y> <z> <heading>     optional; each float = f32 bit pattern, 8 lowercase hex digits
//! facet pose <x> <y> <z> <heading>
//! facet clock <frozen|running> <hour> <minute> <second>
//! facet weather <id> <0|1 locked>
//! facet entities <0|1 frozen> <0|1 population_stopped>
//! facet input <0|1 blocked>
//! facet camera gameplay
//! facet camera studio <px> <py> <pz> <tx> <ty> <tz> <fov>
//! ledger <facet name>                   one line per facet we have written
//! end 0123456789abcdef                  FNV-1a 64 checksum
//! ```
//!
//! CHECKSUM: FNV-1a 64 (offset 0xcbf29ce484222325, prime 0x100000001b3) over every byte from the start of the file
//! up to and including the newline that ends the line before `end`. Written as 16 lowercase hex digits. The final
//! `end` line must be followed by exactly one `\n` and nothing else. FNV-1a is a bijection per input byte, so any
//! single-byte change of the covered bytes necessarily changes the checksum.
//!
//! LINE ENDINGS / BOM POLICY: STRICT. Only `\n`. A `\r` (CRLF) or a UTF-8 byte order mark is refused with a plain
//! reason, as is any non-printable or non-ASCII byte: the record is machine-written, so a changed line ending means
//! an editor or transfer touched it, and its checksum would not match anyway. Refusing is the safe answer.
//!
//! Tokens are separated by exactly one space (no tabs, no double spaces, no leading or trailing space). Blank lines
//! and `#` comment lines are allowed between the header and the `end` line (they are covered by the checksum).
//! Keys may appear in any order, each at most once (`facet` lines: each facet at most once; `ledger`: likewise).
//! Required: protagonist, model, environment, written_at_ms, boot_id. `parse` keeps the order of `facet` and
//! `ledger` lines, `format` writes `original` and `ledger` in the order given, so round trips are exact.
//!
//! LIMITS: file at most `MAX_FILE` (4096) bytes, line at most `MAX_LINE` (256) bytes, version 1 only (a higher
//! version is `UnsupportedVersion`, never half-read), unknown keys refused, positions finite and within
//! +-`MAX_COORD`, heading finite, fov 1..=179, hour 0..=23, minute and second 0..=59. NaN and infinity refused.

use crate::world::{CameraMode, Environment, Facet, FacetValue, Pose, Subject};
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub const VERSION: u32 = 1;
pub const MAX_FILE: usize = 4096;
pub const MAX_LINE: usize = 256;
pub const MAX_COORD: f32 = 100_000.0;
const MAGIC: &str = "villain-wear-world";

/// The authoritative restore record.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldRecord {
    pub version: u32,
    pub protagonist: u64,
    pub model: u64,
    pub environment: Environment,
    /// Wall-clock ms (the machine's `now_ms` at Open, see `world_machine::WorldRecord::written_at_ms`). Assessed by a
    /// LATER process, so it must survive a restart: not boot-relative or process-relative. A smaller epoch than
    /// `now_ms` of the assessing run is required for the record to be accepted (otherwise `FromTheFuture`).
    pub written_at_ms: u64,
    /// Random id of the game run that wrote it.
    pub boot_id: u64,
    pub studio_pose: Option<Pose>,
    /// One value per facet at most.
    pub original: Vec<FacetValue>,
    /// Facets we have written, each at most once, each with an entry in `original`.
    pub ledger: Vec<Facet>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordError {
    /// More than `MAX_FILE` bytes.
    TooLarge { len: usize },
    /// Bytes are not UTF-8.
    NotText,
    /// A line longer than `MAX_LINE` (1-based).
    LineTooLong { line: usize },
    /// First line is not `villain-wear-world N`.
    NotARecord,
    /// Version other than 1 (newer files are refused, never half-read).
    UnsupportedVersion(u32),
    /// No complete `end` line: the file was cut short.
    Truncated,
    /// The checksum does not match the content.
    BadChecksum { line: usize },
    /// A malformed or out-of-range line (1-based).
    Line { line: usize, reason: String },
    /// A required key never appeared.
    Missing(&'static str),
    /// A structurally complete record that breaks a rule (from `validate`/`format`).
    Invalid(String),
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecordError::TooLarge { len } => write!(f, "record is {len} bytes, more than the {MAX_FILE} allowed"),
            RecordError::NotText => write!(f, "record is not text"),
            RecordError::LineTooLong { line } => write!(f, "line {line} is longer than {MAX_LINE} bytes"),
            RecordError::NotARecord => write!(f, "not a villain-wear world record (bad first line)"),
            RecordError::UnsupportedVersion(0) => write!(f, "record version 0 is not valid"),
            RecordError::UnsupportedVersion(v) => write!(f, "record version {v} is newer than this build reads (version {VERSION})"),
            RecordError::Truncated => write!(f, "record is cut short (no complete end line)"),
            RecordError::BadChecksum { line } => write!(f, "line {line}: checksum does not match the content (damaged record)"),
            RecordError::Line { line, reason } => write!(f, "line {line}: {reason}"),
            RecordError::Missing(k) => write!(f, "required key '{k}' is missing"),
            RecordError::Invalid(r) => write!(f, "invalid record: {r}"),
        }
    }
}
impl std::error::Error for RecordError {}

/// FNV-1a 64.
pub fn checksum(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

// ---- names -------------------------------------------------------------------------------------------------------

fn env_token(e: Environment) -> &'static str {
    match e {
        Environment::DressingRoom => "dressing-room",
        Environment::DogIsland => "dog-island",
        Environment::CharacterStudio => "character-studio",
        Environment::FloatingPlatform => "floating-platform",
        Environment::CurrentLocation => "current-location",
    }
}
fn env_from(s: &str) -> Option<Environment> {
    Environment::ALL.iter().copied().find(|e| env_token(*e) == s)
}
fn facet_token(f: Facet) -> &'static str {
    match f {
        Facet::Pose => "pose",
        Facet::Clock => "clock",
        Facet::Weather => "weather",
        Facet::Entities => "entities",
        Facet::Input => "input",
        Facet::Camera => "camera",
    }
}
fn facet_from(s: &str) -> Option<Facet> {
    Facet::ALL.iter().copied().find(|f| facet_token(*f) == s)
}

// ---- validation --------------------------------------------------------------------------------------------------

fn coord_problem(v: f32, what: &str) -> Option<String> {
    if !v.is_finite() {
        Some(format!("{what} is not finite"))
    } else if v.abs() > MAX_COORD {
        Some(format!("{what} is outside +-{MAX_COORD} units"))
    } else {
        None
    }
}
fn pose_problem(p: &Pose, what: &str) -> Option<String> {
    for (i, c) in p.pos.iter().enumerate() {
        if let Some(r) = coord_problem(*c, &format!("{what} position {}", ["x", "y", "z"][i])) {
            return Some(r);
        }
    }
    if !p.heading.is_finite() {
        return Some(format!("{what} heading is not finite"));
    }
    None
}
fn value_problem(v: &FacetValue) -> Option<String> {
    match v {
        FacetValue::Pose(p) => pose_problem(p, "pose"),
        FacetValue::Clock { hour, minute, second, .. } => {
            if *hour > 23 {
                Some(format!("hour {hour} is not 0-23"))
            } else if *minute > 59 {
                Some(format!("minute {minute} is not 0-59"))
            } else if *second > 59 {
                Some(format!("second {second} is not 0-59"))
            } else {
                None
            }
        }
        FacetValue::Weather { .. } | FacetValue::Entities { .. } | FacetValue::Input { .. } => None,
        FacetValue::Camera(CameraMode::Gameplay) => None,
        FacetValue::Camera(CameraMode::Studio { pos, target, fov_deg }) => {
            for (i, c) in pos.iter().enumerate() {
                if let Some(r) = coord_problem(*c, &format!("camera position {}", ["x", "y", "z"][i])) {
                    return Some(r);
                }
            }
            for (i, c) in target.iter().enumerate() {
                if let Some(r) = coord_problem(*c, &format!("camera target {}", ["x", "y", "z"][i])) {
                    return Some(r);
                }
            }
            if !fov_deg.is_finite() || *fov_deg < 1.0 || *fov_deg > 179.0 {
                Some("camera fov is not within 1 to 179 degrees".to_string())
            } else {
                None
            }
        }
    }
}

/// Every rule a record must meet to be written or acted on.
pub fn validate(rec: &WorldRecord) -> Result<(), RecordError> {
    let bad = |s: String| Err(RecordError::Invalid(s));
    if rec.version != VERSION {
        return bad(format!("version {} (only {VERSION} is supported)", rec.version));
    }
    if let Some(p) = &rec.studio_pose {
        if let Some(r) = pose_problem(p, "studio pose") {
            return bad(r);
        }
    }
    let mut seen: Vec<Facet> = Vec::new();
    for v in &rec.original {
        let f = v.facet();
        if seen.contains(&f) {
            return bad(format!("facet {} appears twice in original", facet_token(f)));
        }
        seen.push(f);
        if let Some(r) = value_problem(v) {
            return bad(format!("{}: {r}", facet_token(f)));
        }
    }
    let mut led: Vec<Facet> = Vec::new();
    for f in &rec.ledger {
        if led.contains(f) {
            return bad(format!("facet {} appears twice in the ledger", facet_token(*f)));
        }
        led.push(*f);
        if !seen.contains(f) {
            return bad(format!("ledger facet {} has no entry in original", facet_token(*f)));
        }
    }
    Ok(())
}

// ---- format ------------------------------------------------------------------------------------------------------

fn fx(v: f32) -> String {
    format!("{:08x}", v.to_bits())
}
fn b(v: bool) -> &'static str {
    if v { "1" } else { "0" }
}

/// Deterministic text for a valid record; refuses an invalid one.
pub fn format(rec: &WorldRecord) -> Result<String, RecordError> {
    validate(rec)?;
    let mut s = String::new();
    s.push_str(&format!("{MAGIC} {}\n", rec.version));
    s.push_str("# villain-wear world restore record: written by the program, do not edit\n");
    s.push_str(&format!("protagonist {:016x}\n", rec.protagonist));
    s.push_str(&format!("model {:016x}\n", rec.model));
    s.push_str(&format!("environment {}\n", env_token(rec.environment)));
    s.push_str(&format!("written_at_ms {}\n", rec.written_at_ms));
    s.push_str(&format!("boot_id {:016x}\n", rec.boot_id));
    if let Some(p) = &rec.studio_pose {
        s.push_str(&format!("studio_pose {} {} {} {}\n", fx(p.pos[0]), fx(p.pos[1]), fx(p.pos[2]), fx(p.heading)));
    }
    for v in &rec.original {
        match v {
            FacetValue::Pose(p) => s.push_str(&format!("facet pose {} {} {} {}\n", fx(p.pos[0]), fx(p.pos[1]), fx(p.pos[2]), fx(p.heading))),
            FacetValue::Clock { frozen, hour, minute, second } => {
                s.push_str(&format!("facet clock {} {hour} {minute} {second}\n", if *frozen { "frozen" } else { "running" }))
            }
            FacetValue::Weather { id, locked } => s.push_str(&format!("facet weather {id} {}\n", b(*locked))),
            FacetValue::Entities { frozen, population_stopped } => s.push_str(&format!("facet entities {} {}\n", b(*frozen), b(*population_stopped))),
            FacetValue::Input { blocked } => s.push_str(&format!("facet input {}\n", b(*blocked))),
            FacetValue::Camera(CameraMode::Gameplay) => s.push_str("facet camera gameplay\n"),
            FacetValue::Camera(CameraMode::Studio { pos, target, fov_deg }) => s.push_str(&format!(
                "facet camera studio {} {} {} {} {} {} {}\n",
                fx(pos[0]),
                fx(pos[1]),
                fx(pos[2]),
                fx(target[0]),
                fx(target[1]),
                fx(target[2]),
                fx(*fov_deg)
            )),
        }
    }
    for f in &rec.ledger {
        s.push_str(&format!("ledger {}\n", facet_token(*f)));
    }
    let sum = checksum(s.as_bytes());
    s.push_str(&format!("end {sum:016x}\n"));
    if s.len() > MAX_FILE {
        return Err(RecordError::TooLarge { len: s.len() });
    }
    Ok(s)
}

// ---- parse -------------------------------------------------------------------------------------------------------

fn err<T>(line: usize, reason: impl Into<String>) -> Result<T, RecordError> {
    Err(RecordError::Line { line, reason: reason.into() })
}

fn hex_digits(t: &str, n: usize) -> Option<u64> {
    if t.len() != n || !t.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
        return None;
    }
    u64::from_str_radix(t, 16).ok()
}
fn dec_u64(t: &str) -> Option<u64> {
    if t.is_empty() || !t.bytes().all(|c| c.is_ascii_digit()) || (t.len() > 1 && t.starts_with('0')) {
        return None;
    }
    t.parse().ok()
}
fn float(t: &str, line: usize, what: &str) -> Result<f32, RecordError> {
    match hex_digits(t, 8) {
        None => err(line, format!("{what} must be 8 lowercase hex digits (f32 bits)")),
        Some(bits) => {
            let v = f32::from_bits(bits as u32);
            if v.is_finite() {
                Ok(v)
            } else {
                err(line, format!("{what} is NaN or infinity"))
            }
        }
    }
}
fn flag(t: &str, line: usize, what: &str) -> Result<bool, RecordError> {
    match t {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => err(line, format!("{what} must be 0 or 1")),
    }
}
fn small(t: &str, line: usize, what: &str, max: u64) -> Result<u8, RecordError> {
    match dec_u64(t) {
        Some(v) if v <= max => Ok(v as u8),
        Some(_) => err(line, format!("{what} is out of range (0-{max})")),
        None => err(line, format!("{what} must be a plain decimal number")),
    }
}
fn need(toks: &[&str], n: usize, line: usize, what: &str) -> Result<(), RecordError> {
    if toks.len() == n {
        Ok(())
    } else {
        err(line, format!("{what} needs exactly {} values", n - 1))
    }
}

fn parse_facet(toks: &[&str], line: usize) -> Result<FacetValue, RecordError> {
    if toks.len() < 2 {
        return err(line, "facet needs a name");
    }
    let f = match facet_from(toks[1]) {
        Some(f) => f,
        None => return err(line, format!("unknown facet '{}'", toks[1])),
    };
    let t = &toks[1..]; // t[0] = facet name
    let v = match f {
        Facet::Pose => {
            need(t, 5, line, "facet pose")?;
            FacetValue::Pose(Pose {
                pos: [float(t[1], line, "x")?, float(t[2], line, "y")?, float(t[3], line, "z")?],
                heading: float(t[4], line, "heading")?,
            })
        }
        Facet::Clock => {
            need(t, 5, line, "facet clock")?;
            let frozen = match t[1] {
                "frozen" => true,
                "running" => false,
                _ => return err(line, "clock state must be frozen or running"),
            };
            FacetValue::Clock { frozen, hour: small(t[2], line, "hour", 23)?, minute: small(t[3], line, "minute", 59)?, second: small(t[4], line, "second", 59)? }
        }
        Facet::Weather => {
            need(t, 3, line, "facet weather")?;
            let id = match dec_u64(t[1]) {
                Some(v) if v <= u32::MAX as u64 => v as u32,
                _ => return err(line, "weather id must be a plain decimal u32"),
            };
            FacetValue::Weather { id, locked: flag(t[2], line, "locked")? }
        }
        Facet::Entities => {
            need(t, 3, line, "facet entities")?;
            FacetValue::Entities { frozen: flag(t[1], line, "frozen")?, population_stopped: flag(t[2], line, "population_stopped")? }
        }
        Facet::Input => {
            need(t, 2, line, "facet input")?;
            FacetValue::Input { blocked: flag(t[1], line, "blocked")? }
        }
        Facet::Camera => match t.get(1).copied() {
            Some("gameplay") => {
                need(t, 2, line, "facet camera gameplay")?;
                FacetValue::Camera(CameraMode::Gameplay)
            }
            Some("studio") => {
                need(t, 9, line, "facet camera studio")?;
                FacetValue::Camera(CameraMode::Studio {
                    pos: [float(t[2], line, "x")?, float(t[3], line, "y")?, float(t[4], line, "z")?],
                    target: [float(t[5], line, "target x")?, float(t[6], line, "target y")?, float(t[7], line, "target z")?],
                    fov_deg: float(t[8], line, "fov")?,
                })
            }
            _ => return err(line, "camera mode must be gameplay or studio"),
        },
    };
    if let Some(r) = value_problem(&v) {
        return err(line, r);
    }
    Ok(v)
}

/// Parse a record from bytes (non-UTF-8 is `NotText`).
pub fn parse_bytes(bytes: &[u8]) -> Result<WorldRecord, RecordError> {
    if bytes.len() > MAX_FILE {
        return Err(RecordError::TooLarge { len: bytes.len() });
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => parse(t),
        Err(_) => Err(RecordError::NotText),
    }
}

/// Parse and fully validate a record. Never panics, never allocates in proportion to anything but the 4 KiB cap.
pub fn parse(text: &str) -> Result<WorldRecord, RecordError> {
    let bytes = text.as_bytes();
    if bytes.len() > MAX_FILE {
        return Err(RecordError::TooLarge { len: bytes.len() });
    }
    // Byte policy and line lengths, in one pass.
    let mut line = 1usize;
    let mut run = 0usize;
    for (i, &c) in bytes.iter().enumerate() {
        if c == b'\n' {
            line += 1;
            run = 0;
            continue;
        }
        run += 1;
        if run > MAX_LINE {
            return Err(RecordError::LineTooLong { line });
        }
        if c == b'\r' {
            return err(line, "carriage return (CRLF line endings are not accepted)");
        }
        if c >= 0x80 {
            if i < 3 && bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
                return err(line, "byte order mark is not accepted");
            }
            return err(line, "non-ASCII byte");
        }
        if !(0x20..=0x7e).contains(&c) {
            return err(line, "control character");
        }
    }
    // Header.
    let first_end = match text.find('\n') {
        Some(p) => p,
        None => {
            return if text.starts_with(MAGIC) { Err(RecordError::Truncated) } else { Err(RecordError::NotARecord) };
        }
    };
    let head = &text[..first_end];
    let ver = match head.strip_prefix(MAGIC).and_then(|r| r.strip_prefix(' ')) {
        Some(v) => v,
        None => return Err(RecordError::NotARecord),
    };
    match dec_u64(ver) {
        Some(v) if v == VERSION as u64 => {}
        Some(v) => return Err(RecordError::UnsupportedVersion(v.min(u32::MAX as u64) as u32)),
        None => return Err(RecordError::NotARecord),
    }
    // Trailer and checksum.
    if !text.ends_with('\n') {
        return Err(RecordError::Truncated);
    }
    let without_last = &text[..text.len() - 1];
    let split = match without_last.rfind('\n') {
        Some(p) => p,
        None => return Err(RecordError::Truncated),
    };
    let body = &text[..split + 1];
    let trailer = &without_last[split + 1..];
    let trailer_line = body.bytes().filter(|&c| c == b'\n').count() + 1;
    let sum_text = match trailer.strip_prefix("end ") {
        Some(s) => s,
        None => return Err(RecordError::Truncated),
    };
    let stored = match hex_digits(sum_text, 16) {
        Some(v) => v,
        None => return err(trailer_line, "checksum must be 16 lowercase hex digits"),
    };
    if stored != checksum(body.as_bytes()) {
        return Err(RecordError::BadChecksum { line: trailer_line });
    }
    // Body.
    let mut protagonist = None;
    let mut model = None;
    let mut environment = None;
    let mut written = None;
    let mut boot = None;
    let mut studio_pose: Option<Pose> = None;
    let mut original: Vec<FacetValue> = Vec::new();
    let mut ledger: Vec<(Facet, usize)> = Vec::new();
    let mut seen_pose = false;
    for (idx, raw) in body.split('\n').enumerate() {
        let ln = idx + 1;
        if ln == 1 || (raw.is_empty() && ln == trailer_line) {
            continue;
        }
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let toks: Vec<&str> = raw.split(' ').collect();
        if toks.iter().any(|t| t.is_empty()) {
            return err(ln, "empty token (extra or trailing space)");
        }
        let dup = |k: &str| RecordError::Line { line: ln, reason: format!("'{k}' appears twice") };
        match toks[0] {
            "protagonist" | "model" | "boot_id" => {
                need(&toks, 2, ln, toks[0])?;
                let v = match hex_digits(toks[1], 16) {
                    Some(v) => v,
                    None => return err(ln, format!("{} must be 16 lowercase hex digits", toks[0])),
                };
                let slot = match toks[0] {
                    "protagonist" => &mut protagonist,
                    "model" => &mut model,
                    _ => &mut boot,
                };
                if slot.is_some() {
                    return Err(dup(toks[0]));
                }
                *slot = Some(v);
            }
            "environment" => {
                need(&toks, 2, ln, "environment")?;
                if environment.is_some() {
                    return Err(dup("environment"));
                }
                environment = match env_from(toks[1]) {
                    Some(e) => Some(e),
                    None => return err(ln, format!("unknown environment '{}'", toks[1])),
                };
            }
            "written_at_ms" => {
                need(&toks, 2, ln, "written_at_ms")?;
                if written.is_some() {
                    return Err(dup("written_at_ms"));
                }
                written = match dec_u64(toks[1]) {
                    Some(v) => Some(v),
                    None => return err(ln, "written_at_ms must be a plain decimal u64"),
                };
            }
            "studio_pose" => {
                need(&toks, 5, ln, "studio_pose")?;
                if seen_pose {
                    return Err(dup("studio_pose"));
                }
                seen_pose = true;
                let p = Pose {
                    pos: [float(toks[1], ln, "x")?, float(toks[2], ln, "y")?, float(toks[3], ln, "z")?],
                    heading: float(toks[4], ln, "heading")?,
                };
                if let Some(r) = pose_problem(&p, "studio pose") {
                    return err(ln, r);
                }
                studio_pose = Some(p);
            }
            "facet" => {
                let v = parse_facet(&toks, ln)?;
                if original.iter().any(|o| o.facet() == v.facet()) {
                    return err(ln, format!("facet {} appears twice", facet_token(v.facet())));
                }
                original.push(v);
            }
            "ledger" => {
                need(&toks, 2, ln, "ledger")?;
                let f = match facet_from(toks[1]) {
                    Some(f) => f,
                    None => return err(ln, format!("unknown facet '{}'", toks[1])),
                };
                if ledger.iter().any(|(g, _)| *g == f) {
                    return err(ln, format!("ledger facet {} appears twice", toks[1]));
                }
                ledger.push((f, ln));
            }
            other => return err(ln, format!("unknown key '{other}'")),
        }
    }
    for (f, ln) in &ledger {
        if !original.iter().any(|o| o.facet() == *f) {
            return err(*ln, format!("ledger facet {} has no entry in original", facet_token(*f)));
        }
    }
    let rec = WorldRecord {
        version: VERSION,
        protagonist: protagonist.ok_or(RecordError::Missing("protagonist"))?,
        model: model.ok_or(RecordError::Missing("model"))?,
        environment: environment.ok_or(RecordError::Missing("environment"))?,
        written_at_ms: written.ok_or(RecordError::Missing("written_at_ms"))?,
        boot_id: boot.ok_or(RecordError::Missing("boot_id"))?,
        studio_pose,
        original,
        ledger: ledger.into_iter().map(|(f, _)| f).collect(),
    };
    validate(&rec)?;
    Ok(rec)
}

// ---- files -------------------------------------------------------------------------------------------------------

#[derive(Debug)]
pub enum ReadError {
    Io(io::Error),
    /// Larger than `MAX_FILE`; refused without reading it.
    TooLarge { len: u64 },
    /// Not a regular file (a directory, for example).
    NotAFile,
    /// The file is there but is not a valid record. It is NOT deleted: the caller decides.
    Corrupt(RecordError),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Io(e) => write!(f, "cannot read the record: {e}"),
            ReadError::TooLarge { len } => write!(f, "record file is {len} bytes, more than the {MAX_FILE} allowed (not read)"),
            ReadError::NotAFile => write!(f, "record path is not a regular file"),
            ReadError::Corrupt(e) => write!(f, "record is corrupt: {e}"),
        }
    }
}
impl std::error::Error for ReadError {}

fn sibling_new(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".new");
    PathBuf::from(s)
}

/// Write `<path>.new`, flush it to disk (best effort), then rename over `path`. On any failure the old record at
/// `path` is untouched. Refuses an invalid record before touching the disk.
pub fn write_atomic(path: &Path, rec: &WorldRecord) -> io::Result<()> {
    let text = format(rec).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
    let tmp = sibling_new(path);
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
    let written = file.write_all(text.as_bytes()).and_then(|_| file.flush());
    if let Err(e) = written {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    let _ = file.sync_all();
    drop(file);
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Some(dir) = path.parent() {
        let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
        if let Ok(d) = fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

/// Missing file = `Ok(None)`. A file over the cap is refused from its metadata alone. Never deletes anything.
pub fn read_file(path: &Path) -> Result<Option<WorldRecord>, ReadError> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ReadError::Io(e)),
    };
    if !meta.is_file() {
        return Err(ReadError::NotAFile);
    }
    if meta.len() > MAX_FILE as u64 {
        return Err(ReadError::TooLarge { len: meta.len() });
    }
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ReadError::Io(e)),
    };
    let mut buf = Vec::new();
    file.take(MAX_FILE as u64 + 1).read_to_end(&mut buf).map_err(ReadError::Io)?;
    if buf.len() > MAX_FILE {
        return Err(ReadError::TooLarge { len: buf.len() as u64 });
    }
    parse_bytes(&buf).map(Some).map_err(ReadError::Corrupt)
}

/// Delete the record (and a leftover `<path>.new`). A missing file is success.
pub fn clear(path: &Path) -> io::Result<()> {
    let _ = fs::remove_file(sibling_new(path));
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

// ---- crash recovery decision -------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staleness {
    /// May be used for crash recovery.
    Fresh,
    /// Older than the allowed age.
    TooOld,
    /// Written later than now: the clock epoch is not shared, so the age is meaningless.
    FromTheFuture,
    /// Written by this very run: a live session, not a crash. Leave it alone.
    SameBoot,
    /// Another protagonist or model than the record's.
    DifferentSubject,
    /// The record has a studio pose and the player is not near it.
    FarFromStudio,
    /// The record has a studio pose but the player's pose is unknown (or the radius is unusable): cannot verify.
    PoseUnknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assessment {
    pub staleness: Staleness,
    pub reason: &'static str,
}

impl Assessment {
    pub fn may_restore(&self) -> bool {
        self.staleness == Staleness::Fresh
    }
}

/// Pure decision: may this record drive crash recovery now? Checks, in order: earlier boot, not from the future,
/// within `max_age_ms`, same subject, and (only when the record has a studio pose) the player within `near_radius`
/// units of it. Never moves anyone on a guess: any doubt is a refusal with its reason.
pub fn assess(rec: &WorldRecord, now_ms: u64, boot_id: u64, max_age_ms: u64, current_subject: Subject, current_pose: Option<Pose>, near_radius: f32) -> Assessment {
    let a = |staleness, reason| Assessment { staleness, reason };
    if rec.boot_id == boot_id {
        return a(Staleness::SameBoot, "record was written by this run: a live session, not a crash");
    }
    if rec.written_at_ms > now_ms {
        return a(Staleness::FromTheFuture, "record is dated after now: its clock cannot be compared");
    }
    if now_ms - rec.written_at_ms > max_age_ms {
        return a(Staleness::TooOld, "record is older than the allowed age");
    }
    if rec.protagonist != current_subject.protagonist.code() || rec.model != current_subject.model_key {
        return a(Staleness::DifferentSubject, "the player is not the character the record was made for");
    }
    if let Some(studio) = &rec.studio_pose {
        let cur = match current_pose {
            Some(p) if p.pos.iter().all(|c| c.is_finite()) => p,
            _ => return a(Staleness::PoseUnknown, "the player's position is unknown, so it cannot be compared with the studio pose"),
        };
        if !near_radius.is_finite() || near_radius < 0.0 {
            return a(Staleness::PoseUnknown, "the near radius is not usable");
        }
        let d2: f64 = (0..3).map(|i| (cur.pos[i] as f64 - studio.pos[i] as f64).powi(2)).sum();
        if d2.sqrt() > near_radius as f64 {
            return a(Staleness::FarFromStudio, "the player is not near the studio pose (the game or the player moved on)");
        }
    }
    a(Staleness::Fresh, "record is recent, from an earlier run, for this character")
}
