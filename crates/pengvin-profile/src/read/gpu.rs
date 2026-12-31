pub(super) mod chain;
pub mod slow;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

use serde_json::{Value, json};

use super::card::{Card, Command};
use super::cardview::pass_shape;
use super::cause::Causes;
use super::path::merged;
use super::{Quick, Recording};
use super::query::{self, Filter};
use super::text::{ms, percent};
use pengvin_probe::facts::{CARD, Counted, RayBuild};
use pengvin_probe::layout::PASSING;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Shader,
    Variant,
    Command,
    Detail,
    Pipeline,
    Pass,
    Kind,
    Queue,
    Frame,
    List,
    Call,
    Stage,
    Owner,
    Site,
}

impl By {
    fn name(self) -> &'static str {
        match self {
            Self::Shader => "shader",
            Self::Variant => "variant",
            Self::Command => "command",
            Self::Detail => "detail",
            Self::Pipeline => "pipeline",
            Self::Pass => "pass",
            Self::Kind => "kind",
            Self::Queue => "queue",
            Self::Frame => "frame",
            Self::List => "list",
            Self::Call => "call",
            Self::Stage => "stage",
            Self::Owner => "owner",
            Self::Site => "site",
        }
    }
}

const STAGES: [(Counted, &str); 3] = [
    (Counted::PixelBusy, "pixel"),
    (Counted::PreRasterBusy, "pre-raster: vertex, mesh, geometry"),
    (Counted::ComputeBusy, "compute"),
];

fn stage_times(found: &[(u64, u64)], took: u64) -> [u64; 3] {
    let count = |what: Counted| found.iter().find(|&&(counted, _)| counted == what as u64).map_or(0, |&(_, count)| count);
    let busy = count(Counted::Busy);
    if busy == 0 {
        return [0; 3];
    }
    STAGES.map(|(what, _)| (u128::from(took) * u128::from(count(what).min(busy)) / u128::from(busy)) as u64)
}

pub struct Gpu<'a> {
    pub frames: Option<(u64, u64)>,
    pub deep: bool,
    pub by: By,
    pub filters: &'a [Filter],
    pub limit: usize,
    pub json: bool,
}

const FIELDS: &str = "shader, pipeline, state, kind, detail, queue, pass, owner, call, site, frame, list, index, ms, sampled";

const PIPELINE_FIELDS: [(&str, Counted); 11] = [
    ("input_vertices", Counted::InputVertices),
    ("input_primitives", Counted::InputPrimitives),
    ("vertex_invocations", Counted::VertexInvocations),
    ("geometry_invocations", Counted::GeometryInvocations),
    ("geometry_primitives", Counted::GeometryPrimitives),
    ("clipper_in", Counted::ClipperInvocations),
    ("clipper_out", Counted::ClippedPrimitives),
    ("fragment_invocations", Counted::PixelInvocations),
    ("tessellation_patches", Counted::HullInvocations),
    ("domain_invocations", Counted::DomainInvocations),
    ("compute_invocations", Counted::ComputeInvocations),
];

fn field(causes: &Causes<'_>, card: &Card, command: &Command, name: &str, sampled: bool) -> Option<String> {
    Some(match name {
        "shader" => key(causes, card, command, By::Shader),
        "owner" => causes.owner(command).short().to_owned(),
        "call" => causes.entry(command).unwrap_or_else(|| "-".to_owned()),
        "site" => causes.site(command).unwrap_or_else(|| "-".to_owned()),
        "pipeline" => card.states.get(&command.state).map_or_else(|| "-".to_owned(), |(pipeline, _)| format!("{pipeline:#x}")),
        "sampled" => sampled.to_string(),
        "detail" => key(causes, card, command, By::Detail),
        "state" => command.state.to_string(),
        "kind" => command.kind.map_or("?", |kind| kind.name()).to_owned(),
        "queue" => card.queues.get(&command.queue).cloned().unwrap_or_else(|| "?".to_owned()),
        "pass" => card.pass_of(command).map_or_else(|| "outside a pass".to_owned(), |(_, pass)| pass_shape(pass)),
        "frame" => command.frame.to_string(),
        "list" => command.list.to_string(),
        "index" => command.index.to_string(),
        "ms" => format!("{}", command.took() as f64 / 1e6),
        _ => return None,
    })
}

fn unnamed(causes: &Causes<'_>, card: &Card, command: &Command) -> String {
    let kind = command.kind.map_or("?", |kind| kind.name());
    if causes.owner(command) == super::cause::Owner::Library {
        return format!("{kind}, by the upscaler's library");
    }
    match card.states.get(&command.state) {
        Some((pipeline, _)) if *pipeline != 0 => format!("{kind}, by a pipeline with no name"),
        Some((_, programs)) if programs.iter().any(|&program| program != 0) => format!("{kind}, by programs with no name"),
        _ => kind.to_owned(),
    }
}

fn ray_name(build: &RayBuild) -> &'static str {
    match (build.top, build.updates, build.rehydrated) {
        (true, 0, _) => "build TLAS",
        (true, _, _) => "update TLAS",
        (false, 0, 0) => "build BLAS",
        (false, 0, n) if n == build.structures => "rehydrate BLAS",
        (false, n, 0) if n == build.structures => "update BLAS",
        _ => "mixed BLAS batch",
    }
}

pub(crate) fn key(causes: &Causes<'_>, card: &Card, command: &Command, by: By) -> String {
    match by {
        By::Shader => match card.ray_build(command) {
            Some(build) => ray_name(build).to_owned(),
            None => card.programs_name(command.state).unwrap_or_else(|| unnamed(causes, card, command)),
        },
        By::Variant => {
            let kind = command.kind.map_or("?", |kind| kind.name());
            if command.state == 0 {
                return kind.to_owned();
            }
            let name = card.programs_name(command.state).unwrap_or_else(|| "unnamed".to_owned());
            format!("{name} · {kind} · state {}", command.state)
        }
        By::Pipeline => match card.states.get(&command.state) {
            Some((pipeline, _)) if *pipeline != 0 => format!("pipeline {pipeline:#x}: {}", card.programs_name(command.state).unwrap_or_else(|| "no name".to_owned())),
            _ => card.programs_name(command.state).unwrap_or_else(|| unnamed(causes, card, command)),
        },
        By::Pass => card.pass_of(command).map_or_else(|| "outside a pass".to_owned(), |(_, pass)| pass_shape(pass)),
        By::Command => format!("frame {} list {} index {}", command.frame, command.list, command.index),
        By::Detail => {
            let kind = command.kind.map_or("?", |kind| kind.name());
            super::cause::detail(command.kind, command.detail).map_or_else(|| kind.to_owned(), |d| format!("{kind} · {d}"))
        }
        By::Kind => command.kind.map_or("?", |kind| kind.name()).to_owned(),
        By::Queue => card.queues.get(&command.queue).cloned().unwrap_or_else(|| "?".to_owned()),
        By::Frame => format!("frame {}", command.frame),
        By::List => format!("list {}", card.lists.get(&command.list).map_or(command.list, |list| list.owner)),
        By::Call => causes.entry(command).map_or_else(|| "under no call of the title's".to_owned(), |entry| format!("the title's {entry}")),
        By::Stage => command.kind.map_or("?", |kind| kind.name()).to_owned(),
        By::Owner => causes.owner(command).name().to_owned(),
        By::Site => causes.site(command).unwrap_or_else(|| "issued from no place of ours the recording knows".to_owned()),
    }
}

