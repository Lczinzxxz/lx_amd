use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::Write;

use serde_json::{Value, json};

use super::{Recording, blocked, picture, text::ms};

#[derive(Clone, Copy)]
pub(super) struct Job {
    pub context: u64,
    pub seqno: u64,
    ring: u64,
    pub(super) ioctl: u64,
    pub queued: u64,
    pub ran: u64,
    pub done: u64,
    pub(super) stream: u32,
}

impl Job {
    pub(super) fn source(&self, r: &Recording) -> String {
        let ring = r.ring_name(self.ring).unwrap_or("?");
        if self.ioctl == 0 {
            ring.to_owned()
        } else {
            format!("{ring} {}", blocked::ioctl_name(r, self.ioctl))
        }
    }

    fn elapsed(&self) -> u64 {
        self.done - self.queued
    }
}

#[derive(Default)]
pub(super) struct Coverage {
    rows: usize,
    invalid: usize,
    unidentified: usize,
}

// record::kernel dates jobs at enqueue. A fence observed in a frame may have
// been queued before the selection, so slow and scheduler need the whole table.
pub(super) fn visit(r: &Recording, mut observe: impl FnMut(Job)) -> Coverage {
    let mut coverage = Coverage::default();
    let Some(rows) = r.table_unsorted("card jobs") else {
        return coverage;
    };
    coverage.rows = rows.len();
    let get = |name| r.column("card jobs", &rows, name);
    let [queued, ran, done, ring, context, seqno, ioctl] =
        ["queued", "ran", "done", "ring", "context", "seqno", "ioctl"].map(get);
    if [queued, ran, done, ring]
        .iter()
        .any(|c| c.len() != rows.len())
    {
        coverage.invalid = rows.len();
        return coverage;
    }
    for i in 0..rows.len() {
        if ran[i] == 0 || queued[i] > ran[i] || ran[i] > done[i] {
            coverage.invalid += 1;
            continue;
        }
        let id = context
            .get(i)
            .copied()
            .filter(|&v| v != 0)
            .zip(seqno.get(i).copied());
        if id.is_none() {
            coverage.unidentified += 1;
        }
        let (context, seqno) = id.unwrap_or_default();
        observe(Job {
            context,
            seqno,
            ring: ring[i],
            ioctl: ioctl.get(i).copied().unwrap_or(0),
            queued: queued[i],
            ran: ran[i],
            done: done[i],
            stream: rows.stream.get(i).copied().unwrap_or(u32::MAX),
        });
    }
    coverage
}

fn latency(mut values: Vec<u64>) -> Value {
    values.sort_unstable();
    let n = values.len();
    let ms = |v: u64| v as f64 / 1e6;
    let rank = |pct: usize| ms(values[(n * pct).div_ceil(100) - 1]);
    json!({"median":(ms(values[(n-1)/2])+ms(values[n/2]))*0.5,
        "p95":rank(95),"p99":rank(99),"max":ms(values[n-1])})
}

const NOTE: &str = "Latencies cover completed jobs queued in the selection. Dispatch to fence includes waits. Jobs can overlap. Sequence checks cover the recording within each continuous capture window. Gaps alone cannot prove event loss.";

