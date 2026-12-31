use std::collections::BTreeMap;
use std::fmt::Write;

use super::{
    FrameTime, Recording, blocked, compilation, context, critical, path, picture, residency,
    stretch,
};
use serde_json::{Value, json};

const NOTES: &str = "Path components partition frame time. VM binds, allocation, direct reclaim and shader creation can overlap those components and one another. Positive deltas are investigative leads, not proof of causation.";
const METRICS: &[(&str, &str)] = &[
    ("running_ns", "CPU execution"),
    ("scheduling_ns", "CPU scheduling"),
    ("lock_ns", "terminal lock wait"),
    ("blocked_ns", "other blocking"),
    ("gpu_wait_ns", "GPU wait"),
    ("unknown_ns", "unresolved path"),
    ("lock_dependency_ns", "inclusive lock dependency"),
    ("compile_ns", "shader or pipeline creation"),
    ("frame_thread_ns", "creation on frame thread"),
    ("binary_load_ns", "shader binary loads"),
    ("allocation_ns", "allocation thread time"),
    ("reclaim_ns", "reclaim thread time"),
    ("vm_bind_ns", "long VM binds"),
    ("misses", "shader cache misses"),
    ("allocation_failures", "allocation failures"),
    ("in_bytes", "migrated in"),
    ("out_bytes", "migrated out"),
    ("upload_bytes", "uploads"),
    ("allocated_bytes", "allocated"),
    ("vram_used_bytes", "VRAM in use"),
    ("evicted_bytes", "nonresident preferred VRAM"),
];

pub(super) const MODES: [&str; 6] = ["bare", "stamped", "deep", "deep+1", "deep+2", "settling"];

pub(super) fn mode(r: &Recording, f: u64) -> &'static str {
    if r.is_deep(f) {
        return "deep";
    }
    if f > 0 && r.is_deep(f - 1) {
        return "deep+1";
    }
    if f > 1 && r.is_deep(f - 2) {
        return "deep+2";
    }
    match r.steady_stamps(f) {
        Some(true) => "stamped",
        Some(false) => "bare",
        None => "settling",
    }
}

pub(super) fn pacing(mut times: Vec<u64>) -> Value {
    if times.is_empty() {
        return Value::Null;
    }
    times.sort_unstable();
    let n = times.len();
    let mean = |xs: &[u64]| xs.iter().map(|&x| x as f64).sum::<f64>() / xs.len() as f64 / 1e6;
    let tail = mean(&times[n - n.div_ceil(100)..]);
    json!({"frames":n,"mean_ms":mean(&times),"p99_ms":times[(n*99).div_ceil(100)-1] as f64/1e6,
        "low1_fps":(tail>0.0).then(||1000.0/tail),"above_25_ms":times.iter().filter(|&&t|t>25_000_000).count()})
}

struct Frame {
    time: FrameTime,
    mode: &'static str,
    segment: usize,
    cpu: Value,
    compilation: Value,
    memory: Value,
    bind: Option<u64>,
}

impl Frame {
    fn metric(&self, key: &str) -> Option<f64> {
        if key == "vm_bind_ns" {
            return self.bind.map(|v| v as f64);
        }
        self.cpu
            .get(key)
            .or_else(|| self.compilation.get(key))
            .or_else(|| self.memory.get(key))?
            .as_f64()
    }
    fn hint(&self) -> &str {
        self.cpu["blocking_reason"]
            .as_str()
            .or_else(|| self.cpu["hot_function"].as_str())
            .unwrap_or("no path sample")
    }
}

fn binds(r: &Recording, frames: &[FrameTime]) -> Result<Vec<Option<u64>>, String> {
    let mut spans = vec![Vec::new(); frames.len()];
    let Some(last) = frames.last() else {
        return Ok(Vec::new());
    };
    let rows = r.rows_between("syscalls", 0, last.at.saturating_add(last.took));
    if rows.is_empty() {
        return Ok(vec![None; frames.len()]);
    }
    let [number, ioctl, took] =
        ["number", "ioctl", "took"].map(|field| r.column("syscalls", &rows, field));
    if [number, ioctl, took].iter().any(|c| c.len() != rows.len()) {
        return Ok(vec![None; frames.len()]);
    }
    for i in 0..rows.len() {
        if number[i] != 16 || blocked::nouveau_ioctl(r, ioctl[i]) != Some("NOUVEAU_VM_BIND") {
            continue;
        }
        let (lo, hi) = (rows.t[i], rows.t[i].saturating_add(took[i]));
        let first = frames.partition_point(|f| f.at + f.took <= lo);
        for (f, v) in frames[first..]
            .iter()
            .zip(&mut spans[first..])
            .take_while(|(f, _)| f.at < hi)
        {
            v.push((lo.max(f.at), hi.min(f.at + f.took)));
        }
    }
    Ok(spans
        .into_iter()
        .map(|v| Some(path::merged(v).iter().map(|(a, b)| b - a).sum()))
        .collect())
}