pub(crate) struct Groups<'a> {
    card: &'a Card,
    causes: Causes<'a>,
    by: By,
    seen: Quick<(u64, u64), u32>,
    named: HashMap<String, u32>,
    pub labels: Vec<String>,
}

impl<'a> Groups<'a> {
    pub fn new(recording: &'a Recording, by: By) -> Self {
        Self { card: recording.card(), causes: Causes::new(recording), by, seen: Quick::default(), named: HashMap::new(), labels: Vec::new() }
    }

    pub fn of(&mut self, command: &Command) -> u32 {
        if self.by == By::Shader && let Some(build) = self.card.ray_build(command) {
            let name = ray_name(build);
            if let Some(&group) = self.named.get(name) {
                return group;
            }
            return self.intern(name.to_owned());
        }
        let kind = u64::from(command.kind.map_or(255, |kind| kind as u8));
        let raw = match self.by {
            By::Shader | By::Pipeline => (command.state, kind | u64::from(self.causes.owner(command) as u8) << 8),
            By::Pass => (self.card.pass_of(command).map_or(u64::MAX, |(id, _)| id), 0),
            By::Command => (command.list, u64::from(command.index)),
            By::Variant => (command.state, kind),
            By::Detail => (kind, command.detail),
            By::Kind | By::Stage => (kind, 0),
            By::Queue => (command.queue, 0),
            By::Frame => (command.frame, 0),
            By::List => (command.list, 0),
            By::Call => (command.origin >> pengvin_probe::facts::ORIGIN_ENTRY, 0),
            By::Owner => (self.causes.owner(command) as u64, 0),
            By::Site => (command.origin & pengvin_probe::facts::ORIGIN_SITE, 0),
        };
        if let Some(&group) = self.seen.get(&raw) {
            return group;
        }
        let group = self.intern(key(&self.causes, self.card, command, self.by));
        self.seen.insert(raw, group);
        group
    }

    fn intern(&mut self, label: String) -> u32 {
        let next = self.labels.len() as u32;
        let group = *self.named.entry(label.clone()).or_insert(next);
        if group == next {
            self.labels.push(label);
        }
        group
    }
}

#[derive(Default)]
struct RayWork {
    structures: u64,
    updates: u64,
    rehydrated: u64,
    primitives: u64,
    instances: u64,
    scratch: u64,
}

#[derive(Default)]
struct Row {
    variant_state: Option<u64>,
    took: u64,
    count: u64,
    frames: u64,
    worst: (u64, u64),
    open: Option<(u64, u64)>,
    counted: HashMap<u64, u64>,
    pipeline: Option<Box<PipelineSamples>>,
    transfer: Option<Box<Transfers>>,
    stages: [u64; 3],
    ray: RayWork,
}

#[derive(Default)]
pub(super) struct PipelineSamples {
    commands: u64,
    took: u64,
    frames: BTreeSet<u64>,
    counters: BTreeMap<u64, CounterSamples>,
    slowest: Option<Command>,
}

#[derive(Default)]
struct CounterSamples {
    total: u64,
    samples: u64,
    took: u64,
    frames: BTreeSet<u64>,
}

fn pipeline_name(what: u64) -> &'static str {
    if what == PASSING { return "passing samples"; }
    match Counted::from_value(what) {
        Some(Counted::HullInvocations) => "tessellation control patches",
        Some(counter) => counter.name(),
        None => "?",
    }
}

impl PipelineSamples {
    pub(super) fn add(&mut self, command: &Command, counts: &[(u64, u64)]) {
        self.commands += 1;
        self.took += command.took();
        self.frames.insert(command.frame);
        if self.slowest.is_none_or(|old| command.took() > old.took()) {
            self.slowest = Some(*command);
        }
        // A group can contain draws and dispatches. Each Vulkan query measures only its own counters (#337).
        for &(what, count) in counts {
            let counter = self.counters.entry(what).or_default();
            counter.total += count;
            counter.samples += 1;
            counter.took += command.took();
            counter.frames.insert(command.frame);
        }
    }

    pub(super) fn coverage(&self) -> Value {
        let counters = self.counters.iter().map(|(&what, c)| {
            (pipeline_name(what).to_owned(), json!({
                "total": c.total, "samples": c.samples, "frames": c.frames.len(),
                "ms": c.took as f64 / 1e6, "mean": c.total as f64 / c.samples as f64,
            }))
        }).collect::<serde_json::Map<String, Value>>();
        json!({
            "sampled_commands": self.commands, "sampled_frames": self.frames.len(),
            "sampled_ms": self.took as f64 / 1e6, "counters": counters,
        })
    }

    fn json(&self, commands: u64, report: &CommandReport<'_>) -> Value {
        let mut result = self.coverage();
        result["commands"] = json!(commands);
        result["slowest_sample"] = json!(self.slowest.map(|cmd| report.json(&cmd)));
        result
    }
}

#[derive(Default)]
struct Transfers {
    commands: u64,
    samples: u64,
    frames: BTreeSet<u64>,
    bytes: u128,
    took: u64,
}

impl Transfers {
    fn record(row: &mut Row, cmd: &Command) {
        use pengvin_probe::facts::Command::*;
        if !matches!(cmd.kind, Some(CopyBuffer | CopyImage | CopyBufferImage | CopyImageBuffer | Fill | Update)) {
            return;
        }
        let transfers = row.transfer.get_or_insert_default();
        transfers.commands += 1;
        if let Some(bytes) = payload_bytes(cmd.kind, cmd.detail) {
            transfers.samples += 1;
            transfers.frames.insert(cmd.frame);
            transfers.bytes += u128::from(bytes);
            transfers.took += cmd.took();
        }
    }

    fn json(&self) -> Value {
        json!({
            "commands": self.commands, "sampled_commands": self.samples, "sampled_frames": self.frames.len(),
            "sampled_ms": self.took as f64 / 1e6,
            "payload_bytes": u64::try_from(self.bytes).ok().filter(|_| self.samples != 0),
            "payload_gb_s": payload_rate(self.bytes, self.took),
        })
    }

    fn write(&self, out: &mut String) {
        let _ = write!(out, " · size known for {}/{} transfers", self.samples, self.commands);
        if self.samples > 0 {
            let _ = write!(out, " over {} frames · {} payload bytes in {} ms", self.frames.len(), self.bytes, ms(self.took));
            if let Some(rate) = payload_rate(self.bytes, self.took) {
                let _ = write!(out, " ({rate:.2} GB/s)");
            }
        }
    }
}

