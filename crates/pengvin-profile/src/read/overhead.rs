use std::collections::BTreeMap;
use std::fmt::Write;

use pengvin_probe::{SiteKind, facts::DeepWhy};
use serde_json::{Value, json};

use super::{
    Recording,
    investigation::{mode, pacing},
    picture, stretch,
};

const NOTES: &str = "Host timers measure elapsed work inside individual hooks across threads. They can overlap and include scheduling delays. Bare windows still record CPU and kernel data. Deep+1 and deep+2 are the next two frames. The three-frame total subtracts three times the mean of the immediately surrounding steady frames. Frame deltas include scene variation and do not establish causation.";

fn paired(label: &str, mut deltas: Vec<f64>, out: &mut String) -> Value {
    if deltas.is_empty() {
        let _ = writeln!(out, "  {label} · no matched windows");
        return json!({"comparison":label,"pairs":0,"median_delta_ms":null});
    }
    deltas.sort_by(f64::total_cmp);
    let at = |pct: usize| deltas[(deltas.len() * pct).div_ceil(100) - 1];
    let median = (deltas[(deltas.len() - 1) / 2] + deltas[deltas.len() / 2]) * 0.5;
    let _ = writeln!(
        out,
        "  {label} · {} pairs · median {:+.3} ms · P25 to P75 {:+.3} to {:+.3} ms",
        deltas.len(),
        median,
        at(25),
        at(75)
    );
    json!({"comparison":label,"pairs":deltas.len(),"median_delta_ms":median,"p25_delta_ms":at(25),"p75_delta_ms":at(75)})
}

pub fn report(r: &Recording, ask: &picture::Ask<'_>) -> Result<String, String> {
    let s = picture::chosen(r, ask.frames, ask.at)?;
    let frames = r.frames_in(s.from, s.to);
    if frames.is_empty() {
        return Err("no frames in the selected interval".into());
    }
    let mut out = format!("{} · {} frames\n{NOTES}\n", s.name, frames.len());
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for f in frames {
        groups.entry(mode(r, f.frame)).or_default().push(f.took);
    }
    let mut modes = BTreeMap::new();
    for (name, times) in groups {
        let p = pacing(times);
        let _ = writeln!(
            out,
            "  {name} · {} frames · {:.3} ms average · {:.3} ms P99",
            p["frames"],
            p["mean_ms"].as_f64().unwrap_or_default(),
            p["p99_ms"].as_f64().unwrap_or_default()
        );
        modes.insert(name, p);
    }

    let mut stamps = Vec::new();
    let mut deep = Vec::new();
    let mut excluded = 0;
    let [mut same, mut next, mut second, mut total] = std::array::from_fn(|_| Vec::new());
    for piece in stretch::stretches(r) {
        let start = piece.from.max(s.from);
        let end = piece.to.min(s.to);
        if start >= end {
            continue;
        }
        let local = r.frames_in(start, end);
        // Pair adjacent alternating windows, without borrowing frames across a checkpoint.
        let mut runs = Vec::<(bool, Vec<u64>)>::new();
        for (i, f) in local.iter().enumerate() {
            if let Some(on) = r.steady_stamps(f.frame) {
                if runs.last().is_none_or(|(last, _)| *last != on) {
                    runs.push((on, Vec::new()));
                }
                runs.last_mut().unwrap().1.push(f.took);
            } else if let Some(why) = r.deep_frames().get(&f.frame) {
                // Manual and slow-triggered captures select for hitches and bias the comparison.
                let Some(on) = r.stamped(f.frame).filter(|_| why == DeepWhy::Every.name()) else {
                    excluded += 1;
                    continue;
                };
                let reference = on && !r.sampled_stamps();
                // Commands recorded in a deep frame can run later (Card::slice, #337).
                // Compare a complete window within one stretch, with no overlapping samples.
                if i > 0
                    && let Some([a, b, c, d, e]) = local.get(i - 1..i + 4)
                    && [a, b, c, d, e]
                        .windows(2)
                        .all(|p| p[0].frame.checked_add(1) == Some(p[1].frame))
                    && r.steady_stamps(a.frame) == Some(reference)
                    && r.steady_stamps(e.frame) == Some(reference)
                {
                    let baseline = (a.took as f64 + e.took as f64) * 0.5;
                    let delta = [b, c, d].map(|f| (f.took as f64 - baseline) / 1e6);
                    same.push(delta[0]);
                    next.push(delta[1]);
                    second.push(delta[2]);
                    total.push(delta.iter().sum());
                }
                let nearby = |other: &&super::FrameTime| {
                    f.frame.abs_diff(other.frame) <= 12
                        && r.steady_stamps(other.frame) == Some(reference)
                };
                let before = local[..i].iter().rev().take(12).find(nearby);
                let after = local[i + 1..].iter().take(12).find(nearby);
                if let (Some(a), Some(b)) = (before, after) {
                    deep.push((f.took as f64 - (a.took as f64 + b.took as f64) * 0.5) / 1e6);
                } else {
                    excluded += 1;
                }
            }
        }
        for [a, b] in runs.as_chunks::<2>().0 {
            let n = a.1.len().min(b.1.len());
            if n < 3 {
                continue;
            }
            let mean = |data: &[u64]| data.iter().sum::<u64>() as f64 / n as f64;
            let diff = mean(&a.1[a.1.len() - n..]) - mean(&b.1[..n]);
            stamps.push(if a.0 { diff } else { -diff } / 1e6);
        }
    }
    let comparisons = [
        paired("stamped minus bare", stamps, &mut out),
        paired(
            if r.sampled_stamps() {
                "periodic deep minus surrounding bare frames"
            } else {
                "periodic deep minus surrounding steady frames"
            },
            deep,
            &mut out,
        ),
    ];
    let window = [
        paired("periodic deep", same, &mut out),
        paired("deep+1", next, &mut out),
        paired("deep+2", second, &mut out),
        paired("three-frame total", total, &mut out),
    ];
    let mut timers = BTreeMap::<_, (u64, u64)>::new();
    for [_, _, slot, count, sum] in r.tallied(s.first, s.last, None) {
        let Some(site) = r.sites.get(slot as usize) else {
            continue;
        };
        if site.kind != Some(SiteKind::TallyTime) {
            continue;
        }
        if let Some(label) = site.name.strip_prefix("profiler: ") {
            let timer = timers.entry(label).or_default();
            timer.0 += count;
            timer.1 = timer.1.wrapping_add(sum);
        }
    }
    let mut timers: Vec<_> = timers.into_iter().collect();
    timers.sort_by_key(|(_, (_, ticks))| std::cmp::Reverse(*ticks));
    if timers.is_empty() {
        out.push_str("No per-hook host timers recorded.\n");
    }
    let mut rows = Vec::new();
    for (name, (calls, ticks)) in timers {
        let elapsed = ticks as f64 / r.ticks_per_ns() / 1e6;
        let per = elapsed / frames.len() as f64;
        if rows.len() < ask.limit {
            let _ = writeln!(
                out,
                "  {name} · {calls} calls · {elapsed:.3} ms total · {per:.4} ms/frame"
            );
        }
        rows.push(json!({"feature":name,"calls":calls,"elapsed_ms":elapsed,"ms_per_frame":per}));
    }
    if !ask.json {
        return Ok(out);
    }
    Ok(format!(
        "{}\n",
        json!({"frames":frames.len(),"modes":modes,"comparisons":comparisons,"sample_window":window,"excluded_deep":excluded,"host_timers":rows,"notes":NOTES})
    ))
}