pub fn report(r: &Recording, ask: &picture::Ask<'_>) -> Result<String, String> {
    let s = picture::chosen(r, ask.frames, ask.at)?;
    let windows = if r.in_turns() {
        r.recorded()
    } else {
        vec![(0, u64::MAX)]
    };
    let mut sequences = BTreeMap::<_, Vec<(u64, u64)>>::new();
    let mut selected = Vec::new();
    let mut groups = BTreeMap::<_, Vec<usize>>::new();
    let mut carried = 0usize;
    let mut outstanding = 0usize;
    let mut outside_windows = 0usize;
    let coverage = visit(r, |job| {
        let window = windows.partition_point(|&(start, _)| start <= job.queued);
        if window == 0 || job.queued >= windows[window - 1].1 {
            outside_windows += 1;
            return;
        }
        if job.context != 0 {
            sequences
                .entry((window, job.context))
                .or_default()
                .push((job.seqno, job.queued));
        }
        if job.queued >= s.to {
            return;
        }
        if job.queued < s.from {
            carried += usize::from(job.done > s.from);
            return;
        }
        outstanding += usize::from(job.done > s.to);
        groups
            .entry((job.ring, job.ioctl))
            .or_default()
            .push(selected.len());
        selected.push(job);
    });
    let mut out = format!(
        "{} · {} queued jobs · {carried} carried in · {outstanding} queued here completed later\n{NOTE}\n",
        s.name,
        selected.len()
    );
    let kernel = r.summary.get("kernel").map(String::as_str);
    if coverage.rows == 0 {
        let _ = writeln!(
            out,
            "No DRM jobs recorded. Check profiling install and the kernel helper's scheduler tracepoints."
        );
    }
    if let Some(kernel) = kernel {
        let _ = writeln!(out, "Kernel · {kernel}");
    }
    let mut gaps = Vec::new();
    let (mut duplicates, mut missing, mut discontinuities) = (0usize, 0u64, 0usize);
    for ((_, context), mut seq) in sequences {
        seq.sort_unstable();
        for pair in seq.windows(2) {
            let ((a, start), (b, end)) = (pair[0], pair[1]);
            if a == b {
                duplicates += 1;
            } else if b - a > 1 {
                missing = missing.saturating_add(b - a - 1);
                discontinuities += 1;
                if gaps.len() < ask.limit {
                    gaps.push(
                        json!({"context":context,"previous":a,"next":b,"unobserved":b-a-1,
                        "previous_queued_ns":start,"next_queued_ns":end}),
                    );
                    let _ = writeln!(
                        out,
                        "  context {context} · sequence {a} to {b} · {} unobserved",
                        b - a - 1
                    );
                }
            }
        }
    }
    let _ = writeln!(
        out,
        "Recording · {} rows · {} invalid timings · {} without fence IDs · {outside_windows} outside capture windows · {duplicates} repeated IDs · {missing} unobserved sequence numbers",
        coverage.rows, coverage.invalid, coverage.unidentified
    );
    let mut summary = Vec::new();
    for ((ring, ioctl), indices) in groups {
        let source = selected[indices[0]].source(r);
        let times =
            |f: fn(&Job) -> u64| latency(indices.iter().map(|&i| f(&selected[i])).collect());
        let queue = times(|j| j.ran - j.queued);
        let pending = times(|j| j.done - j.ran);
        let total = times(Job::elapsed);
        let _ = writeln!(out, "  {source} · {} jobs", indices.len());
        for (name, t) in [
            ("queue", &queue),
            ("dispatch to fence", &pending),
            ("total", &total),
        ] {
            let _ = writeln!(
                out,
                "    {name} (ms) · median {:.4} · P95 {:.4} · P99 {:.4} · max {:.4}",
                t["median"], t["p95"], t["p99"], t["max"]
            );
        }
        summary.push(json!({"source":source,"ring":ring,"ioctl":ioctl,"jobs":indices.len(),"queue_ms":queue,"dispatch_to_fence_ms":pending,"total_ms":total}));
    }
    let frame = |at| r.frame_at(at).map(|i| r.frames[i].frame);
    let count = selected.len();
    let key = |j: &Job| (Reverse(j.elapsed()), j.queued, j.context, j.seqno);
    if ask.limit < count {
        selected.select_nth_unstable_by_key(ask.limit, key);
        selected.truncate(ask.limit);
    }
    selected.sort_unstable_by_key(key);
    let rows: Vec<_> = selected.iter().map(|j| {
        let source = j.source(r);
        let thread = (j.stream != u32::MAX).then(|| r.thread(j.stream));
        let queued_frame = frame(j.queued);
        let fence = if j.context == 0 { "?".to_owned() } else { format!("{}/{}", j.context, j.seqno) };
        let _ = writeln!(out, "  {} ms · {source} · fence {fence} · queued {} ms · dispatch to fence {} ms · {} · frame {}",
            ms(j.elapsed()), ms(j.ran - j.queued), ms(j.done - j.ran),
            thread.as_deref().unwrap_or("?"), queued_frame.map_or_else(|| "?".to_owned(), |f| f.to_string()));
        json!({"source":source,"thread":thread,"stream":(j.stream!=u32::MAX).then_some(j.stream),
            "context":(j.context!=0).then_some(j.context),"sequence":(j.context!=0).then_some(j.seqno),
            "queued_ns":j.queued,"dispatch_ns":j.ran,"completed_ns":j.done,
            "queued_frame":queued_frame,"dispatch_frame":frame(j.ran),"completed_frame":frame(j.done)})
    }).collect();
    if !ask.json {
        return Ok(out);
    }
    Ok(format!(
        "{}\n",
        json!({"frames":s.frames(),"stretch":s.name,"kernel":kernel,
        "queued":count,"carried_in":carried,"completed_later":outstanding,"sources":summary,
        "recording":{"rows":coverage.rows,"invalid":coverage.invalid,"unidentified":coverage.unidentified,
            "outside_windows":outside_windows,"duplicates":duplicates,"unobserved":missing,"gap_count":discontinuities,"gaps":gaps},
        "rows":rows,"notes":NOTE})
    ))
}
