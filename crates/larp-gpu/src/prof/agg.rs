//! The sampling profiler's counting and formatting (`LARP_PROFILE_CPU`, see [`super`]).
//!
//! No system calls here: the sampler hands in what it saw (a thread's class, where its instruction
//! pointer and its first two callers are) and gets the tables back as text, so the tests run anywhere.

use std::collections::HashMap;
use std::fmt::Write as _;

/// The most distinct places the counting keeps (leaf places, and leaf+caller chains, each). A sample
/// past the cap is counted in [`Agg::dropped`]: a long run cannot grow the profiler without bound.
pub const MAX_KEYS: usize = 300_000;
/// The module index of "no place" (a caller that was not found).
pub const NO_MODULE: u16 = u16::MAX;
/// The module index of addresses in no known module (64 KiB buckets).
pub const ANON: u16 = 0;

/// What a sampled thread was doing.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum State {
    /// Executing user-mode code (a spin is running too: it cannot be told apart).
    Run,
    /// Blocked in a system call that waits (events, semaphores, sleeps, the message queue, the I/O queue).
    Wait,
    /// In some other system call (I/O, memory, yields).
    Syscall,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Run => "run",
            State::Wait => "wait",
            State::Syscall => "sys",
        }
    }
}

/// Where a module comes from.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    /// An image the loader mapped for the title: raw addresses, no symbols.
    Title,
    /// The program's own image (the Rust code; its PDB resolves the addresses offline).
    Ours,
    /// Any other loaded module (system DLLs, the driver, SDL, ...): places are named by their nearest export.
    Dll,
    /// Memory that belongs to no module.
    Anon,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Title => "title",
            Kind::Ours => "ours",
            Kind::Dll => "dll",
            Kind::Anon => "anon",
        }
    }
}

/// A place in a module. `bucket` is the bucket's first RVA: 16 bytes for the title's and our image, the
/// nearest export for a DLL (256 bytes where it has none close), a 64 KiB page number for [`Kind::Anon`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Loc {
    pub module: u16,
    pub bucket: u32,
}

impl Loc {
    pub const NONE: Loc = Loc {
        module: NO_MODULE,
        bucket: 0,
    };
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct LeafKey {
    pub class: u16,
    pub state: State,
    pub at: Loc,
}

/// A leaf place with the first two call sites found for it (in the title's or our code).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ChainKey {
    pub class: u16,
    pub state: State,
    pub leaf: Loc,
    pub c1: Loc,
    pub c2: Loc,
}

/// A module the samples fell in.
#[derive(Clone, Debug)]
pub struct Module {
    pub name: String,
    pub kind: Kind,
    pub base: usize,
    pub size: usize,
    /// Exported functions by RVA, ascending (DLLs; filled when the first sample lands in the module).
    pub exports: Vec<(u32, String)>,
    pub exports_read: bool,
}

impl Module {
    pub fn new(name: &str, kind: Kind, base: usize, size: usize) -> Self {
        Module {
            name: name.to_owned(),
            kind,
            base,
            size,
            exports: Vec::new(),
            exports_read: false,
        }
    }

    /// The export at or before `rva`, with its RVA.
    pub fn nearest(&self, rva: u32) -> Option<(u32, &str)> {
        let at = self.exports.partition_point(|(r, _)| *r <= rva);
        at.checked_sub(1).map(|i| (self.exports[i].0, self.exports[i].1.as_str()))
    }

    /// The bucket of `rva` (see [`Loc`]).
    pub fn bucket(&self, rva: u32) -> u32 {
        match self.kind {
            Kind::Title | Kind::Ours => rva & !0xF,
            Kind::Dll => match self.nearest(rva) {
                Some((export, _)) if rva - export < 0x1000 => export,
                _ => rva & !0xFF,
            },
            Kind::Anon => rva,
        }
    }
}

/// The class names and modules the counts refer to.
#[derive(Clone, Debug)]
pub struct Names {
    pub classes: Vec<String>,
    class_index: HashMap<String, u16>,
    pub modules: Vec<Module>,
}

impl Default for Names {
    fn default() -> Self {
        Names {
            classes: Vec::new(),
            class_index: HashMap::new(),
            modules: vec![Module::new("anon", Kind::Anon, 0, 0)],
        }
    }
}

impl Names {
    pub fn class(&mut self, name: &str) -> u16 {
        if let Some(&id) = self.class_index.get(name) {
            return id;
        }
        let id = self.classes.len() as u16;
        self.classes.push(name.to_owned());
        self.class_index.insert(name.to_owned(), id);
        id
    }