fn collect(
    r: &Recording,
    from: u64,
    to: u64,
    pieces: &[stretch::Stretch],
) -> Result<Vec<Frame>, String> {
    let frames = r.frames_in(from, to);
    if frames.is_empty() {
        return Err("no recorded frames in selection".into());
    }
    let cpu = critical::evidence(r, frames)?;
    let shaders = compilation::evidence(r, frames)?;
    let memory = residency::evidence(r, frames)?;
    let bindings = binds(r, frames)?;
    Ok(frames
        .iter()
        .zip(cpu)
        .zip(shaders)
        .zip(memory)
        .zip(bindings)
        .map(|((((&time, cpu), compilation), memory), bind)| {
            let segment = pieces
                .partition_point(|s| s.from <= time.at)
                .checked_sub(1)
                .filter(|&i| time.at < pieces[i].to)
                .unwrap_or(usize::MAX);
            Frame {
                time,
                mode: mode(r, time.frame),
                segment,
                cpu,
                compilation,
                memory,
                bind,
            }
        })
        .collect())
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_unstable_by(f64::total_cmp);
    (v[(v.len() - 1) / 2] + v[v.len() / 2]) * 0.5
}

fn changes(reference: &[&Frame], focus: &[&Frame], typical: bool) -> Vec<Value> {
    let mut out = Vec::new();
    for &(key, name) in METRICS {
        let measure = |group: &[&Frame]| {
            let values: Vec<_> = group.iter().filter_map(|f| f.metric(key)).collect();
            let n = values.len();
            if n == 0 {
                return None;
            }
            let amount = if typical {
                median(values)
            } else {
                values.iter().sum::<f64>() / n as f64
            };
            Some((amount, n))
        };
        let (Some((a, na)), Some((b, nb))) = (measure(reference), measure(focus)) else {
            continue;
        };
        if a == b {
            continue;
        }
        let (order, unit, scale) = if key.ends_with("_ns") {
            (0, "ms", 1e6)
        } else if key.ends_with("_bytes") {
            (1, "MiB", 1048576.0)
        } else {
            (2, "count", 1.0)
        };
        let delta = (b - a) / scale;
        out.push((order,delta,json!({"metric":key,"name":name,"unit":unit,"before":a/scale,"after":b/scale,"delta":delta,
            "before_samples":na,"after_samples":nb})));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.total_cmp(&a.1)));
    out.into_iter().map(|(_, _, v)| v).collect()
}

fn leads(out: &mut String, rows: &[Value]) {
    for row in rows
        .iter()
        .filter(|row| row["delta"].as_f64().unwrap_or_default() > 0.0)
        .take(4)
    {
        let _ = writeln!(
            out,
            "    {} {:+.3} {}",
            row["name"].as_str().unwrap(),
            row["delta"].as_f64().unwrap(),
            row["unit"].as_str().unwrap()
        );
    }
}

