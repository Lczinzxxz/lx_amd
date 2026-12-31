use std::cmp::Reverse;
use std::fmt::Write;

use pengvin_probe::facts::{Cause, MemoryOp, Owner, Place};
use serde_json::{Value, json};

use super::{
    FrameTime, Recording, picture,
    text::{ms, size},
};

const NOTE: &str = "Device usage covers all clients. Deltas compare observations. Allocation bytes count successful Vulkan requests across all memory types at return. Uploads are staged bytes. Direct reclaim sums overlapping thread time. Bound ranges can repeat across binding types. Overlap with a slow frame does not establish a cause.";
const MOVES: &str = "Migration tracking uses amdgpu_bo_move on title threads only. No Nouveau migration trace is available.";

#[derive(Default, Clone)]
struct Frame {
    incoming: u64,
    outgoing: u64,
    upload: u64,
    reclaim: u64,
    allocated: u64,
    attempts: u64,
    failed: u64,
    allocation_ns: u64,
    bound: Option<[u64; 4]>,
    budget: Option<usize>,
    peak: Option<u64>,
    process: Option<u64>,
}

fn read<const N: usize>(
    r: &Recording,
    name: &str,
    fields: [&str; N],
    mut event: impl FnMut(u64, u32, [u64; N]),
) -> Result<bool, String> {
    let Some(rows) = r.table_unsorted(name).filter(|v| !v.is_empty()) else {
        return Ok(false);
    };
    let columns = fields.map(|field| r.column(name, &rows, field));
    if columns.iter().any(|c| c.len() != rows.len()) {
        return Err(format!("incomplete {name} fields"));
    }
    for i in 0..rows.len() {
        event(rows.t[i], rows.stream[i], columns.map(|c| c[i]));
    }
    Ok(true)
}