    pub fn add_module(&mut self, module: Module) -> u16 {
        self.modules.push(module);
        (self.modules.len() - 1) as u16
    }

    fn class_name(&self, class: u16) -> &str {
        self.classes.get(class as usize).map_or("?", String::as_str)
    }

    /// `module+0xRVA`, or `module!export` for a DLL place that has one, `anon@0xADDRESS` for no module.
    pub fn place(&self, loc: Loc) -> String {
        let Some(module) = self.modules.get(loc.module as usize) else {
            return "-".to_owned();
        };
        match module.kind {
            Kind::Anon => format!("anon@{:#x}", u64::from(loc.bucket) << 16),
            Kind::Dll => match module.nearest(loc.bucket) {
                Some((export, sym)) if export == loc.bucket => format!("{}!{sym}", module.name),
                _ => format!("{}+{:#x}", module.name, loc.bucket),
            },
            _ => format!("{}+{:#x}", module.name, loc.bucket),
        }
    }
}

/// What one thread has been seen doing.
#[derive(Clone, Copy, Default, Debug)]
pub struct ThreadTotals {
    pub class: u16,
    pub run: u64,
    pub wait: u64,
    pub sys: u64,
    /// CPU cycles the thread used (all of them, sampled or not).
    pub cycles: u64,
}

/// Samples counted over a window or a whole run.
#[derive(Clone, Default, Debug)]
pub struct Agg {
    pub leaf: HashMap<LeafKey, u64>,
    pub chain: HashMap<ChainKey, u64>,
    pub threads: HashMap<u32, ThreadTotals>,
    pub samples: u64,
    pub dropped: u64,
    /// Cycles the whole process used (the share base of the threads' `cycles`).
    pub process_cycles: u64,
}

impl Agg {
    pub fn add(&mut self, tid: u32, class: u16, state: State, leaf: Loc, c1: Loc, c2: Loc) {
        self.samples += 1;
        let t = self.threads.entry(tid).or_default();
        t.class = class;
        match state {
            State::Run => t.run += 1,
            State::Wait => t.wait += 1,
            State::Syscall => t.sys += 1,
        }
        let leaf_key = LeafKey { class, state, at: leaf };
        if self.leaf.len() < MAX_KEYS || self.leaf.contains_key(&leaf_key) {
            *self.leaf.entry(leaf_key).or_insert(0) += 1;
        } else {
            self.dropped += 1;
        }
        if c1.module == NO_MODULE {
            return;
        }
        let chain_key = ChainKey { class, state, leaf, c1, c2 };
        if self.chain.len() < MAX_KEYS || self.chain.contains_key(&chain_key) {
            *self.chain.entry(chain_key).or_insert(0) += 1;
        }
    }

    /// A thread used `delta` cycles since the last look.
    pub fn add_cycles(&mut self, tid: u32, class: u16, delta: u64) {
        let t = self.threads.entry(tid).or_default();
        t.class = class;
        t.cycles += delta;
    }

    pub fn merge(&mut self, other: &Agg) {
        for (k, n) in &other.leaf {
            if self.leaf.len() < MAX_KEYS || self.leaf.contains_key(k) {
                *self.leaf.entry(*k).or_insert(0) += n;
            } else {
                self.dropped += n;
            }
        }
        for (k, n) in &other.chain {
            if self.chain.len() < MAX_KEYS || self.chain.contains_key(k) {
                *self.chain.entry(*k).or_insert(0) += n;
            }
        }
        for (tid, o) in &other.threads {
            let t = self.threads.entry(*tid).or_default();
            t.class = o.class;
            t.run += o.run;
            t.wait += o.wait;
            t.sys += o.sys;
            t.cycles += o.cycles;
        }
        self.samples += other.samples;
        self.dropped += other.dropped;
        self.process_cycles += other.process_cycles;
    }

    pub fn clear(&mut self) {
        *self = Agg::default();
    }
}

/// A system call's state from the name of its stub (`NtWaitForSingleObject`), `None` for a name that is
/// not a system call's.
pub fn syscall_state(name: &str) -> Option<State> {
    let rest = name.strip_prefix("Nt").or_else(|| name.strip_prefix("Zw"))?;
    const WAITS: [&str; 6] = ["Wait", "Delay", "Sleep", "RemoveIoCompletion", "GetMessage", "Suspend"];
    Some(if WAITS.iter().any(|w| rest.contains(w)) {
        State::Wait
    } else {
        State::Syscall
    })
}

