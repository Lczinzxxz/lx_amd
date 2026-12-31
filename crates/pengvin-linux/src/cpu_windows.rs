use std::fmt;
use std::path::Path;

use crate::winapi;

pub const MAX_CPUS: usize = 1024;
pub const MIN_TITLE_CPUS: usize = 8;
pub const MIN_WORKER_CPUS: usize = 2;
pub const IO_MAX: usize = 8;
pub const IO_MIN: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CpuSet {
    bits: [u64; MAX_CPUS / 64],
}

impl From<crate::sys::CpuMask> for CpuSet {
    fn from(bits: crate::sys::CpuMask) -> CpuSet {
        CpuSet { bits }
    }
}

impl Default for CpuSet {
    fn default() -> CpuSet {
        CpuSet::new()
    }
}

impl CpuSet {
    pub const fn new() -> CpuSet {
        CpuSet {
            bits: [0; MAX_CPUS / 64],
        }
    }

    pub fn insert(&mut self, cpu: usize) {
        if cpu < MAX_CPUS {
            self.bits[cpu / 64] |= 1 << (cpu % 64);
        }
    }

    pub fn contains(&self, cpu: usize) -> bool {
        cpu < MAX_CPUS && self.bits[cpu / 64] >> (cpu % 64) & 1 != 0
    }

    pub fn len(&self) -> usize {
        self.bits.iter().map(|w| w.count_ones() as usize).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.bits.iter().all(|&w| w == 0)
    }

    pub fn first(&self) -> Option<usize> {
        self.iter().next()
    }

    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        (0..MAX_CPUS).filter(|&c| self.contains(c))
    }

    pub fn and(&self, other: &CpuSet) -> CpuSet {
        let mut out = *self;
        for (a, b) in out.bits.iter_mut().zip(other.bits) {
            *a &= b;
        }
        out
    }

    pub fn or(&self, other: &CpuSet) -> CpuSet {
        let mut out = *self;
        for (a, b) in out.bits.iter_mut().zip(other.bits) {
            *a |= b;
        }
        out
    }

    pub fn without(&self, other: &CpuSet) -> CpuSet {
        let mut out = *self;
        for (a, b) in out.bits.iter_mut().zip(other.bits) {
            *a &= !b;
        }
        out
    }

    pub fn parse_list(text: &str) -> Option<CpuSet> {
        let mut set = CpuSet::new();
        let text = text.trim();
        if text.is_empty() {
            return Some(set);
        }
        for part in text.split(',') {
            let (lo, hi) = match part.split_once('-') {
                Some((lo, hi)) => (
                    lo.trim().parse::<usize>().ok()?,
                    hi.trim().parse::<usize>().ok()?,
                ),
                None => {
                    let n = part.trim().parse::<usize>().ok()?;
                    (n, n)
                }
            };
            if lo > hi || hi >= MAX_CPUS {
                return None;
            }
            (lo..=hi).for_each(|c| set.insert(c));
        }
        Some(set)
    }
}

impl FromIterator<usize> for CpuSet {
    fn from_iter<I: IntoIterator<Item = usize>>(iter: I) -> CpuSet {
        let mut set = CpuSet::new();
        iter.into_iter().for_each(|c| set.insert(c));
        set
    }
}