pub(crate) fn evidence(r: &Recording, frames: &[FrameTime]) -> Result<Vec<Value>, String> {
    if frames.is_empty() {
        return Ok(Vec::new());
    }
    let mut data = vec![Frame::default(); frames.len()];
    let end = |f: &FrameTime| f.at.saturating_add(f.took);
    let at = |t: u64| {
        frames
            .partition_point(|f| f.at <= t)
            .checked_sub(1)
            .filter(|&i| t < end(&frames[i]))
    };
    let overlap = |start: u64, stop: u64, apply: &mut dyn FnMut(usize, u64)| {
        let first = frames.partition_point(|f| end(f) <= start);
        for (i, f) in frames
            .iter()
            .enumerate()
            .skip(first)
            .take_while(|(_, f)| f.at < stop)
        {
            apply(i, stop.min(end(f)).saturating_sub(start.max(f.at)));
        }
    };
    let kernel = r
        .summary
        .get("kernel")
        .map(String::as_str)
        .unwrap_or_default();
    let attached = |name: &str| {
        kernel
            .split_whitespace()
            .filter_map(|s| s.strip_prefix("attached="))
            .any(|s| s.split(',').any(|p| p == name))
    };
    // probes.bpf.c::bo_move is AMD-only and system-wide. A Nouveau recording
    // can still contain unrelated moves from an integrated Radeon (#337).
    let migrations = !r.query_stamps()
        && r.facts
            .get("silicon")
            .is_some_and(|d| r.rows_in(d.code) > 0)
        && (attached("bo_move")
            || r.facts
                .get("evictions")
                .is_some_and(|d| r.rows_in(d.code) > 0));
    if migrations {
        read(
            r,
            "evictions",
            ["from", "to", "bytes"],
            |t, stream, [from, to, n]| {
                if stream == u32::MAX || from == to {
                    return;
                }
                if let Some(i) = at(t) {
                    if to == Place::Vram as u64 {
                        data[i].incoming += n;
                    }
                    if from == Place::Vram as u64 {
                        data[i].outgoing += n;
                    }
                }
            },
        )?;
    }
    let reclaim = read(r, "reclaim", ["took"], |t, _, [took]| {
        overlap(t, t.saturating_add(took), &mut |i, ns| {
            data[i].reclaim += ns
        });
    })? || (attached("reclaim_begin") && attached("reclaim_end"));
    let mut uploads = false;
    read(r, "moves", ["cause", "bytes"], |t, _, [cause, n]| {
        if cause == Cause::Upload as u64 {
            uploads = true;
            if let Some(i) = at(t) {
                data[i].upload += n
            }
        }
    })?;
    let operations = read(
        r,
        "memory operations",
        ["operation", "began", "ended", "bytes", "result"],
        |_, _, [op, start, stop, n, result]| {
            if op != MemoryOp::Allocate as u64 || stop < start {
                return;
            }
            overlap(start, stop, &mut |i, ns| data[i].allocation_ns += ns);
            if let Some(i) = at(stop) {
                data[i].attempts += 1;
                if result == 0 {
                    data[i].allocated += n
                } else {
                    data[i].failed += 1
                }
            }
        },
    )?;
    read(
        r,
        "residency",
        ["frame", "place", "bytes"],
        |_, _, [frame, place, n]| {
            if let Ok(i) = frames.binary_search_by_key(&frame, |f| f.frame)
                && let Some(j) = [Place::Vram, Place::Gtt, Place::Ram, Place::Nowhere]
                    .iter()
                    .position(|&p| p as u64 == place)
            {
                data[i].bound.get_or_insert([0; 4])[j] += n;
            }
        },
    )?;
    // accounts::sample emits zero when kernel process accounting is unavailable.
    read(
        r,
        "held",
        ["place", "owner", "bytes"],
        |t, _, [place, owner, bytes]| {
            if owner == Owner::Kernel as u64
                && place == Place::Vram as u64
                && bytes > 0
                && let Some(i) = at(t)
            {
                data[i].process = Some(bytes);
            }
        },
    )?;
    let mut samples = Vec::new();
    read(
        r,
        "device budget",
        [
            "vram_used",
            "vram_total",
            "gtt_used",
            "gtt_total",
            "evicted",
            "eviction_known",
        ],
        |t, _, values| {
            samples.push((t, values));
        },
    )?;
    samples.sort_unstable_by_key(|s| s.0);
    for (sample, &(t, _)) in samples.iter().enumerate() {
        if let Some(i) = at(t) {
            data[i].budget = Some(sample);
            data[i].peak = Some(data[i].peak.unwrap_or(0).max(samples[sample].1[0]));
        }
    }
    let describe = |(f, d): (&FrameTime, Frame)| {
        let mut row = json!({
            "frame":f.frame,"frame_ns":f.took,"deep":r.is_deep(f.frame),
            "in_bytes":migrations.then_some(d.incoming),"out_bytes":migrations.then_some(d.outgoing),
            "reclaim_ns":reclaim.then_some(d.reclaim),"upload_bytes":uploads.then_some(d.upload),
            "allocated_bytes":operations.then_some(d.allocated),"allocation_calls":operations.then_some(d.attempts),
            "allocation_failures":operations.then_some(d.failed),"allocation_ns":operations.then_some(d.allocation_ns),
            "bound_vram_bytes":d.bound.map(|v|v[0]),"bound_gtt_bytes":d.bound.map(|v|v[1]),
            "bound_ram_bytes":d.bound.map(|v|v[2]),"bound_unmapped_bytes":d.bound.map(|v|v[3]),
            "peak_observed_vram_bytes":d.peak,"process_vram_bytes":d.process,
            "vram_used_bytes":null,"vram_total_bytes":null,"vram_delta_bytes":null,"evicted_bytes":null,
        });
        if let Some(j) = d.budget {
            let (t, [used, total, gtt, capacity, evicted, known]) = samples[j];
            row["budget_at_ns"] = json!(t);
            row["vram_used_bytes"] = json!(used);
            row["vram_total_bytes"] = json!(total);
            row["evicted_bytes"] = json!((known != 0).then_some(evicted));
            if capacity > 0 {
                row["gtt_used_bytes"] = json!(gtt);
                row["gtt_total_bytes"] = json!(capacity);
            }
            if let Some(prev) = samples.partition_point(|s| s.0 < f.at).checked_sub(1) {
                let (then, before) = samples[prev];
                row["vram_delta_bytes"] = json!(used as i64 - before[0] as i64);
                row["delta_period_ns"] = json!(t - then);
            }
        }
        row
    };
    Ok(frames.iter().zip(data).map(describe).collect())
}