/// Whether the 8 bytes before an address (`before[7]` is the byte just before it) end in a `call`
/// instruction, so the address can be a return address: `E8 rel32`, or `FF /2` with any
/// ModRM/SIB/displacement form.
pub fn follows_call(before: &[u8; 8]) -> bool {
    let back = |n: usize| before[8 - n];
    if back(5) == 0xE8 {
        return true;
    }
    for len in 2..=7usize {
        if back(len) != 0xFF {
            continue;
        }
        let modrm = back(len - 1);
        if (modrm >> 3) & 7 != 2 {
            continue;
        }
        let (mode, rm) = (modrm >> 6, modrm & 7);
        let mut size = 2;
        if mode != 3 && rm == 4 {
            size += 1;
        }
        size += match mode {
            0 if rm == 5 => 4,
            0 if rm == 4 && len >= 3 && back(len - 2) & 7 == 5 => 4,
            1 => 1,
            2 => 4,
            _ => 0,
        };
        if size == len {
            return true;
        }
    }
    false
}

/// The named exports of a mapped PE image, ascending by RVA and one name per address (`Nt...` before
/// `Zw...`; forwarders left out). `read(rva, len)` gives up to `len` bytes of the image at `rva`
/// (fewer at the end of readable memory), `None` where there are none.
pub fn parse_exports(read: &dyn Fn(u32, usize) -> Option<Vec<u8>>, size: usize) -> Vec<(u32, String)> {
    fn u32_at(b: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
    }
    let parse = || -> Option<Vec<(u32, String)>> {
        let nt = u32_at(&read(0x3C, 4)?, 0)?;
        let header = read(nt, 0x90)?;
        // "PE\0\0" and a PE32+ optional header; its first data directory is the export table.
        if header.get(..4)? != b"PE\0\0" || u32_at(&header, 0x18)? & 0xFFFF != 0x20B {
            return None;
        }
        let (dir, dir_size) = (u32_at(&header, 0x88)?, u32_at(&header, 0x8C)?);
        if dir == 0 || dir as usize >= size {
            return None;
        }
        let table = read(dir, 0x28)?;
        let (functions, names) = (u32_at(&table, 0x14)? as usize, u32_at(&table, 0x18)? as usize);
        if functions > 100_000 || names > 100_000 {
            return None;
        }
        let function_rvas = read(u32_at(&table, 0x1C)?, functions * 4)?;
        let name_rvas = read(u32_at(&table, 0x20)?, names * 4)?;
        let ordinals = read(u32_at(&table, 0x24)?, names * 2)?;
        let mut out = Vec::with_capacity(names);
        for i in 0..names {
            let (Some(name_rva), Some(ordinal)) = (u32_at(&name_rvas, i * 4), ordinals.get(i * 2..i * 2 + 2)) else {
                break;
            };
            let ordinal = u16::from_le_bytes([ordinal[0], ordinal[1]]) as usize;
            let Some(rva) = u32_at(&function_rvas, ordinal * 4) else { continue };
            // An export that points into the export table is a forwarder (`NTDLL.RtlFoo`), not code.
            if rva == 0 || (rva >= dir && rva < dir.saturating_add(dir_size)) {
                continue;
            }
            let Some(text) = read(name_rva, 96) else { continue };
            let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
            out.push((rva, String::from_utf8_lossy(&text[..end]).into_owned()));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.starts_with("Zw").cmp(&b.1.starts_with("Zw"))).then_with(|| a.1.cmp(&b.1)));
        out.dedup_by_key(|e| e.0);
        Some(out)
    };
    parse().unwrap_or_default()
}

/// What the profiler knows about a thread when it names its class.
pub struct ThreadFacts<'a> {
    /// The title's main thread.
    pub main: bool,
    /// `ROLE_*` bits the thread noted for itself.
    pub roles: u32,
    /// A thread that runs title code (it registered, or the title made it).
    pub title: bool,
    /// The name it gave itself (`SetThreadDescription`), maybe empty.
    pub name: &'a str,
    /// The module its start address is in, when known.
    pub start: Option<(Kind, &'a str)>,
}

pub const ROLE_SUBMIT: u32 = 1;
pub const ROLE_PRESENT: u32 = 2;

/// A thread name without its trailing number (`larp-list-3` -> `larp-list`).
pub fn strip_number(name: &str) -> &str {
    name.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '-' | '_' | '#' | ' ' | ':'))
}