pub fn hitches(r: &Recording, ask: &picture::Ask<'_>, budget_ms: f64) -> Result<String, String> {
    if !budget_ms.is_finite() || budget_ms <= 0.0 {
        return Err("the frame budget must be positive and finite".into());
    }
    let span = picture::chosen(r, ask.frames, ask.at)?;
    let pieces = stretch::stretches(r);
    let lo = r
        .frames
        .partition_point(|f| f.at < span.from)
        .saturating_sub(60);
    let hi = (r.frames.partition_point(|f| f.at < span.to) + 60).min(r.frames.len());
    if hi <= lo {
        return Err("no frames in selection".into());
    }
    let last = r.frames[hi - 1];
    let all = collect(r, r.frames[lo].at, last.at + last.took, &pieces)?;
    let within = |f: &Frame| (span.first..=span.last).contains(&f.time.frame);
    let mut ranked = Vec::new();
    let mut unmatched = 0;
    for (i, f) in all.iter().enumerate() {
        if !within(f) || f.time.took as f64 <= budget_ms * 1e6 {
            continue;
        }
        let mut nearby: Vec<_> = all[i.saturating_sub(60)..(i + 61).min(all.len())]
            .iter()
            .filter(|g| {
                f.time.frame != g.time.frame
                    && f.segment != usize::MAX
                    && g.segment == f.segment
                    && g.mode == f.mode
                    && f.time.frame.abs_diff(g.time.frame) <= 60
            })
            .collect();
        nearby.sort_by_key(|g| f.time.frame.abs_diff(g.time.frame));
        nearby.truncate(12);
        let normal: Vec<_> = nearby
            .iter()
            .copied()
            .filter(|g| g.time.took as f64 <= budget_ms * 1e6)
            .collect();
        let kind = if normal.len() >= 3 {
            nearby = normal;
            "within budget"
        } else {
            "local median"
        };
        let excess = if nearby.len() < 3 {
            unmatched += 1;
            None
        } else {
            Some(
                (f.time.took as f64 - median(nearby.iter().map(|g| g.time.took as f64).collect()))
                    / 1e6,
            )
        };
        ranked.push((f, nearby, kind, excess));
    }
    ranked.sort_by(|a, b| {
        b.3.unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&a.3.unwrap_or(f64::NEG_INFINITY))
            .then_with(|| b.0.time.took.cmp(&a.0.time.took))
    });
    let notes = "Up to 12 nearest peers within 60 frames of the same stretch and profiling mode, excluding the target. Prefer at least three within budget, otherwise use their local median. Positive excess ranks first.";
    let mut out = format!(
        "{} · {} over {budget_ms} ms · {unmatched} without enough peers\n{notes}\n{NOTES}\n",
        span.name,
        ranked.len()
    );
    let mut rows = Vec::new();
    let quality = super::integrity::report(r, &mut out);
    let notices = super::integrity::Notices::load(r, span.from, span.to);
    for (f, peers, kind, extra) in ranked.iter().take(ask.limit) {
        let reported = notices.during(f.time);
        let time = f.time.took as f64 / 1e6;
        let delta = if extra.is_some() {
            changes(peers, &[*f], true)
        } else {
            vec![]
        };
        let name = pieces
            .get(f.segment)
            .map(|s| s.name.as_str())
            .unwrap_or("between checkpoints");
        let _ = writeln!(
            out,
            "  frame {} · {name} · {} · {time:.3} ms · {} · {}",
            f.time.frame,
            f.mode,
            extra.map_or("no local reference".into(), |x| format!(
                "{x:+.3} ms vs {kind}"
            )),
            f.hint()
        );
        if reported != [0; 3] {
            let [samples, switches, events] = reported;
            let _ = writeln!(
                out,
                "    Loss reported · {samples} perf records · {switches} scheduling records · {events} probe events"
            );
        }
        if let Some(worker) = f.cpu["top_worker"].as_str() {
            let _ = writeln!(
                out,
                "    worker {worker} · hottest sample {}",
                f.cpu["hot_function"].as_str().unwrap_or("unavailable")
            );
        }
        if let Some(call) = f.compilation["slowest"]["operation"].as_str() {
            let _ = writeln!(
                out,
                "    {call} · {:.3} ms in frame · {}",
                f.compilation["slowest"]["overlap_ns"]
                    .as_f64()
                    .unwrap_or_default()
                    / 1e6,
                f.compilation["slowest"]["thread"]
                    .as_str()
                    .unwrap_or("unknown thread")
            );
        }
        leads(&mut out, &delta);
        rows.push(json!({"loss_reported":super::integrity::loss(reported),"frame":f.time.frame,"stretch":name,"mode":f.mode,"ms":time,"excess_ms":extra,
            "baseline_ms":extra.map(|v|time-v),"baseline":extra.map(|_|kind),"peers":peers.iter().map(|g|g.time.frame).collect::<Vec<_>>(),
            "changes":delta,"cpu":f.cpu,"compilation":f.compilation,"residency":f.memory,"vm_bind_ns":f.bind}));
    }
    if !ask.json {
        return Ok(out);
    }
    Ok(format!(
        "{}\n",
        json!({"frames":[span.first,span.last],"budget_ms":budget_ms,"over_budget":ranked.len(),"unmatched":unmatched,
        "integrity":quality,"method":notes,"notes":NOTES,"rows":rows})
    ))
}

fn compared(r: &Recording, at: Option<&str>) -> Result<BTreeMap<String, Vec<Frame>>, String> {
    let pieces = stretch::stretches(r);
    let route = pieces
        .iter()
        .any(|s| matches!(s.kind, stretch::Kind::Going | stretch::Kind::At));
    let span = picture::chosen(r, None, at.or(route.then_some("route")))?;
    let frames = collect(r, span.from, span.to, &pieces)?;
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for frame in frames {
        if let Some(piece) = pieces.get(frame.segment) {
            groups.entry(piece.name.clone()).or_default().push(frame);
        }
    }
    Ok(groups)
}