fn payload_rate(bytes: u128, ns: u64) -> Option<f64> {
    (ns > 0).then(|| bytes as f64 / ns as f64)
}

fn image_extent(detail: u64) -> Option<(u64, u64, u64, u64)> {
    use pengvin_probe::facts::{DETAIL_FORMAT, DETAIL_FORMAT_MASK, DETAIL_HEIGHT, DETAIL_LAYERS, DETAIL_LAYERS_MASK, DETAIL_LEVELS, DETAIL_WIDTH};
    let width = detail & DETAIL_WIDTH;
    let height = (detail >> DETAIL_HEIGHT) & 0xffff;
    let layers = (detail >> DETAIL_LAYERS) & DETAIL_LAYERS_MASK;
    let format = (detail >> DETAIL_FORMAT) & DETAIL_FORMAT_MASK;
    (width != 0 && height != 0 && layers != 0 && detail >> DETAIL_LEVELS <= 1)
        .then_some((width, height, layers, format))
}

fn payload_bytes(kind: Option<pengvin_probe::facts::Command>, detail: u64) -> Option<u64> {
    use pengvin_probe::facts::Command::*;
    match kind? {
        CopyBuffer | Fill | Update => (detail != 0 && detail != u64::MAX).then_some(detail),
        CopyImage | CopyImageBuffer | CopyBufferImage => {
            let (width, height, layers, format) = image_extent(detail)?;
            // detail::copy records the color side of sync_twin. Only Vulkan 1.0 single-texel color
            // formats give unambiguous plane sizes without a block extent or depth/stencil aspect.
            let bytes = match format {
                1 | 9..=15 => 1,
                2..=8 | 16..=22 | 70..=76 => 2,
                23..=36 => 3,
                37..=69 | 77..=83 | 98..=100 | 122..=123 => 4,
                84..=90 => 6,
                91..=97 | 101..=103 | 110..=112 => 8,
                104..=106 => 12,
                107..=109 | 113..=115 => 16,
                116..=118 => 24,
                119..=121 => 32,
                _ => return None,
            };
            Some(width * height * layers * bytes)
        }
        _ => None,
    }
}

fn work(command: &Command, queries: bool) -> BTreeMap<&'static str, u64> {
    use pengvin_probe::facts::Command::*;
    let d = command.detail;
    if d == 0 {
        return BTreeMap::new();
    }
    match command.kind {
        Some(Draw | DrawIndexed) => {
            let item = if command.kind == Some(Draw) { "vertices_per_instance" } else { "indices_per_instance" };
            BTreeMap::from([(item, d & 0xffff_ffff), ("instances", d >> 32)])
        }
        Some(Dispatch) => BTreeMap::from([("workgroups", d)]),
        Some(CopyBuffer | Fill | Update) if d != u64::MAX => BTreeMap::from([("bytes", d)]),
        Some(CopyImage | CopyBufferImage | CopyImageBuffer) if queries => {
            let Some((width, height, layers, format)) = image_extent(d) else { return BTreeMap::new() };
            let mut work = BTreeMap::from([("width", width), ("height", height), ("layers", layers)]);
            if format != 0 { work.insert("vk_format", format); }
            if let Some(bytes) = payload_bytes(command.kind, d) { work.insert("bytes", bytes); }
            work
        }
        _ => BTreeMap::new(),
    }
}

struct CommandReport<'a> {
    causes: &'a Causes<'a>,
    card: &'a Card,
    counted: &'a CardCounts,
    queries: bool,
}

impl CommandReport<'_> {
    fn counts(&self, cmd: &Command) -> Option<BTreeMap<&'static str, u64>> {
        let values = self.counted.get(&(cmd.list, cmd.index))?;
        Some(values.iter().map(|&(what, n)| {
            let name = if self.queries { pipeline_name(what) } else { Counted::from_value(what).map_or("?", |v| v.name()) };
            (name, n)
        }).collect())
    }

    fn executables(&self, state: u64) -> impl Iterator<Item = (&str, &pengvin_probe::facts::Executable)> {
        self.card.states.get(&state).into_iter().flat_map(|(_, handles)| handles).filter_map(|handle| {
            let stats = self.card.executables.get(handle)?;
            let shader = self.card.shaders.get(self.card.programs.get(handle)?)?;
            Some((shader.name.as_str(), stats))
        })
    }

    fn executable_stats(&self, state: u64) -> Vec<Value> {
        self.executables(state).map(|(name, stats)| json!({
            "shader": name, "handle": format!("{:#x}", stats.driver),
            "instructions": stats.instructions, "static_cycles": stats.static_cycles,
            "max_warps_per_sm": stats.max_warps_per_sm, "memory_spills": stats.memory_spills,
            "memory_fills": stats.memory_fills, "register_spills": stats.register_spills,
            "register_fills": stats.register_fills, "code_bytes": stats.code_bytes, "gprs": stats.gprs,
            "scratch_bytes": stats.scratch_bytes, "shared_bytes": stats.shared_bytes,
        })).collect()
    }

    fn json(&self, cmd: &Command) -> Value {
        let shaders = self.card.programs_of(cmd.state).into_iter().filter_map(|id| {
            let shader = self.card.shaders.get(&id)?;
            let hash = (shader.hash != 0).then(|| format!("{:016x}", shader.hash));
            Some(json!({"stage": shader.stage, "name": shader.name, "hash": hash}))
        }).collect::<Vec<_>>();
        let pipeline = self.card.states.get(&cmd.state).and_then(|&(handle, _)| (handle != 0).then(|| format!("{handle:#x}")));
        let work = work(cmd, self.queries);
        let rate = work.get("bytes").filter(|_| self.queries).and_then(|&bytes| payload_rate(u128::from(bytes), cmd.took()));
        json!({
            "frame": cmd.frame, "list": cmd.list, "index": cmd.index, "call": cmd.call,
            "state": cmd.state, "pipeline": pipeline, "shaders": shaders, "isolated": cmd.isolated,
            "kind": cmd.kind.map(|kind| kind.name()), "ms": cmd.took() as f64 / 1e6,
            "began_ns": cmd.began, "ended_ns": cmd.ended, "queue": self.card.queues.get(&cmd.queue),
            "owner": self.causes.owner(cmd).short(), "entry": self.causes.entry(cmd), "site": self.causes.site(cmd),
            "shader": key(self.causes, self.card, cmd, By::Shader),
            "pass": self.card.pass_of(cmd).map(|(_, p)| pass_shape(p)),
            "detail": super::cause::detail(cmd.kind, cmd.detail), "work": work, "counts": self.counts(cmd),
            "payload_gb_s": rate,
            "static_executables": self.executable_stats(cmd.state),
        })
    }

    fn write(&self, out: &mut String, cmd: &Command) {
        let queue = self.card.queues.get(&cmd.queue).map_or("?", String::as_str);
        let kind = cmd.kind.map_or("?", |k| k.name());
        let label = key(self.causes, self.card, cmd, By::Shader);
        let _ = write!(out, "{:>9} ms  {} call {} · {queue} · {kind}", ms(cmd.took()), key(self.causes, self.card, cmd, By::Command), cmd.call);
        if label != kind {
            let _ = write!(out, " · {label}");
        }
        let why = self.causes.why(cmd);
        if !why.is_empty() {
            let _ = write!(out, " · {why}");
        }
        let work = work(cmd, self.queries);
        let image = work.contains_key("width");
        if (image || work.is_empty()) && let Some(detail) = super::cause::detail(cmd.kind, cmd.detail) {
            let _ = write!(out, " · {detail}");
        }
        for (field, n) in work {
            if image && field != "bytes" {
                continue;
            }
            let _ = write!(out, " · {n} {}", field.replace('_', " "));
            if self.queries && field == "bytes" && let Some(rate) = payload_rate(u128::from(n), cmd.took()) {
                let _ = write!(out, " · {rate:.2} GB/s payload");
            }
        }
        for (name, stats) in self.executables(cmd.state) {
            let _ = write!(out, "\n    static {name} · {} instructions · {} GPRs · {} memory spills · {} scratch bytes · max {} warps/SM",
                           stats.instructions, stats.gprs, stats.memory_spills, stats.scratch_bytes, stats.max_warps_per_sm);
        }
        if let Some(counts) = self.counts(cmd) {
            out.push_str("\n   ");
            for (name, count) in counts {
                let _ = write!(out, " · {name} {count}");
            }
        } else {
            out.push_str(" · no counters");
        }
        out.push('\n');
    }
}

