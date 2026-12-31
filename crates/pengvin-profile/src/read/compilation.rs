use std::collections::BTreeMap;
use std::fmt::Write;

use pengvin_probe::facts::Cache;
use serde_json::{Value, json};

use super::{FrameTime, Recording, facts::Rows, picture, text::ms};

const CALLS: &str = "pipeline creations";
const NOTE: &str = "Creation time is wall time inside Vulkan, including binary loads. Concurrent calls overlap. Cache misses are dated when the title reports the stage. Neither proves a frame waited.";

fn fields<'a, const N: usize>(
    r: &Recording,
    table: &str,
    rows: &'a Rows,
    names: [&str; N],
) -> Result<[&'a [u64]; N], String> {
    let columns = names.map(|s| r.column(table, rows, s));
    if columns.iter().any(|c| c.len() != rows.len()) {
        return Err(format!("incomplete {table} fields"));
    }
    Ok(columns)
}

pub(super) struct Call {
    pub(super) began: u64,
    pub(super) ended: u64,
    pub(super) stream: u32,
    pub(super) operation: &'static str,
    driver: u64,
    count: u64,
    result: i32,
    stage: u64,
    bytes: u64,
    flags: u64,
    cache: u64,
}

impl Call {
    fn detail(&self, r: &Recording, overlap: u64, stream: Option<u32>) -> Value {
        json!({
            "operation": self.operation, "stream":self.stream, "thread":r.named(self.stream),
            "began_ns":self.began, "ended_ns":self.ended, "elapsed_ns": self.ended-self.began,
            "overlap_ns":overlap, "count":self.count, "result": self.result,
            "driver": (self.driver!=0).then(||format!("{:#x}",self.driver)),
            "stage": (self.stage!=0).then_some(self.stage), "input_bytes": (self.bytes!=0).then_some(self.bytes),
            "flags": (self.count==1).then_some(self.flags),
            "pipeline_cache":(self.cache!=0).then(||format!("{:#x}",self.cache)),
            "first_frame":r.frame_at(self.began).map(|i| r.frames[i].frame),
            "frame_thread":stream.map(|id| id == self.stream)
        })
    }
}

pub(super) fn calls(r: &Recording) -> Result<Vec<Call>, String> {
    // Creation facts arrive after the call. A call ending beyond the selection can cover several of its frames (#337).
    let rows = r.table_unsorted(CALLS).unwrap_or_default();
    let [
        began,
        ended,
        op,
        count,
        result,
        driver,
        flags,
        cache,
        stage,
        code,
        bytes,
    ] = fields(
        r,
        CALLS,
        &rows,
        [
            "began",
            "ended",
            "operation",
            "count",
            "result",
            "driver",
            "flags",
            "cache",
            "stage",
            "code_type",
            "bytes",
        ],
    )?;
    let mut calls = Vec::with_capacity(rows.len());
    for i in 0..rows.len() {
        if ended[i] < began[i] {
            return Err("reversed pipeline creation interval".to_string());
        }
        let operation = match (op[i], code[i]) {
            (1, 0) => "shader binary",
            (1, 1) => "shader SPIR-V",
            (1, _) => "shader objects",
            (2, _) => "compute pipeline",
            (3, _) => "graphics pipeline",
            _ => "unknown",
        };
        calls.push(Call {
            began: began[i],
            ended: ended[i],
            stream: rows.stream[i],
            operation,
            driver: driver[i],
            count: count[i],
            result: result[i] as i32,
            stage: stage[i],
            bytes: bytes[i],
            flags: flags[i],
            cache: cache[i],
        });
    }
    calls.sort_unstable_by_key(|c| (c.began, c.ended, c.stream));
    Ok(calls)
}

#[derive(Default)]
struct Union {
    reach: u64,
    took: u64,
}

impl Union {
    fn add(&mut self, from: u64, to: u64) {
        self.took += to.saturating_sub(self.reach.max(from));
        self.reach = self.reach.max(to);
    }
}

#[derive(Default)]
struct Totals<'a> {
    all: Union,
    binary: Union,
    frame_thread: Union,
    n: usize,
    slowest: Option<(&'a Call, u64)>,
}

impl<'a> Totals<'a> {
    fn add(&mut self, c: &'a Call, start: u64, end: u64, frame_thread: Option<u32>) {
        self.n += 1;
        self.all.add(start, end);
        if c.operation == "shader binary" {
            self.binary.add(start, end)
        }
        if frame_thread == Some(c.stream) {
            self.frame_thread.add(start, end)
        }
        if self.slowest.is_none_or(|(_, t)| end - start > t) {
            self.slowest = Some((c, end - start));
        }
    }
    fn json(&self, r: &Recording, misses: usize, stream: Option<u32>) -> Value {
        let captured = r.facts.contains_key(CALLS);
        json!({"compile_ns":captured.then_some(self.all.took), "calls":captured.then_some(self.n),
        "binary_load_ns":captured.then_some(self.binary.took),
        "frame_thread_ns":(captured && stream.is_some()).then_some(self.frame_thread.took),
        "misses":r.facts.contains_key("compiles").then_some(misses),
        "slowest":self.slowest.map(|(call,took)|call.detail(r,took,stream))})
    }
}