impl fmt::Display for CpuSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        let mut cpus = self.iter().peekable();
        while let Some(lo) = cpus.next() {
            let mut hi = lo;
            while cpus.peek() == Some(&(hi + 1)) {
                hi = cpus.next().unwrap_or(hi);
            }
            if !first {
                f.write_str(",")?;
            }
            first = false;
            if lo == hi {
                write!(f, "{lo}")?;
            } else {
                write!(f, "{lo}-{hi}")?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for CpuSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CpuSet({self})")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Only,
    Performance,
    Efficiency,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cpu {
    pub id: usize,
    pub siblings: CpuSet,
    pub core_id: Option<u32>,
    pub cluster_id: Option<i64>,
    pub l3: Option<usize>,
    pub kind: Kind,
    pub base_khz: Option<u64>,
    pub highest_perf: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct L3 {
    pub cpus: CpuSet,
    pub size: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Topology {
    pub cpus: Vec<Cpu>,
    pub l3: Vec<L3>,
}

impl Topology {
    pub fn online(&self) -> CpuSet {
        self.cpus.iter().map(|c| c.id).collect()
    }

    pub fn cores_in(&self, set: &CpuSet) -> usize {
        self.cores(set).len()
    }

    /// Each core of `set` as its threads in `set`, preferred cores first (Windows reports no ranking here).
    pub fn cores(&self, set: &CpuSet) -> Vec<CpuSet> {
        let mut cores: Vec<_> = self
            .cpus
            .iter()
            .filter_map(|cpu| {
                let core = cpu.siblings.and(set);
                (core.first() == Some(cpu.id)).then_some((cpu.highest_perf, core))
            })
            .collect();
        cores.sort_by_key(|&(perf, _)| std::cmp::Reverse(perf));
        cores.into_iter().map(|(_, core)| core).collect()
    }

    fn of_kind(&self, kind: Kind) -> CpuSet {
        self.cpus
            .iter()
            .filter(|c| c.kind == kind)
            .map(|c| c.id)
            .collect()
    }
}

fn query_logical_info(rel: u32) -> Option<Vec<u8>> {
    let mut len = 0u32;
    // SAFETY: first call retrieves required byte size.
    unsafe { winapi::GetLogicalProcessorInformationEx(rel, std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: buffer is sized exactly as reported by Windows.
    if unsafe { winapi::GetLogicalProcessorInformationEx(rel, buf.as_mut_ptr().cast(), &mut len) }
        == 0
    {
        return None;
    }
    buf.truncate(len as usize);
    Some(buf)
}

/// The records of one kind, each its bytes after the header.
fn records(rel: u32) -> Vec<Vec<u8>> {
    const HEADER: usize = size_of::<winapi::SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX_HEADER>();
    let buf = query_logical_info(rel).unwrap_or_default();
    let (mut found, mut rest) = (Vec::new(), &buf[..]);
    while rest.len() >= HEADER {
        // SAFETY: the header's bytes are there; the read asks no alignment.
        let header = unsafe { rest.as_ptr().cast::<winapi::SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX_HEADER>().read_unaligned() };
        let size = header.Size as usize;
        if size < HEADER || size > rest.len() {
            break;
        }
        if header.Relationship == rel {
            found.push(rest[HEADER..size].to_vec());
        }
        rest = &rest[size..];
    }
    found
}

/// A cache of [`Layout`]. `kind` is Windows' `PROCESSOR_CACHE_TYPE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedCache {
    pub level: u8,
    pub associativity: u8,
    pub line_size: u16,
    pub bytes: u32,
    pub kind: u32,
    pub cpus: usize,
}

/// The first 64 logical processors as masks: which share a core, a package, a cache.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub cores: Vec<usize>,
    pub packages: Vec<usize>,
    pub caches: Vec<SharedCache>,
}

pub fn layout() -> Layout {
    let shared = |rel| -> Vec<usize> {
        records(rel)
            .iter()
            .filter(|body| body.len() >= size_of::<winapi::PROCESSOR_RELATIONSHIP>())
            .filter_map(|body| {
                // SAFETY: long enough, checked above; the read asks no alignment.
                let first = unsafe { body.as_ptr().cast::<winapi::PROCESSOR_RELATIONSHIP>().read_unaligned() }.GroupMask[0];
                (first.Group == 0 && first.Mask != 0).then_some(first.Mask as usize)
            })
            .collect()
    };
    let caches = records(winapi::RelationCache)
        .iter()
        .filter(|body| body.len() >= size_of::<winapi::CACHE_RELATIONSHIP>())
        .filter_map(|body| {
            // SAFETY: as above.
            let cache = unsafe { body.as_ptr().cast::<winapi::CACHE_RELATIONSHIP>().read_unaligned() };
            (cache.GroupMask.Group == 0 && cache.GroupMask.Mask != 0).then_some(SharedCache {
                level: cache.Level,
                associativity: cache.Associativity,
                line_size: cache.LineSize,
                bytes: cache.CacheSize,
                kind: cache.Type,
                cpus: cache.GroupMask.Mask as usize,
            })
        })
        .collect();
    Layout { cores: shared(winapi::RelationProcessorCore), packages: shared(winapi::RelationProcessorPackage), caches }
}

fn group_mask_to_cpuset(gm: &winapi::GROUP_AFFINITY) -> CpuSet {
    let mut set = CpuSet::new();
    let base = (gm.Group as usize) * 64;
    let mut mask = gm.Mask as u64;
    while mask != 0 {
        let bit = mask.trailing_zeros() as usize;
        set.insert(base + bit);
        mask &= mask - 1;
    }
    set
}

fn read_windows_topology() -> Topology {
    let mut topology = Topology::default();
    let mut eff_classes: Vec<(usize, u8)> = Vec::new();

    if let Some(buf) = query_logical_info(winapi::RelationProcessorCore) {
        let mut off = 0usize;
        let mut core_id = 0u32;
        while off + size_of::<winapi::SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX_HEADER>() <= buf.len()
        {
            // SAFETY: bounds checked above; read_unaligned handles arbitrary offsets.
            let hdr = unsafe {
                buf.as_ptr()
                    .add(off)
                    .cast::<winapi::SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX_HEADER>()
                    .read_unaligned()
            };
            if hdr.Size == 0 || off + hdr.Size as usize > buf.len() {
                break;
            }
            if hdr.Relationship == winapi::RelationProcessorCore {
                let body_off = off + size_of::<winapi::SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX_HEADER>();
                if body_off + size_of::<winapi::PROCESSOR_RELATIONSHIP>() <= buf.len() {
                    // SAFETY: bounds checked above.
                    let proc_rel = unsafe {
                        buf.as_ptr()
                            .add(body_off)
                            .cast::<winapi::PROCESSOR_RELATIONSHIP>()
                            .read_unaligned()
                    };
                    let mut siblings = CpuSet::new();
                    let gm_base = body_off + std::mem::offset_of!(winapi::PROCESSOR_RELATIONSHIP, GroupMask);
                    for g in 0..usize::from(proc_rel.GroupCount) {
                        let gm_off = gm_base + g * size_of::<winapi::GROUP_AFFINITY>();
                        if gm_off + size_of::<winapi::GROUP_AFFINITY>() > off + hdr.Size as usize {
                            break;
                        }
                        // SAFETY: bounds checked inside record.
                        let gm = unsafe {
                            buf.as_ptr()
                                .add(gm_off)
                                .cast::<winapi::GROUP_AFFINITY>()
                                .read_unaligned()
                        };
                        siblings = siblings.or(&group_mask_to_cpuset(&gm));
                    }
                    for id in siblings.iter() {
                        eff_classes.push((id, proc_rel.EfficiencyClass));
                        topology.cpus.push(Cpu {
                            id,
                            siblings,
                            core_id: Some(core_id),
                            cluster_id: None,
                            l3: None,
                            kind: Kind::Only,
                            base_khz: None,
                            highest_perf: None,
                        });
                    }
                    core_id += 1;
                }
            }
            off += hdr.Size as usize;
        }
    }

    // Classify Intel Hybrid P-cores vs E-cores using Windows `EfficiencyClass`
    // (higher value = Performance core on Intel 12th/13th/14th/Core Ultra CPUs).
    if let (Some(&(_, min_e)), Some(&(_, max_e))) = (
        eff_classes.iter().min_by_key(|&&(_, e)| e),
        eff_classes.iter().max_by_key(|&&(_, e)| e),
    ) && max_e > min_e
    {
        for cpu in &mut topology.cpus {
            if let Some(&(_, e)) = eff_classes.iter().find(|&&(id, _)| id == cpu.id) {
                cpu.kind = if e == max_e {
                    Kind::Performance
                } else {
                    Kind::Efficiency
                };
            }
        }
    }

    // Discover L3 cache domains (supports multi-CCD AMD and hybrid/NUMA Intel).
    if let Some(buf) = query_logical_info(winapi::RelationCache) {
        let mut off = 0usize;
        while off + size_of::<winapi::SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX_HEADER>() <= buf.len()
        {
            // SAFETY: bounds checked above.
            let hdr = unsafe {
                buf.as_ptr()
                    .add(off)
                    .cast::<winapi::SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX_HEADER>()
                    .read_unaligned()
            };
            if hdr.Size == 0 || off + hdr.Size as usize > buf.len() {
                break;
            }
            if hdr.Relationship == winapi::RelationCache {
                let body_off = off + size_of::<winapi::SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX_HEADER>();
                if body_off + size_of::<winapi::CACHE_RELATIONSHIP>() <= buf.len() {
                    // SAFETY: bounds checked above.
                    let cache = unsafe {
                        buf.as_ptr()
                            .add(body_off)
                            .cast::<winapi::CACHE_RELATIONSHIP>()
                            .read_unaligned()
                    };
                    if cache.Level == 3 && cache.Type != winapi::CacheInstruction {
                        let cpus = group_mask_to_cpuset(&cache.GroupMask);
                        let idx = match topology.l3.iter().position(|d| d.cpus == cpus) {
                            Some(i) => i,
                            None => {
                                topology.l3.push(L3 {
                                    cpus,
                                    size: u64::from(cache.CacheSize),
                                });
                                topology.l3.len() - 1
                            }
                        };
                        for cpu in &mut topology.cpus {
                            if cpus.contains(cpu.id) {
                                cpu.l3 = Some(idx);
                            }
                        }
                    }
                }
            }
            off += hdr.Size as usize;
        }
    }

    if topology.cpus.is_empty() {
        let count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(MAX_CPUS);
        for id in 0..count {
            let mut siblings = CpuSet::new();
            siblings.insert(id);
            topology.cpus.push(Cpu {
                id,
                siblings,
                core_id: Some(id as u32),
                cluster_id: None,
                l3: None,
                kind: Kind::Only,
                base_khz: None,
                highest_perf: None,
            });
        }
    }

    topology
}

pub fn read(_root: &Path) -> Topology {
    read_windows_topology()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Domains { sim: usize, render: usize },
    Domain(usize),
    PerformanceCores,
    OneDomain,
    TooSmall,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub sim: CpuSet,
    pub render: CpuSet,
    pub workers: CpuSet,
    pub io_workers: usize,
    pub why: Why,
}

impl Placement {
    pub fn partitioned(&self) -> bool {
        self.sim != self.workers
    }

    pub fn all(&self) -> CpuSet {
        self.sim.or(&self.render).or(&self.workers)
    }
}

fn io_count(topology: &Topology, set: &CpuSet) -> usize {
    topology
        .cores_in(set)
        .clamp(1, IO_MAX)
        .max(IO_MIN.min(set.len()))
}

pub fn place(topology: &Topology, allowed: &CpuSet) -> Placement {
    let online = topology.online();
    let usable = match online.and(allowed) {
        none if none.is_empty() => online,
        some => some,
    };
    let whole = |why| Placement {
        sim: usable,
        render: usable,
        workers: usable,
        io_workers: io_count(topology, &usable),
        why,
    };
    let mut domains: Vec<(usize, CpuSet)> = Vec::new();
    for (i, d) in topology.l3.iter().enumerate() {
        let cpus = d.cpus.and(&usable);
        if !cpus.is_empty() && !domains.iter().any(|(_, c)| *c == cpus) {
            domains.push((i, cpus));
        }
    }
    if domains.len() >= 2 {
        let Some((sim_at, sim)) = largest(topology, &domains, None) else {
            return whole(Why::TooSmall);
        };
        let rest = usable.without(&sim);
        if rest.len() < MIN_WORKER_CPUS {
            return whole(Why::TooSmall);
        }
        let Some((render_at, render)) = largest(topology, &domains, Some(sim_at)) else {
            return Placement {
                sim,
                render: sim,
                workers: rest,
                io_workers: io_count(topology, &rest),
                why: Why::Domain(sim_at),
            };
        };
        let workers = match rest.without(&render) {
            apart if apart.len() >= MIN_WORKER_CPUS => apart,
            _ => rest,
        };
        return Placement {
            sim,
            render,
            workers,
            io_workers: io_count(topology, &workers),
            why: Why::Domains {
                sim: sim_at,
                render: render_at,
            },
        };
    }
    let performance = topology.of_kind(Kind::Performance).and(&usable);
    let efficiency = topology.of_kind(Kind::Efficiency).and(&usable);
    if !performance.is_empty() && !efficiency.is_empty() {
        if efficiency.len() < MIN_WORKER_CPUS {
            return whole(Why::TooSmall);
        }
        // On Intel hybrid CPUs (12th/13th/14th/Core Ultra) with enough P-core threads,
        // pin sim and render strictly to P-cores so the OS never migrates hot game threads
        // onto slower E-cores; isolate background workers & DirectStorage I/O on E-cores.
        let title_cores = if performance.len() >= MIN_TITLE_CPUS {
            performance
        } else {
            usable
        };
        return Placement {
            sim: title_cores,
            render: title_cores,
            workers: efficiency,
            io_workers: io_count(topology, &efficiency),
            why: Why::PerformanceCores,
        };
    }
    whole(Why::OneDomain)
}

fn largest(
    topology: &Topology,
    domains: &[(usize, CpuSet)],
    besides: Option<usize>,
) -> Option<(usize, CpuSet)> {
    domains
        .iter()
        .filter(|(i, cpus)| Some(*i) != besides && cpus.len() >= MIN_TITLE_CPUS)
        .max_by_key(|(i, cpus)| {
            (
                topology.l3[*i].size,
                cpus.len(),
                std::cmp::Reverse(cpus.first()),
            )
        })
        .copied()
}

pub fn allowed() -> CpuSet {
    crate::sys::affinity(0).map_or_else(|_| CpuSet::new(), CpuSet::from)
}

pub fn pin(tid: i32, cpus: &CpuSet) -> std::io::Result<()> {
    crate::sys::set_affinity(tid, &cpus.bits)
}

pub fn pin_current(cpus: &CpuSet) -> std::io::Result<()> {
    pin(0, cpus)
}

pub fn unpin_current() -> std::io::Result<()> {
    pin_current(&host().1.all())
}

pub fn threads() -> usize {
    host().1.all().len().max(1)
}

pub fn host() -> &'static (Topology, Placement) {
    static HOST: std::sync::OnceLock<(Topology, Placement)> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        let topology = read_windows_topology();
        let placement = place(&topology, &allowed());
        (topology, placement)
    })
}

/// A weight for the title's control group on Linux; Windows has none.
pub fn title_weight() -> Option<u32> {
    None
}

/// The processor in the form of Linux's `/proc/cpuinfo`, for the readers both systems share: name, core and thread of each.
pub fn info_text() -> String {
    use std::arch::x86_64::__cpuid;
    let mut name = Vec::with_capacity(48);
    if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
        for leaf in 0x8000_0002..=0x8000_0004u32 {
            let words = __cpuid(leaf);
            for word in [words.eax, words.ebx, words.ecx, words.edx] {
                name.extend_from_slice(&word.to_le_bytes());
            }
        }
    }
    let name = String::from_utf8_lossy(&name);
    let name = name.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    let topology = &host().0;
    let mut text = String::new();
    for cpu in &topology.cpus {
        let core = cpu.siblings.first().unwrap_or(cpu.id);
        text += &format!("processor\t: {}\nmodel name\t: {name}\nphysical id\t: 0\ncore id\t\t: {core}\n\n", cpu.id);
    }
    text
}