const FAMILIES: [&str; 4] = ["graphics", "compute", "copy", "other"];
const FIXED: [&str; 5] = ["pipeline", "state", "kind", "queue", "pass"];

fn counter_schema(recording: &Recording) -> u64 {
    let Some(def) = recording.facts.get("card counts") else { return 0; };
    let Some(super::facts::Kind::Enum(names)) = def.fields.iter().find(|f| f.name == "counted").map(|f| &f.kind) else { return 0; };
    names.iter().zip(Counted::NAMES).enumerate().fold(0, |mask, (at, (name, expected))| {
        mask | (u64::from(name == expected) << at)
    })
}

pub(crate) fn banks(recording: &Recording) -> Quick<u64, u64> {
    let rows = recording.rows_between("banks", 0, u64::MAX);
    let schema = counter_schema(recording);
    let valid = CARD.iter().enumerate().fold(0, |mask, (at, slot)| {
        if schema & (1 << slot.counted as u8) != 0 { mask | (1 << at) } else { mask }
    });
    recording.column("banks", &rows, "list").iter().copied()
        .zip(recording.column("banks", &rows, "mask").iter().map(|mask| mask & valid)).collect()
}

pub(crate) fn measured(mask: u64) -> u64 {
    let mut valid = 0;
    for (slot, def) in CARD.iter().enumerate() {
        if mask & (1 << slot) != 0 { valid |= 1 << def.counted as u8; }
    }
    valid
}

pub(super) fn resubmitted(recording: &Recording, counted: Option<&CardCounts>) -> BTreeSet<u64> {
    // Card::slice dates queries by submission. A sampled recording may execute again on another frame (#337).
    let card = recording.card();
    let mut sampled_frames = BTreeSet::new();
    if recording.query_stamps() {
        let submitted = |list: &u64| Some(card.lists.get(list)?.submitted?.0);
        if let Some(counted) = counted {
            sampled_frames.extend(counted.keys().filter_map(|(list, _)| submitted(list)));
        } else if let Some(def) = recording.facts.get("card counts") {
            // The ordinary report only needs the list IDs. Avoid retaining every counter in a long tour (#337).
            for entry in recording.reader.blocks(crate::schema::FACT_KINDS + def.code) {
                if let Some(rows) = recording.reader.decode(entry) {
                    sampled_frames.extend(rows.numbers("list").iter().filter_map(submitted));
                }
            }
        }
        sampled_frames.retain(|&frame| !recording.is_deep(frame));
    }
    sampled_frames
}

type CardCounts = HashMap<(u64, u32), Vec<(u64, u64)>>;

pub(super) fn command_counts(recording: &Recording, keep: impl Fn(u64, u32) -> bool) -> CardCounts {
    let mut counted = selected_counts(recording, keep);
    if recording.query_stamps() && !counted.is_empty() && let Some(rows) = recording.table_unsorted("passing samples") {
        let get = |name| recording.column("passing samples", &rows, name);
        let (lists, indices, samples) = (get("list"), get("index"), get("samples"));
        for i in 0..rows.len() {
            if let Some(found) = counted.get_mut(&(lists[i], indices[i] as u32)) {
                found.push((PASSING, samples[i]));
            }
        }
    }
    counted
}

fn selected_counts(recording: &Recording, keep: impl Fn(u64, u32) -> bool) -> CardCounts {
    let mut out = CardCounts::new();
    let Some(rows) = recording.table_unsorted("card counts") else {
        return out;
    };
    let get = |name: &str| recording.column("card counts", &rows, name);
    let (lists, indices, counted, counts) = (get("list"), get("index"), get("counted"), get("count"));
    let schema = counter_schema(recording);
    for i in 0..rows.len() {
        if !keep(lists[i], indices[i] as u32) || counted[i] >= 64 || schema & (1 << counted[i]) == 0 { continue; }
        out.entry((lists[i], indices[i] as u32)).or_default().push((counted[i], counts[i]));
    }
    out
}

fn short(count: f64) -> String {
    match count {
        c if c >= 1e6 => format!("{:.1}M", c / 1e6),
        c if c >= 1e3 => format!("{:.0}k", c / 1e3),
        c => format!("{c:.0}"),
    }
}

fn hit(counted: &HashMap<u64, u64>, requests: Counted, misses: Counted) -> Option<f64> {
    let requests = *counted.get(&(requests as u64))?;
    let misses = counted.get(&(misses as u64)).copied().unwrap_or(0);
    (requests > 0).then(|| 1.0 - misses.min(requests) as f64 / requests as f64)
}