pub(crate) fn evidence(r: &Recording, frames: &[FrameTime]) -> Result<Vec<Value>, String> {
    let calls = calls(r)?;
    let stream = r.frame_stream();
    let mut totals: Vec<_> = frames.iter().map(|_| Totals::default()).collect();
    let mut order: Vec<usize> = (0..frames.len()).collect();
    order.sort_unstable_by_key(|&i| frames[i].at);
    for c in &calls {
        let first =
            order.partition_point(|&i| frames[i].at.saturating_add(frames[i].took) <= c.began);
        for &i in &order[first..] {
            let frame = frames[i];
            if frame.at >= c.ended {
                break;
            }
            let start = frame.at.max(c.began);
            let end = frame.at.saturating_add(frame.took).min(c.ended);
            if start < end {
                totals[i].add(c, start, end, stream);
            }
        }
    }
    let rows = r.table("compiles", 0, u64::MAX).unwrap_or_default();
    let [cache] = fields(r, "compiles", &rows, ["cache"])?;
    let misses: Vec<_> = rows
        .t
        .iter()
        .zip(cache)
        .filter_map(|(&t, &k)| (k == Cache::Miss as u64).then_some(t))
        .collect();
    Ok(frames
        .iter()
        .zip(totals)
        .map(|(f, t)| {
            let at = |time| misses.partition_point(|&m| m < time);
            t.json(r, at(f.at.saturating_add(f.took)) - at(f.at), stream)
        })
        .collect())
}

pub fn report(r: &Recording, ask: &picture::Ask<'_>) -> Result<String, String> {
    let span = picture::chosen(r, ask.frames, ask.at)?;
    let (from, to) = (span.from, span.to);
    let stream = r.frame_stream();
    let calls = calls(r)?;
    let mut total = Totals::default();
    let mut groups = BTreeMap::<_, Totals>::new();
    let mut selected = Vec::new();
    for c in &calls {
        let (a, b) = (from.max(c.began), to.min(c.ended));
        if a >= b {
            continue;
        }
        total.add(c, a, b, stream);
        groups.entry(c.operation).or_default().add(c, a, b, stream);
        selected.push((c, b - a));
    }
    selected.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
    let rows = r
        .table("compiles", from, to.saturating_sub(1))
        .unwrap_or_default();
    let [cache, took, shader] = fields(r, "compiles", &rows, ["cache", "took", "shader"])?;
    let mut caches = BTreeMap::new();
    let mut misses = Vec::new();
    for (i, &id) in cache.iter().enumerate() {
        let Some(k) = Cache::from_value(id) else {
            continue;
        };
        *caches.entry(k.name()).or_insert(0usize) += 1;
        if k == Cache::Miss {
            misses.push(i);
        }
    }
    misses.sort_by_key(|&i| std::cmp::Reverse(took[i]));
    let mut out = String::new();
    let _ = writeln!(out, "{} · {NOTE}", span.name);
    if !r.facts.contains_key(CALLS) {
        out.push_str("Driver creation intervals unavailable in this recording.\n");
    } else {
        let _ = writeln!(
            out,
            "{} driver calls · {} ms covered",
            total.n,
            ms(total.all.took)
        );
    }
    let mut operations = Vec::new();
    for (op, t) in groups {
        let _ = writeln!(
            out,
            "  {op} · {} calls · {} ms covered",
            t.n,
            ms(t.all.took)
        );
        operations.push(json!({"operation":op,"calls":t.n,"covered_ns":t.all.took}));
    }
    let mut hot = Vec::new();
    for (c, t) in selected.into_iter().take(ask.limit) {
        let _ = writeln!(
            out,
            "  {} ms · {} · {} · handle {:#x} · result {}",
            ms(t),
            c.operation,
            r.named(c.stream),
            c.driver,
            c.result
        );
        hot.push(c.detail(r, t, stream));
    }
    for (kind, n) in &caches {
        let _ = writeln!(out, "  {n} stages {kind}");
    }
    let mut slow_misses = Vec::new();
    for &i in misses.iter().take(ask.limit) {
        let name = r
            .card()
            .shaders
            .get(&shader[i])
            .map(|s| s.name.clone())
            .unwrap_or_else(|| format!("{:#x}", shader[i]));
        let frame = r.frame_at(rows.t[i]).map(|at| r.frames[at].frame);
        let _ = writeln!(
            out,
            "  {} ms · stage miss · {name} · {}",
            ms(took[i]),
            r.named(rows.stream[i])
        );
        slow_misses.push(json!({"shader":shader[i],"name":name,"reported_frame":frame,"stage_ns":took[i],"stream":rows.stream[i],"thread":r.named(rows.stream[i])}));
    }
    if ask.json {
        let mut v = total.json(r, misses.len(), stream);
        v["note"] = json!(NOTE);
        v["operations"] = json!(operations);
        v["stage_cache"] = json!(caches);
        v["slowest_misses"] = json!(slow_misses);
        v["rows"] = json!(hot);
        Ok(format!("{v}\n"))
    } else {
        Ok(out)
    }
}