fn difference(a: &Value, b: &Value, key: &str) -> Option<f64> {
    Some(b[key].as_f64()? - a[key].as_f64()?)
}

pub fn regressions(
    before: &Recording,
    after: &Recording,
    at: Option<&str>,
    limit: usize,
    as_json: bool,
) -> Result<String, String> {
    if [before, after]
        .iter()
        .any(|r| !r.whole() || r.invalid_frames != 0)
    {
        return Err("cannot compare frame pacing across unfinished recordings or discontinuous frame markers".into());
    }
    let a = compared(before, at)?;
    let b = compared(after, at)?;
    let skipped: Vec<_> = a
        .keys()
        .filter(|k| !b.contains_key(*k))
        .chain(b.keys().filter(|k| !a.contains_key(*k)))
        .collect();
    let contexts = [before, after].map(context::context);
    let differs = context::differing(&contexts);
    let settings: Vec<_> = differs
        .iter()
        .filter(|(k, _)| !k.starts_with("paths.") && k != "commit")
        .map(|(key, v)| json!({"key":key,"before":v[0],"after":v[1]}))
        .collect();
    let mut ranked = Vec::new();
    let mut means = [vec![], vec![]];
    let summarize = |group: &[Frame]| pacing(group.iter().map(|f| f.time.took).collect());
    for (name, old) in &a {
        let Some(new) = b.get(name) else { continue };
        let (x, y) = (summarize(old), summarize(new));
        for (i, group) in [old, new].into_iter().enumerate() {
            means[i].extend(group.iter().map(|f| f.time.took));
        }
        let mut modes = Vec::new();
        for label in MODES {
            let get = |v: &Vec<Frame>| {
                pacing(
                    v.iter()
                        .filter(|f| f.mode == label)
                        .map(|f| f.time.took)
                        .collect(),
                )
            };
            let (left, right) = (get(old), get(new));
            if !left.is_null() || !right.is_null() {
                modes.push(json!({"mode":label,"before":left,"after":right,"mean_delta_ms":difference(&left,&right,"mean_ms")}));
            }
        }
        let delta = changes(
            &old.iter().collect::<Vec<_>>(),
            &new.iter().collect::<Vec<_>>(),
            false,
        );
        let mean = difference(&x, &y, "mean_ms").unwrap();
        let p99 = difference(&x, &y, "p99_ms").unwrap();
        let low = difference(&x, &y, "low1_fps");
        ranked.push((name, mean, p99, low, x, y, modes, delta));
    }
    if ranked.is_empty() {
        return Err("no matching route stretches in these recordings".into());
    }
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| b.2.total_cmp(&a.2)));
    let notes = "Ranked by change in average frame time. Includes all frames within each matched checkpoint. Metrics average available samples. P99 uses nearest rank. 1% low is 1000 divided by mean ms of the slowest rounded-up 1%. A single comparison cannot establish a regression.";
    let mut out = format!(
        "{} matched stretches · {} unmatched · {} context differences\n{notes}\n{NOTES}\n",
        ranked.len(),
        skipped.len(),
        settings.len()
    );
    let quality = [before, after].map(|r| super::integrity::report(r, &mut out));
    for item in &settings {
        let _ = writeln!(
            out,
            "  {} · {} → {}",
            item["key"], item["before"], item["after"]
        );
    }
    let mut rows = Vec::new();
    for (name, mean, p99, low, x, y, modes, delta) in ranked.iter().take(limit) {
        let _ = writeln!(
            out,
            "  {name} · average {mean:+.3} ms · P99 {p99:+.3} ms · 1% low {} FPS",
            low.map_or("?".into(), |v| format!("{v:+.2}"))
        );
        leads(&mut out, delta);
        rows.push(
            json!({"stretch":name,"before":x,"after":y,"mean_delta_ms":mean,"p99_delta_ms":p99,
            "low1_delta_fps":low,"modes":modes,"changes":delta}),
        );
    }
    if !as_json {
        return Ok(out);
    }
    let [base, candidate] = means.map(pacing);
    Ok(format!(
        "{}\n",
        json!({"integrity":quality,"before":base,"after":candidate,"matched":ranked.len(),"unmatched":skipped,
        "commits":contexts.iter().map(|ctx|ctx.get("commit")).collect::<Vec<_>>(),
        "differences":settings,"rows":rows,"method":notes,"notes":NOTES})
    ))
}