pub fn report(r: &Recording, ask: &picture::Ask<'_>) -> Result<String, String> {
    let stretch = picture::chosen(r, ask.frames, ask.at)?;
    let inside = r.frames_in(stretch.from, stretch.to);
    let mut rows = evidence(r, inside)?;
    let metrics = [
        "in_bytes",
        "out_bytes",
        "upload_bytes",
        "reclaim_ns",
        "allocated_bytes",
        "allocation_calls",
        "allocation_failures",
        "allocation_ns",
    ];
    let mut totals = json!({});
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} · {} frames · {}..{}",
        stretch.name,
        rows.len(),
        stretch.first,
        stretch.last
    );
    for field in metrics {
        let mut values = rows.iter().filter_map(|v| v[field].as_u64()).peekable();
        totals[field] = if values.peek().is_some() {
            json!(values.sum::<u64>())
        } else {
            Value::Null
        };
    }
    let peak = rows
        .iter()
        .filter_map(|v| v["peak_observed_vram_bytes"].as_u64())
        .max();
    let budget_frames = rows
        .iter()
        .filter(|v| v["vram_used_bytes"].is_number())
        .count();
    let bound_frames = rows
        .iter()
        .filter(|v| v["bound_vram_bytes"].is_number())
        .count();
    rows.sort_by_key(|row| Reverse(row["frame_ns"].as_u64()));
    if ask.json {
        let result = json!({"stretch":stretch.name,"frames":rows.len(),"budget_frames":budget_frames,"bound_frames":bound_frames,
            "peak_observed_vram_bytes":peak,"totals":totals,"timing":NOTE,"migrations":MOVES,"rows":rows});
        return Ok(format!("{result}\n"));
    }
    let value = |v: &Value, key: &str| {
        v[key].as_u64().map_or_else(
            || "-".to_owned(),
            if key.ends_with("_ns") { ms } else { size },
        )
    };
    let _ = writeln!(
        out,
        "{budget_frames} frames with device samples · peak observed VRAM {} · {bound_frames} with binding samples",
        peak.map_or_else(|| "-".to_owned(), size)
    );
    let _ = writeln!(
        out,
        "VRAM in {} · out {} · uploads {} · allocated {} · allocation time {} ms · reclaim {} ms",
        value(&totals, "in_bytes"),
        value(&totals, "out_bytes"),
        value(&totals, "upload_bytes"),
        value(&totals, "allocated_bytes"),
        value(&totals, "allocation_ns"),
        value(&totals, "reclaim_ns")
    );
    let _ = writeln!(
        out,
        "{MOVES}\n{NOTE}\nSlowest frames · times in ms · - unavailable"
    );
    let _ = writeln!(
        out,
        "{:>8} {:>8} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10}",
        "frame",
        "ms",
        "VRAM",
        "evicted",
        "uploads",
        "allocated",
        "alloc ms",
        "reclaim",
        "bound VRAM",
        "bound GTT",
        "bound RAM"
    );
    for row in rows.iter().take(ask.limit) {
        let _ = write!(out, "{:>8} {:>8}", row["frame"], value(row, "frame_ns"));
        for k in [
            "vram_used_bytes",
            "evicted_bytes",
            "upload_bytes",
            "allocated_bytes",
            "allocation_ns",
            "reclaim_ns",
            "bound_vram_bytes",
            "bound_gtt_bytes",
            "bound_ram_bytes",
        ] {
            let _ = write!(out, " {:>10}", value(row, k));
        }
        out.push('\n');
    }
    Ok(out)
}