/// The class a thread is counted in.
pub fn class_name(f: &ThreadFacts) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if f.main {
        parts.push("main");
    }
    if f.roles & ROLE_SUBMIT != 0 {
        parts.push("submit");
    }
    if f.roles & ROLE_PRESENT != 0 {
        parts.push("present");
    }
    if !parts.is_empty() {
        return format!("title:{}", parts.join("+"));
    }
    let name = strip_number(f.name.trim());
    if f.title {
        return if name.is_empty() {
            "title:unnamed".to_owned()
        } else {
            format!("title:{name}")
        };
    }
    if !name.is_empty() {
        return name.to_owned();
    }
    match f.start {
        Some((Kind::Title, _)) => "title:unreg".to_owned(),
        Some((Kind::Ours, _)) => "ours:unnamed".to_owned(),
        Some((Kind::Dll, module)) => format!("dll:{}", module.strip_suffix(".dll").unwrap_or(module)),
        _ => "unnamed".to_owned(),
    }
}

/// Facts about the sampler itself, for the report's header.
#[derive(Clone, Copy, Default, Debug)]
pub struct Overhead {
    pub ticks: u64,
    pub missed_ticks: u64,
    pub suspends: u64,
    pub suspended_us: u64,
    pub suspend_max_us: u64,
    pub sampler_cpu_ms: u64,
}

fn pct(n: u64, of: u64) -> f64 {
    if of == 0 { 0.0 } else { n as f64 * 100.0 / of as f64 }
}

/// The `top` biggest of `counts`, by count and then by `tie` (so equal counts print the same way every time).
fn biggest<K: Copy, T: Ord>(counts: impl Iterator<Item = (K, u64)>, top: usize, tie: impl Fn(K) -> T) -> Vec<(K, u64)> {
    let mut all: Vec<(K, u64)> = counts.collect();
    all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| tie(a.0).cmp(&tie(b.0))));
    all.truncate(top);
    all
}

/// The report of `agg` as lines (the first starts `profile:`, the others are indented two spaces).
pub fn render(agg: &Agg, names: &Names, label: &str, secs: f64, over: &Overhead, top: usize) -> String {
    let mut out = String::new();
    let total = agg.samples;
    let (mut run, mut wait, mut sys) = (0u64, 0u64, 0u64);
    for t in agg.threads.values() {
        run += t.run;
        wait += t.wait;
        sys += t.sys;
    }
    let sampled = agg.threads.values().filter(|t| t.run + t.wait + t.sys > 0).count();
    let _ = write!(
        out,
        "profile: {label}, {secs:.1} s, {total} samples of {sampled} threads: running {:.1}%, waiting {:.1}%, other system calls {:.1}%",
        pct(run, total),
        pct(wait, total),
        pct(sys, total),
    );
    if agg.dropped > 0 {
        let _ = write!(out, ", {} samples not counted (table full)", agg.dropped);
    }
    let _ = write!(
        out,
        "\n  sampler: {} ticks ({} late), {} suspends of {:.0} us on average (longest {} us, {:.0} ms in all), own cpu {} ms",
        over.ticks,
        over.missed_ticks,
        over.suspends,
        if over.suspends == 0 { 0.0 } else { over.suspended_us as f64 / over.suspends as f64 },
        over.suspend_max_us,
        over.suspended_us as f64 / 1000.0,
        over.sampler_cpu_ms,
    );

    // By class: share of all samples, then the class's own run/wait/sys split.
    let mut by_class: HashMap<u16, [u64; 3]> = HashMap::new();
    let mut by_module: HashMap<u16, u64> = HashMap::new();
    for (k, n) in &agg.leaf {
        let c = by_class.entry(k.class).or_default();
        match k.state {
            State::Run => c[0] += n,
            State::Wait => c[1] += n,
            State::Syscall => c[2] += n,
        }
        *by_module.entry(k.at.module).or_insert(0) += n;
    }
    let classes = biggest(by_class.iter().map(|(c, v)| (*c, v.iter().sum::<u64>())), 12, |c| names.class_name(c).to_owned());
    out.push_str("\n  classes (share of samples; the class's own run/wait/sys):");
    for (class, n) in classes {
        let v = by_class[&class];
        let _ = write!(
            out,
            "\n    {:5.1}%  {:<22} run {:4.0}% wait {:4.0}% sys {:4.0}%",
            pct(n, total),
            names.class_name(class),
            pct(v[0], n),
            pct(v[1], n),
            pct(v[2], n),
        );
    }
    let modules = biggest(by_module.iter().map(|(m, n)| (*m, *n)), 8, |m| m);
    out.push_str("\n  modules:");
    for (module, n) in modules {
        let m = &names.modules[module as usize];
        let _ = write!(out, " {} [{}] {:.1}%;", m.name, m.kind.label(), pct(n, total));
    }

    let _ = write!(out, "\n  top {top} places (class, state, where the thread was):");
    for (k, n) in biggest(agg.leaf.iter().map(|(k, n)| (*k, *n)), top, |k| (k.class, k.state, k.at.module, k.at.bucket)) {
        let _ = write!(
            out,
            "\n    {:5.2}%  {:<22} {:<4} {}",
            pct(n, total),
            names.class_name(k.class),
            k.state.label(),
            names.place(k.at),
        );
    }

    for (heading, waiting) in [("waits: where and from which of our/the title's code", true), ("running: place <- called from", false)] {
        let rows = agg.chain.iter().filter(|(k, _)| (k.state != State::Run) == waiting).map(|(k, n)| (*k, *n));
        let rows = biggest(rows, 10, |k| (k.class, k.leaf.module, k.leaf.bucket, k.c1.bucket, k.c2.bucket));
        if rows.is_empty() {
            continue;
        }
        let _ = write!(out, "\n  {heading} (the callers are a guess from the stack):");
        for (k, n) in rows {
            let _ = write!(out, "\n    {:5.2}%  {:<22} {}  <- {}", pct(n, total), names.class_name(k.class), names.place(k.leaf), names.place(k.c1));
            if k.c2.module != NO_MODULE {
                let _ = write!(out, " <- {}", names.place(k.c2));
            }
        }
    }

    let cpu = biggest(agg.threads.iter().filter(|(_, t)| t.cycles > 0).map(|(tid, t)| (*tid, t.cycles)), 8, |t| t);
    if !cpu.is_empty() {
        out.push_str("\n  busiest threads (share of the process's cpu cycles; samples run/wait/sys):");
        for (tid, cycles) in cpu {
            let t = &agg.threads[&tid];
            let _ = write!(
                out,
                "\n    {:5.1}%  tid {tid:<6} {:<22} {}/{}/{}",
                pct(cycles, agg.process_cycles),
                names.class_name(t.class),
                t.run,
                t.wait,
                t.sys,
            );
        }
    }
    out
}