fn counted_line(row: &Row, frames: u64, by_stage: bool, count_frames: &impl Fn(u64) -> u64) -> String {
    if let Some(samples) = &row.pipeline {
        let mut line = format!("sampled {}/{} commands in {}/{} frames · {} ms sampled",
            samples.commands, row.count, samples.frames.len(), row.frames, ms(samples.took));
        line.push_str("\n    totals (mean per sample)");
        for (&what, counter) in &samples.counters {
            let _ = write!(line, " · {} {}", pipeline_name(what), counter.total);
            if counter.total > 0 && counter.samples > 1 {
                let mean = counter.total as f64 / counter.samples as f64;
                let _ = write!(line, " ({mean:.2})");
            }
            if counter.samples < samples.commands {
                let _ = write!(line, " over {}", counter.samples);
            }
        }
        return line;
    }
    let mut parts = Vec::new();
    if !by_stage {
        let waves: Vec<String> = STAGES
            .iter()
            .zip(row.stages)
            .filter(|&(_, took)| took * 20 >= row.took && took > 0)
            .map(|((_, name), took)| format!("{} {} ms", name.split(':').next().unwrap_or(name), ms(took / frames)))
            .collect();
        if !waves.is_empty() {
            parts.push(format!("waves in flight {}", waves.join(", ")));
        }
    }
    for (name, requests, misses) in [("l0", Counted::L0Requests, Counted::L0Misses), ("l2", Counted::L2Requests, Counted::L2Misses)] {
        if let Some(hit) = hit(&row.counted, requests, misses) {
            let asked = row.counted.get(&(requests as u64)).copied().unwrap_or(0);
            parts.push(format!("{name} {:.0}% hit of {}", hit * 100.0, short(asked as f64 / count_frames(requests as u64) as f64)));
        }
    }
    let mut work: Vec<(u64, u64)> = row.counted.iter().filter(|&(&what, _)| what < Counted::L0Requests as u64).map(|(&what, &count)| (what, count)).collect();
    work.sort_by_key(|&(what, count)| (std::cmp::Reverse(count), what));
    for &(what, count) in work.iter().take(3) {
        let name = Counted::from_value(what).map_or("?", |counted| counted.name());
        parts.push(format!("{} {}", short(count as f64 / frames as f64), name.trim_end_matches(" invocations").trim_end_matches(" shader")));
    }
    parts.join(" · ")
}

pub fn gpu(recording: &Recording, ask: &Gpu<'_>) -> Result<String, String> {
    let sampled_only = recording.sampled_stamps();
    let ask = &Gpu { deep: ask.deep || sampled_only, ..*ask };
    let card = recording.card();
    let queries = recording.query_stamps();
    let source = if queries { "timestamp queries" } else { "driver stamps" };
    if !card.calibrated && card.stamped_lists > 0 {
        return Err("the card's clock was never read beside ours, so its stamps have no time".to_owned());
    }
    if ask.by == By::Stage && queries {
        return Err("timestamp queries do not measure waves by stage".to_owned());
    }
    if ask.by == By::Stage && !ask.deep {
        return Err("the card counts waves by stage in deep frames only: add --deep".to_owned());
    }
    if card.stamped_lists == 0 {
        let why = if queries {
            "no GPU timestamps returned from the query pool"
        } else if card.lists.is_empty() {
            "no GPU samples: check profiling, calibrated clocks and driver timestamp support"
        } else {
            "command buffers were recorded but no stamp came back from the card"
        };
        return Err(why.to_owned());
    }
    if matches!(ask.by, By::Call | By::Site) && !card.origins {
        return Err("this recording's driver did not say who issued each command: it holds neither the title's call nor the place in our code".to_owned());
    }
    let (first, last) = ask.frames.unwrap_or((0, u64::MAX));
    let causes = Causes::new(recording);
    let mut groups = Groups::new(recording, ask.by);
    if ask.by == By::Stage {
        groups.labels = STAGES.iter().map(|(_, name)| (*name).to_owned()).collect();
    }
    let mut rows: Vec<Row> = Vec::new();
    let mut slowest = BTreeMap::new();
    let mut matched = 0u64;
    let mut sampled = 0u64;
    let mut coverage = HashMap::<u64, BTreeSet<u64>>::new();
    let mut per_frame: HashMap<u64, u64> = HashMap::new();
    let mut frame_open: Option<(u64, u64)> = None;
    let mut queues: Vec<(u64, usize, u64)> = Vec::new();
    let mut total = 0u64;
    let mut by_frame: HashMap<(u32, u64), u64> = HashMap::new();
    let ledgered = ask.by != By::Command && ask.filters.is_empty() && !ask.deep && recording.bare().is_empty() && recording.deep_frames().is_empty();
    let mut stamped: [Vec<(u64, u64)>; 4] = Default::default();
    let mut window = (u64::MAX, 0u64);
    let (from, to) = match ask.frames {
        Some((first, last)) => recording.span(first, last).map(|(from, to)| (from, to.saturating_add(1_000_000_000)))?,
        None => (0, u64::MAX),
    };
    let mut failed = None;
    let counted = if ask.deep { command_counts(recording, |_, _| true) } else { CardCounts::new() };
    let sampled_frames = resubmitted(recording, ask.deep.then_some(&counted));
    let masks = if ask.deep { banks(recording) } else { Quick::default() };
    let mut measured_frames = Quick::<u64, BTreeSet<u64>>::default();
    let mut left_out: BTreeSet<u64> = BTreeSet::new();
    let mut counter_filters = Vec::new();
    let mut other = Vec::new();
    for filter in ask.filters {
        let counter = PIPELINE_FIELDS.iter().find(|(name, _)| *name == filter.field).map(|&(_, what)| what as u64)
            .or_else(|| (filter.field == "passing_samples").then_some(PASSING));
        if let Some(what) = counter {
            if !queries || !ask.deep {
                return Err("pipeline filters require --deep and a recording with pipeline queries".to_owned());
            }
            counter_filters.push((filter, what));
        } else {
            other.push(filter.clone());
        }
    }
    let (fixed, moving): (Vec<Filter>, Vec<Filter>) = other.into_iter().partition(|filter| FIXED.contains(&filter.field.as_str()));
    let by_pass = fixed.iter().any(|filter| filter.field == "pass");
    let mut verdicts: Quick<(u64, u64, u64, u64), bool> = Quick::default();
    card.report_commands(recording, ask.frames, from, to, |command| {
        if failed.is_some() || command.frame < first || command.frame > last {
            return;
        }
        let deep = sampled_only || command.isolated || (queries && (recording.is_deep(command.frame) || sampled_frames.contains(&command.frame)));
        if deep != ask.deep {
            if !ask.deep {
                left_out.insert(command.frame);
            }
            return;
        }
        if !ask.deep && (recording.steady_stamps(command.frame) != Some(true)
            || (!sampled_frames.is_empty() && sampled_frames.range(command.frame.saturating_sub(2)..=command.frame).next().is_some())) {
            return;
        }
        let found = if ask.deep { counted.get(&(command.list, command.index)) } else { None };
        for &(filter, what) in &counter_filters {
            // Missing samples cannot satisfy even a negative or zero-valued comparison (#337).
            let Some((_, count)) = found.and_then(|rows| rows.iter().find(|&&(id, _)| id == what)) else { return };
            if !query::holds(std::slice::from_ref(filter), &|_| Some(count.to_string())).unwrap_or(false) {
                return;
            }
        }
        let mut holds = |filters: &[Filter]| {
            query::holds(filters, &|name| field(&causes, card, command, name, found.is_some())).unwrap_or_else(|why| {
                failed = Some(why);
                false
            })
        };
        if !fixed.is_empty() {
            let pass = if by_pass { card.pass_of(command).map_or(u64::MAX, |(id, _)| id) } else { 0 };
            let asked = (command.state, u64::from(command.kind.map_or(255, |kind| kind as u8)), command.queue, pass);
            let kept = match verdicts.get(&asked) {
                Some(&kept) => kept,
                None => {
                    let kept = holds(&fixed);
                    verdicts.insert(asked, kept);
                    kept
                }
            };
            if !kept {
                return;
            }
        }
        if !moving.is_empty() && !holds(&moving) {
            return;
        }
        let took = command.took();
        total += took;
        window = (window.0.min(command.began), window.1.max(command.ended));
        match &mut frame_open {
            Some((frame, sum)) if *frame == command.frame => *sum += took,
            open => {
                if let Some((frame, sum)) = open.replace((command.frame, took)) {
                    *per_frame.entry(frame).or_default() += sum;
                }
            }
        }
        let queue = match queues.iter().position(|&(id, ..)| id == command.queue) {
            Some(at) => at,
            None => {
                let name = card.queues.get(&command.queue).map_or("?", String::as_str);
                let family = FAMILIES.iter().position(|family| *family == family_of_queue(name)).unwrap_or(3);
                queues.push((command.queue, family, 0));
                queues.len() - 1
            }
        };
        queues[queue].2 += took;
        if ledgered {
            let spans = &mut stamped[queues[queue].1];
            match spans.last_mut() {
                Some(last) if command.began <= last.1 && command.ended >= last.0 => *last = (last.0.min(command.began), last.1.max(command.ended)),
                _ => spans.push((command.began, command.ended)),
            }
        }
        if let Some(mask) = masks.get(&command.list)
            && found.is_some_and(|values| values.iter().any(|&(what, n)| what == Counted::Busy as u64 && n > 0))
        {
            measured_frames.entry(*mask).or_default().insert(command.frame);
        }
        if ask.by == By::Command {
            matched += 1;
            if let Some(values) = found {
                sampled += 1;
                if queries {
                    for &(what, _) in values {
                        coverage.entry(what).or_default().insert(command.frame);
                    }
                }
            }
            // A whole tour can have millions of distinct commands. Retain only the requested rows (#337).
            let rank = (std::cmp::Reverse(took), command.frame, command.list, command.index);
            if slowest.len() < ask.limit || slowest.last_key_value().is_some_and(|(last, _)| rank < *last) {
                slowest.insert(rank, *command);
                if slowest.len() > ask.limit {
                    slowest.pop_last();
                }
            }
            return;
        }
        let stages = found.map_or([0; 3], |found| stage_times(found, took));
        let mut add = |group: u32, took: u64| {
            if rows.len() <= group as usize {
                rows.resize_with(group as usize + 1, Row::default);
            }
            let row = &mut rows[group as usize];
            // A timed variant still has a shader state when Statistics::pool skips the invocation query (#337).
            if ask.by == By::Variant {
                row.variant_state = Some(command.state);
            }
            row.took += took;
            row.count += 1;
            if queries && ask.deep {
                Transfers::record(row, command);
            }
            if ask.by != By::Stage && let Some(build) = card.ray_build(command) {
                row.ray.structures += u64::from(build.structures);
                row.ray.updates += u64::from(build.updates);
                row.ray.rehydrated += u64::from(build.rehydrated);
                row.ray.scratch += build.scratch;
                if build.top {
                    row.ray.instances += build.primitives;
                } else {
                    row.ray.primitives += build.primitives;
                }
            }
            match &mut row.open {
                Some((frame, sum)) if *frame == command.frame => *sum += took,
                open => {
                    if let Some((frame, sum)) = open.replace((command.frame, took)) {
                        *by_frame.entry((group, frame)).or_default() += sum;
                    }
                }
            }
            for (into, stage) in row.stages.iter_mut().zip(stages) {
                *into += stage;
            }
            if let Some(found) = found {
                if queries {
                    row.pipeline.get_or_insert_default().add(command, found);
                } else {
                    for &(what, count) in found {
                        *row.counted.entry(what).or_default() += count;
                    }
                }
            }
        };
        if ask.by == By::Stage {
            for (group, took) in stages.into_iter().enumerate().filter(|&(_, took)| took > 0) {
                add(group as u32, took);
            }
        } else {
            add(groups.of(command), took);
        }
    })?;
    if let Some((frame, sum)) = frame_open {
        *per_frame.entry(frame).or_default() += sum;
    }
    if ask.deep && per_frame.is_empty() {
        return Err(if recording.deep_frames().is_empty() {
            recording.no_deep_frame()
        } else {
            "the deep frames have no stamped commands here".to_owned()
        });
    }
    if let Some(why) = failed {
        return Err(why);
    }
    let frames = per_frame.len().max(1) as u64;
    for (group, row) in rows.iter_mut().enumerate() {
        if let Some((frame, sum)) = row.open.take() {
            *by_frame.entry((group as u32, frame)).or_default() += sum;
        }
    }
    for ((group, frame), took) in by_frame {
        let row = &mut rows[group as usize];
        row.frames += 1;
        if ask.by != By::Frame && (took, std::cmp::Reverse(frame)) > (row.worst.1, std::cmp::Reverse(row.worst.0)) {
            row.worst = (frame, took);
        }
    }
    for pipeline in rows.iter().filter_map(|row| row.pipeline.as_ref()) {
        for (&what, counter) in &pipeline.counters {
            coverage.entry(what).or_default().extend(&counter.frames);
        }
    }
    for (mask, seen) in measured_frames {
        let valid = measured(mask);
        for what in 0..Counted::NAMES.len() {
            if valid & (1 << what) != 0 { coverage.entry(what as u64).or_default().extend(seen.iter().copied()); }
        }
    }
    let count_frames = |what: u64| coverage.get(&what).map_or(frames, |seen| seen.len() as u64).max(1);
    let mut sorted: Vec<(String, Row)> = groups.labels.into_iter().zip(rows).filter(|(_, row)| row.count > 0).collect();
    sorted.sort_by(|a, b| b.1.took.cmp(&a.1.took).then_with(|| a.0.cmp(&b.0)));
    let mut queue_line: Vec<(String, u64)> = Vec::new();
    for &(id, _, took) in &queues {
        let name = card.queues.get(&id).map_or("?", String::as_str);
        match queue_line.iter_mut().find(|(known, _)| known == name) {
            Some((_, sum)) => *sum += took,
            None => queue_line.push((name.to_owned(), took)),
        }
    }
    queue_line.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let unstamped: u64 = card.lists.values().map(|list| u64::from(list.unstamped)).sum();
    let ledger = if ledgered { ledger(recording, window.0, window.1, &stamped) } else { Vec::new() };
    let report = CommandReport { causes: &causes, card, counted: &counted, queries };
    let per = |took: u64| took as f64 / frames as f64 / 1e6;
    if ask.json {
        let ledger_json: Vec<Value> = ledger
            .iter()
            .map(|ledger| {
                json!({
                    "queue": ledger.family,
                    "ran_ms_a_frame": per(ledger.ran),
                    "stamped_ms_a_frame": per(ledger.stamped),
                    "rest": ledger.parts.iter().map(|(what, took)| json!({"what": what, "ms_a_frame": per(*took)})).collect::<Vec<_>>(),
                })
            })
            .collect();
        let mut value = json!({
            "by": ask.by.name(),
            "frames": frames,
            "ms_a_frame": total as f64 / frames as f64 / 1e6,
            "queues": queue_line.iter().map(|(queue, took)| json!({"queue": queue, "ms_a_frame": *took as f64 / frames as f64 / 1e6})).collect::<Vec<_>>(),
            "rows": sorted.iter().take(ask.limit).map(|(label, row)| {
                let mut value = json!({
                    ask.by.name(): label,
                    "ms_a_frame": row.took as f64 / frames as f64 / 1e6,
                    "share": row.took as f64 / total.max(1) as f64,
                    "commands_a_frame": row.count as f64 / frames as f64,
                    "ray_work_a_frame": (row.ray.structures != 0).then(|| json!({
                        "structures": row.ray.structures as f64 / frames as f64,
                        "updates": row.ray.updates as f64 / frames as f64,
                        "rehydrated": row.ray.rehydrated as f64 / frames as f64,
                        "primitives": row.ray.primitives as f64 / frames as f64,
                        "instances": row.ray.instances as f64 / frames as f64,
                        "scratch_bytes_requested": row.ray.scratch as f64 / frames as f64,
                    })),
                    "frames": row.frames,
                    "worst_frame": if row.worst.1 > 0 { json!({"frame": row.worst.0, "ms": row.worst.1 as f64 / 1e6}) } else { Value::Null },
                    "pipeline_statistics": row.pipeline.as_ref().map(|samples| samples.json(row.count, &report)),
                    "transfer": row.transfer.as_ref().map(|transfers| transfers.json()),
                    "counted_a_frame": row.counted.iter().map(|(&what, &count)| (Counted::from_value(what).map_or("?", |counted| counted.name()).to_owned(), json!(count as f64 / count_frames(what) as f64))).collect::<serde_json::Map<String, Value>>(),
                    "waves_ms_a_frame": STAGES.iter().zip(row.stages).filter(|&(_, took)| took > 0).map(|((_, name), took)| ((*name).to_owned(), json!(took as f64 / frames as f64 / 1e6))).collect::<serde_json::Map<String, Value>>(),
                    "l0_hit": hit(&row.counted, Counted::L0Requests, Counted::L0Misses),
                    "l2_hit": hit(&row.counted, Counted::L2Requests, Counted::L2Misses),
                });
                if let Some(state) = row.variant_state {
                    value["state"] = json!(state);
                    value["static_executables"] = Value::Array(report.executable_stats(state));
                }
                value
            }).collect::<Vec<_>>(),
            "deep": ask.deep,
            "counter_frames": coverage.iter().map(|(&what, seen)| {
                let name = if queries { pipeline_name(what) } else { Counted::from_value(what).map_or("?", |counted| counted.name()) };
                (name.to_owned(), json!(seen.len()))
            }).collect::<serde_json::Map<String, Value>>(),
            "deep_frames_left_out": left_out.len(),
            "ledger": ledger_json,
            "unstamped_commands": unstamped,
            "lists_never_run": card.unrun,
            "timing_source": source,
            "single_use_only": queries && !card.lists.values().any(|list| list.owner != 0 && list.stamped > 0),
            "reusable_recordings_skipped": card.reusable,
            "query_lists_pending_at_deadline": card.pending_queries,
            "query_lists_unreadable_at_retirement": card.failed_queries,
        });
        if ask.by == By::Command {
            value["commands"] = json!(matched);
            value["sampled_commands"] = json!(sampled);
            value["rows"] = Value::Array(slowest.values().map(|cmd| report.json(cmd)).collect());
        }
        return Ok(format!("{value}\n"));
    }
    let mut out = String::new();
    let queue_text: Vec<String> = queue_line.iter().map(|(queue, took)| format!("{queue} {}", ms(took / frames))).collect();
    let deep_note = match (ask.deep, queries) {
        (true, false) => ", deep: each command alone on the card",
        (true, true) if coverage.is_empty() => ", deep frames without pipeline samples",
        (true, true) => ", deep frames with pipeline samples, no command isolation",
        _ => "",
    };
    let _ = writeln!(out, "card {} ms a frame over {frames} frames{deep_note} · {source} · {}", ms(total / frames), queue_text.join(" · "));
    if queries {
        let _ = writeln!(out, "Skipped {} reusable recordings. Times include work between measured commands.", card.reusable);
    }
    if ask.by == By::Command {
        let _ = writeln!(out, "Slowest {} of {matched} commands · {sampled} with counters", slowest.len());
        for cmd in slowest.values() {
            report.write(&mut out, cmd);
        }
    } else {
        let _ = writeln!(out, "{:>9} {:>7} {:>10} {:>16}  {}", "ms/frame", "share", "cmds/frame", "worst frame", ask.by.name());
    }
    for (label, row) in sorted.iter().take(ask.limit) {
        let worst = if row.worst.1 > 0 { format!("{} ({})", row.worst.0, ms(row.worst.1)) } else { String::new() };
        let line = counted_line(row, frames, ask.by == By::Stage, &count_frames);
        let mut counted = if line.is_empty() { String::new() } else { format!(" · {line}") };
        if let Some(state) = row.variant_state {
            for (name, stats) in report.executables(state) {
                let _ = write!(counted, "\n    {name} · {} GPRs · {} instructions · {} memory spills · {} scratch bytes",
                               stats.gprs, stats.instructions, stats.memory_spills, stats.scratch_bytes);
            }
        }
        if let Some(transfers) = &row.transfer {
            transfers.write(&mut counted);
        }
        if row.ray.structures != 0 {
            for (n, unit) in [(row.ray.structures, "structures"), (row.ray.primitives, "primitives"), (row.ray.instances, "instances")] {
                if n != 0 {
                    let _ = write!(counted, " · {} {unit}/frame", short(n as f64 / frames as f64));
                }
            }
        }
        let _ = writeln!(
            out,
            "{:>9} {:>7} {:>10.1} {:>16}  {label}{counted}",
            ms(row.took / frames),
            percent(row.took, total),
            row.count as f64 / frames as f64,
            worst
        );
    }
    if sorted.len() > ask.limit {
        let rest: u64 = sorted[ask.limit..].iter().map(|(_, row)| row.took).sum();
        let _ = writeln!(out, "{:>9} {:>7}  {} more: -n shows them", ms(rest / frames), percent(rest, total), sorted.len() - ask.limit);
    }
    if !ledger.is_empty() {
        let _ = writeln!(out, "ledger, ms a frame: what the kernel saw each engine run, and what of it the stamps hold");
        for ledger in &ledger {
            let mut line = format!("  {:<8} {} ran = {} stamped", ledger.family, ms(ledger.ran / frames), ms(ledger.stamped / frames));
            for (what, took) in &ledger.parts {
                line.push_str(&format!(" + {} {what}", ms(took / frames)));
            }
            let _ = writeln!(out, "{line}");
        }
    }
    if ask.by == By::Stage {
        let _ = writeln!(out, "ms a stage's waves were in flight: a draw's pre-raster and pixel waves overlap, so the stages add past the card's time");
    }
    if !left_out.is_empty() {
        let note = if queries { "" } else { ", their commands ran one at a time" };
        let _ = writeln!(out, "{} deep frames left out{note}: --deep reads them alone", left_out.len());
    }
    if unstamped > 0 || card.unrun > 0 {
        let _ = writeln!(out, "not stamped: {unstamped} commands, {} lists closed and never run", card.unrun);
    }
    if card.pending_queries > 0 || card.failed_queries > 0 {
        let _ = writeln!(out, "timestamp lists: {} pending at deadline, {} unreadable at retirement", card.pending_queries, card.failed_queries);
    }
    let _ = writeln!(out, "fields for --where: {FIELDS}");
    if queries && !coverage.is_empty() {
        let _ = writeln!(out, "measured commands only: {}, passing_samples", PIPELINE_FIELDS.map(|(name, _)| name).join(", "));
    }
    Ok(out)
}