/// The whole run's counts as a tab-separated file for an offline reader:
/// `M` modules, `C` classes, `L` leaf places, `X` leaf places with their callers, `S` export names of
/// DLL places, `T` threads, `P` totals.
pub fn to_tsv(agg: &Agg, names: &Names, note: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# larp profile v1\t{note}");
    for (i, m) in names.modules.iter().enumerate() {
        let _ = writeln!(out, "M\t{i}\t{}\t{}\t{:#x}\t{:#x}", m.kind.label(), m.name, m.base, m.size);
    }
    for (i, c) in names.classes.iter().enumerate() {
        let _ = writeln!(out, "C\t{i}\t{c}");
    }
    let mut leaf: Vec<_> = agg.leaf.iter().collect();
    leaf.sort_by(|a, b| b.1.cmp(a.1));
    for (k, n) in leaf {
        let _ = writeln!(out, "L\t{}\t{}\t{}\t{:x}\t{n}", k.class, k.state.label(), k.at.module, k.at.bucket);
    }
    let mut chain: Vec<_> = agg.chain.iter().collect();
    chain.sort_by(|a, b| b.1.cmp(a.1));
    for (k, n) in chain {
        let _ = writeln!(
            out,
            "X\t{}\t{}\t{}\t{:x}\t{}\t{:x}\t{}\t{:x}\t{n}",
            k.class,
            k.state.label(),
            k.leaf.module,
            k.leaf.bucket,
            k.c1.module,
            k.c1.bucket,
            k.c2.module,
            k.c2.bucket,
        );
    }
    // The names of the DLL places that are an export (the tool has no way to read them).
    let mut symbols: Vec<Loc> = agg.leaf.keys().map(|k| k.at).chain(agg.chain.keys().map(|k| k.leaf)).collect();
    symbols.sort_by_key(|l| (l.module, l.bucket));
    symbols.dedup();
    for loc in symbols {
        let Some(m) = names.modules.get(loc.module as usize).filter(|m| m.kind == Kind::Dll) else { continue };
        if let Some((export, sym)) = m.nearest(loc.bucket).filter(|(export, _)| *export == loc.bucket) {
            let _ = writeln!(out, "S\t{}\t{export:x}\t{sym}", loc.module);
        }
    }
    let mut threads: Vec<_> = agg.threads.iter().collect();
    threads.sort_by_key(|(tid, _)| **tid);
    for (tid, t) in threads {
        let _ = writeln!(out, "T\t{tid}\t{}\t{}\t{}\t{}\t{}", t.class, t.run, t.wait, t.sys, t.cycles);
    }
    let _ = writeln!(out, "P\t{}\t{}\t{}", agg.samples, agg.process_cycles, agg.dropped);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        let mut n = Names::default();
        let title = n.add_module(Module::new("title.exe", Kind::Title, 0x1_4000_0000, 0x100_0000));
        assert_eq!(title, 1);
        n.add_module(Module::new("victory-amd.exe", Kind::Ours, 0x7ff6_0000_0000, 0x100_0000));
        let mut ntdll = Module::new("ntdll.dll", Kind::Dll, 0x7ffa_0000_0000, 0x20_0000);
        ntdll.exports = vec![(0x9_0000, "NtWaitForSingleObject".to_owned()), (0x9_0100, "NtYieldExecution".to_owned())];
        ntdll.exports_read = true;
        n.add_module(ntdll);
        n.class("title:main");
        n.class("larp-list");
        n
    }

    fn loc(module: u16, bucket: u32) -> Loc {
        Loc { module, bucket }
    }

    #[test]
    fn syscall_names_say_waiting_or_not() {
        assert_eq!(syscall_state("NtWaitForSingleObject"), Some(State::Wait));
        assert_eq!(syscall_state("ZwWaitForMultipleObjects"), Some(State::Wait));
        assert_eq!(syscall_state("NtDelayExecution"), Some(State::Wait));
        assert_eq!(syscall_state("NtRemoveIoCompletionEx"), Some(State::Wait));
        assert_eq!(syscall_state("NtUserMsgWaitForMultipleObjectsEx"), Some(State::Wait));
        assert_eq!(syscall_state("NtYieldExecution"), Some(State::Syscall));
        assert_eq!(syscall_state("NtReadFile"), Some(State::Syscall));
        assert_eq!(syscall_state("NtAlertThreadByThreadId"), Some(State::Syscall));
        assert_eq!(syscall_state("RtlAcquireSRWLockExclusive"), None);
        assert_eq!(syscall_state("memcpy"), None);
    }

    #[test]
    fn exports_come_out_sorted_with_forwarders_and_aliases_gone() {
        let mut image = vec![0u8; 0x400];
        let put32 = |image: &mut Vec<u8>, at: usize, v: u32| image[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put32(&mut image, 0x3C, 0x80);
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes());
        put32(&mut image, 0x80 + 0x88, 0x200);
        put32(&mut image, 0x80 + 0x8C, 0x80);
        for (at, v) in [(0x214, 4), (0x218, 4), (0x21C, 0x240), (0x220, 0x250), (0x224, 0x270)] {
            put32(&mut image, at, v);
        }
        // Functions: 0x1000 (two names), a forwarder into the table, and 0x800.
        for (i, rva) in [0x1000u32, 0x1000, 0x210, 0x800].into_iter().enumerate() {
            put32(&mut image, 0x240 + i * 4, rva);
        }
        for (i, rva) in [0x300u32, 0x308, 0x310, 0x318].into_iter().enumerate() {
            put32(&mut image, 0x250 + i * 4, rva);
            image[0x270 + i * 2..0x270 + i * 2 + 2].copy_from_slice(&(i as u16).to_le_bytes());
        }
        for (at, name) in [(0x300, "NtFoo"), (0x308, "ZwFoo"), (0x310, "Fwd"), (0x318, "Early")] {
            image[at..at + name.len()].copy_from_slice(name.as_bytes());
        }
        let read = |rva: u32, len: usize| image.get(rva as usize..).map(|s| s[..len.min(s.len())].to_vec());
        let exports = parse_exports(&read, image.len());
        assert_eq!(exports, vec![(0x800, "Early".to_owned()), (0x1000, "NtFoo".to_owned())]);
        // Garbage gives nothing, not a panic.
        let nothing = |_: u32, _: usize| Some(vec![0xFFu8; 0x100]);
        assert!(parse_exports(&nothing, 0x1000).is_empty());
        assert!(parse_exports(&|_, _| None, 0x1000).is_empty());
    }

    #[test]
    fn a_call_before_the_address_makes_it_a_return_address() {
        // call rel32
        assert!(follows_call(&[0, 0, 0, 0xE8, 1, 2, 3, 4]));
        // call rax; call r11 (41 FF D3)
        assert!(follows_call(&[0, 0, 0, 0, 0, 0, 0xFF, 0xD0]));
        assert!(follows_call(&[0, 0, 0, 0, 0, 0x41, 0xFF, 0xD3]));
        // call [rip+disp32]
        assert!(follows_call(&[0, 0, 0xFF, 0x15, 1, 2, 3, 4]));
        // call [rax+8]
        assert!(follows_call(&[0, 0, 0, 0, 0, 0xFF, 0x50, 0x08]));
        // call [rax+rcx*8+8]: FF 54 C8 08
        assert!(follows_call(&[0, 0, 0, 0, 0xFF, 0x54, 0xC8, 0x08]));
        // call [rax+disp32]
        assert!(!follows_call(&[0, 0xFF, 0x90, 1, 2, 3, 4, 0]));
        assert!(follows_call(&[0, 0, 0xFF, 0x90, 1, 2, 3, 4]));
        // call [rax]
        assert!(follows_call(&[0, 0, 0, 0, 0, 0, 0xFF, 0x10]));
        // mov, nop, jmp rel32 are not calls
        assert!(!follows_call(&[0x90, 0x90, 0x90, 0x90, 0x90, 0x48, 0x89, 0xC8]));
        assert!(!follows_call(&[0, 0, 0, 0xE9, 1, 2, 3, 4]));
        // FF /4 (jmp rax) is not a call
        assert!(!follows_call(&[0, 0, 0, 0, 0, 0, 0xFF, 0xE0]));
    }

    #[test]
    fn classes_follow_role_name_and_start_module() {
        let base = ThreadFacts { main: false, roles: 0, title: false, name: "", start: None };
        assert_eq!(class_name(&ThreadFacts { main: true, ..base }), "title:main");
        let both = ThreadFacts { main: true, roles: ROLE_SUBMIT | ROLE_PRESENT, ..base };
        assert_eq!(class_name(&both), "title:main+submit+present");
        assert_eq!(class_name(&ThreadFacts { roles: ROLE_SUBMIT, title: true, ..base }), "title:submit");
        assert_eq!(class_name(&ThreadFacts { name: "larp-list-3", ..base }), "larp-list");
        assert_eq!(class_name(&ThreadFacts { name: "larp XMA decoder 1", ..base }), "larp XMA decoder");
        assert_eq!(class_name(&ThreadFacts { title: true, name: "Worker_12", ..base }), "title:Worker");
        assert_eq!(class_name(&ThreadFacts { title: true, ..base }), "title:unnamed");
        assert_eq!(class_name(&ThreadFacts { start: Some((Kind::Title, "t.exe")), ..base }), "title:unreg");
        assert_eq!(class_name(&ThreadFacts { start: Some((Kind::Dll, "ntdll.dll")), ..base }), "dll:ntdll");
        assert_eq!(class_name(&base), "unnamed");
    }

    #[test]
    fn dll_buckets_use_the_export_when_close() {
        let n = names();
        let ntdll = &n.modules[3];
        assert_eq!(ntdll.bucket(0x9_0012), 0x9_0000);
        assert_eq!(ntdll.bucket(0x9_0100 + 0x2000), 0x9_2100);
        assert_eq!(ntdll.bucket(0x100), 0x100);
        assert_eq!(n.modules[1].bucket(0x1234_5678), 0x1234_5670);
    }

    #[test]
    fn counting_keeps_the_split_and_merges() {
        let mut a = Agg::default();
        let (t, ours, ntdll) = (loc(1, 0x1000), loc(2, 0x20), loc(3, 0x9_0000));
        a.add(10, 0, State::Run, t, loc(2, 0x30), Loc::NONE);
        a.add(10, 0, State::Run, t, loc(2, 0x30), Loc::NONE);
        a.add(10, 0, State::Wait, ntdll, ours, Loc::NONE);
        a.add(11, 1, State::Run, ours, Loc::NONE, Loc::NONE);
        a.add_cycles(10, 0, 500);
        a.process_cycles = 1000;
        assert_eq!(a.samples, 4);
        assert_eq!(a.leaf[&LeafKey { class: 0, state: State::Run, at: t }], 2);
        assert_eq!(a.chain.len(), 2, "a sample without callers makes no chain");
        let mut total = Agg::default();
        total.merge(&a);
        total.merge(&a);
        assert_eq!(total.samples, 8);
        assert_eq!(total.threads[&10].run, 4);
        assert_eq!(total.threads[&10].wait, 2);
        assert_eq!(total.threads[&10].cycles, 1000);
        assert_eq!(total.process_cycles, 2000);
        a.clear();
        assert_eq!(a.samples, 0);
        assert!(a.leaf.is_empty());
    }

    #[test]
    fn a_full_table_counts_new_places_as_dropped() {
        let mut a = Agg::default();
        for i in 0..MAX_KEYS as u32 {
            a.add(1, 0, State::Run, loc(1, i * 16), Loc::NONE, Loc::NONE);
        }
        a.add(1, 0, State::Run, loc(1, 0), Loc::NONE, Loc::NONE);
        assert_eq!(a.dropped, 0, "a place already in the table still counts");
        a.add(1, 0, State::Run, loc(1, u32::MAX & !0xF), Loc::NONE, Loc::NONE);
        assert_eq!(a.dropped, 1);
        assert_eq!(a.leaf.len(), MAX_KEYS);
    }

    #[test]
    fn the_report_names_what_dominates() {
        let n = names();
        let mut a = Agg::default();
        let (t, ours, ntdll) = (loc(1, 0x1000), loc(2, 0x20), loc(3, 0x9_0000));
        for _ in 0..60 {
            a.add(10, 0, State::Run, t, loc(2, 0x30), Loc::NONE);
        }
        for _ in 0..30 {
            a.add(10, 0, State::Wait, ntdll, ours, t);
        }
        for _ in 0..10 {
            a.add(11, 1, State::Run, ours, Loc::NONE, Loc::NONE);
        }
        a.add_cycles(10, 0, 750);
        a.add_cycles(11, 1, 250);
        a.process_cycles = 1000;
        let over = Overhead { ticks: 100, missed_ticks: 2, suspends: 100, suspended_us: 2500, suspend_max_us: 90, sampler_cpu_ms: 12 };
        let text = render(&a, &n, "last 30 s", 30.0, &over, 25);
        assert!(text.starts_with("profile: last 30 s, 30.0 s, 100 samples of 2 threads: running 70.0%, waiting 30.0%"), "{text}");
        assert!(text.contains("100 suspends of 25 us on average (longest 90 us"), "{text}");
        assert!(text.contains("title:main") && text.contains("run   67% wait   33%"), "{text}");
        assert!(text.contains("title.exe+0x1000"), "{text}");
        assert!(text.contains("ntdll.dll!NtWaitForSingleObject"), "{text}");
        assert!(text.contains("<- victory-amd.exe+0x20 <- title.exe+0x1000"), "{text}");
        assert!(text.contains("75.0%  tid 10"), "{text}");
        // The biggest place comes first.
        let first = text.find("title.exe+0x1000").unwrap();
        assert!(first < text.find("victory-amd.exe+0x20").unwrap());
        // Every line past the first is indented.
        assert!(text.lines().skip(1).all(|l| l.starts_with("  ")), "{text}");
        assert!(text.lines().all(|l| l.len() < 200), "{text}");
    }

    #[test]
    fn the_report_of_an_empty_window_does_not_divide_by_zero() {
        let text = render(&Agg::default(), &names(), "total", 0.0, &Overhead::default(), 25);
        assert!(text.starts_with("profile: total, 0.0 s, 0 samples of 0 threads: running 0.0%"), "{text}");
    }

    #[test]
    fn the_file_has_a_row_for_each_count() {
        let n = names();
        let mut a = Agg::default();
        a.add(10, 0, State::Wait, loc(3, 0x9_0000), loc(1, 0x1000), Loc::NONE);
        a.add_cycles(10, 0, 5);
        let tsv = to_tsv(&a, &n, "interval_us=1000");
        let rows: Vec<&str> = tsv.lines().collect();
        assert!(rows[0].starts_with("# larp profile v1\tinterval_us=1000"));
        assert!(rows.contains(&"M\t1\ttitle\ttitle.exe\t0x140000000\t0x1000000"));
        assert!(rows.contains(&"C\t0\ttitle:main"));
        assert!(rows.contains(&"L\t0\twait\t3\t90000\t1"));
        assert!(rows.contains(&"X\t0\twait\t3\t90000\t1\t1000\t65535\t0\t1"));
        assert!(rows.contains(&"S\t3\t90000\tNtWaitForSingleObject"));
        assert!(rows.contains(&"T\t10\t0\t0\t1\t0\t5"));
        assert!(rows.last().unwrap().starts_with("P\t1\t0\t0"));
    }
}