fn family_of_queue(queue: &str) -> &'static str {
    match queue.split(' ').next().unwrap_or("") {
        "graphics" => "graphics",
        "compute" => "compute",
        "copy" => "copy",
        _ => "other",
    }
}

fn family(name: &str) -> &'static str {
    match name {
        name if name.starts_with("gfx") => "graphics",
        name if name.starts_with("comp") => "compute",
        name if name.starts_with("sdma") => "copy",
        _ => "other",
    }
}

pub(crate) fn busy(card: &Card, from: u64, to: u64) -> u64 {
    let ran = card.jobs.iter().filter(|job| family(&job.0) == "graphics" && job.3 > from && job.2 < to).map(|job| (job.2.max(from), job.3.min(to))).collect();
    merged(ran).iter().map(|(began, done)| done - began).sum()
}

const IOCTL_CS: u64 = 0x04;
const IOCTL_VA: u64 = 0x08;
const DRM_COMMAND_BASE: u64 = 0x40;

fn origin(family: &str, ioctl: u64) -> &'static str {
    if (ioctl >> 8) & 0xff != u64::from(b'd') {
        return "the kernel's own work for us";
    }
    match ((ioctl & 0xff).wrapping_sub(DRM_COMMAND_BASE), family) {
        (IOCTL_CS, "copy") => "page tables written at a submit",
        (IOCTL_CS, _) => "submits with no stamped list",
        (IOCTL_VA, _) => "page tables written for a bind",
        _ => "the kernel's own work for us",
    }
}

pub struct Ledger {
    pub family: &'static str,
    pub ran: u64,
    pub stamped: u64,
    pub parts: Vec<(&'static str, u64)>,
}

fn ledger(recording: &Recording, from: u64, to: u64, stamped: &[Vec<(u64, u64)>; 4]) -> Vec<Ledger> {
    let card = recording.card();
    if card.jobs.is_empty() || from >= to {
        return Vec::new();
    }
    let mut rings: HashMap<&str, Vec<(u64, u64, u64)>> = HashMap::new();
    for (ring, _, ran, done, ioctl) in &card.jobs {
        if !ring.is_empty() && *done > from && *ran < to && super::blocked::nouveau_ioctl(recording, *ioctl).is_none() {
            rings.entry(ring.as_str()).or_default().push((*ran, *done, *ioctl));
        }
    }
    let mut jobs: HashMap<&'static str, Vec<(u64, u64, u64)>> = HashMap::new();
    for (ring, mut list) in rings {
        list.sort_unstable();
        let mut reach = 0;
        for (ran, done, ioctl) in list {
            let began = ran.max(reach).max(from);
            let done = done.min(to);
            reach = reach.max(done);
            if done > began {
                jobs.entry(family(ring)).or_default().push((began, done, ioctl));
            }
        }
    }
    let mut out = Vec::new();
    for (family, mut list) in jobs {
        list.sort_unstable();
        let busy = merged(list.iter().map(|&(began, done, _)| (began, done)).collect());
        let lists = merged(FAMILIES.iter().position(|known| *known == family).map(|at| stamped[at].clone()).unwrap_or_default());
        let ran: u64 = busy.iter().map(|(began, done)| done - began).sum();
        let mut parts: HashMap<&'static str, u64> = HashMap::new();
        let mut stamped_sum = 0;
        let mut at = 0;
        for &(began, done) in &busy {
            while at < lists.len() && lists[at].1 <= began {
                at += 1;
            }
            let mut cursor = began;
            let mut seen = false;
            let mut index = at;
            while index < lists.len() && lists[index].0 < done {
                let (first, last) = (lists[index].0.max(began), lists[index].1.min(done));
                if first > cursor {
                    *parts.entry(if seen { "between lists" } else { "before a list's first stamp" }).or_default() += first - cursor;
                }
                stamped_sum += last.saturating_sub(first.max(cursor));
                cursor = cursor.max(last);
                seen = true;
                index += 1;
            }
            if done > cursor {
                if seen {
                    *parts.entry("after a list's last stamp").or_default() += done - cursor;
                } else {
                    let job = list.partition_point(|job| job.0 <= began).saturating_sub(1);
                    let mut point = began;
                    let mut next = job;
                    while point < done && next < list.len() {
                        let (start, end, ioctl) = list[next];
                        if start >= done {
                            break;
                        }
                        let (first, last) = (start.max(point), end.min(done));
                        if last > first {
                            *parts.entry(origin(family, ioctl)).or_default() += last - first;
                            point = last;
                        }
                        next += 1;
                    }
                    if done > point {
                        *parts.entry("the kernel's own work for us").or_default() += done - point;
                    }
                }
            }
        }
        let mut parts: Vec<(&'static str, u64)> = parts.into_iter().filter(|(_, took)| *took > 0).collect();
        parts.sort_by_key(|(_, took)| std::cmp::Reverse(*took));
        out.push(Ledger { family, ran, stamped: stamped_sum, parts });
    }
    out.sort_by_key(|ledger| std::cmp::Reverse(ledger.ran));
    out
}
