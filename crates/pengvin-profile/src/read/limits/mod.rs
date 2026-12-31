pub(crate) mod cpu;
mod gpu;
mod graph;

use super::{Recording, picture};
use crate::schema;
use serde_json::{Value, json};
use std::fmt::Write;

fn ratio(n: u64, d: u64) -> Option<f64> {
    (d > 0).then(|| n as f64 / d as f64)
}

fn show(x: Option<f64>) -> String {
    x.map_or_else(|| "-".to_owned(), |x| format!("{x:.2}"))
}

const HELD_BACK_BY: [(u32, &str); 8] = [
    (1, "a clock setting"),
    (2, "the power limit"),
    (3, "a hardware slowdown"),
    (4, "sync boost"),
    (5, "temperature"),
    (6, "the hardware temperature limit"),
    (7, "the power brake"),
    (8, "the display clock"),
];

fn sensors(recording: &Recording, from: u64, to: u64, out: &mut String) -> Vec<Value> {
    let mut result = Vec::new();
    for (name, unit, mut values) in recording.system() {
        if !matches!(
            unit.as_str(),
            "kHz" | "Hz" | "µW" | "m°C" | "%" | "rpm" | "bytes" | "MiB" | "P" | "mask"
        ) || name.starts_with("title io")
        {
            continue;
        }
        values.sort_unstable();
        let mut duration = 0;
        let mut integral = 0u128;
        let (mut low, mut high) = (u64::MAX, 0);
        let mut held = [0; HELD_BACK_BY.len()];
        for (i, &(at, value)) in values.iter().enumerate() {
            if at >= to {
                break;
            }
            let end = values.get(i + 1).map_or(to, |pair| pair.0.min(to));
            let elapsed = end.saturating_sub(at.max(from));
            if elapsed == 0 {
                continue;
            }
            duration += elapsed;
            integral += u128::from(value) * u128::from(elapsed);
            low = low.min(value);
            high = high.max(value);
            for (held, (bit, _)) in held.iter_mut().zip(HELD_BACK_BY) {
                *held += if value >> bit & 1 == 1 { elapsed } else { 0 };
            }
        }
        if duration == 0 {
            continue;
        }
        if unit == "mask" {
            for (held, (_, reason)) in held.into_iter().zip(HELD_BACK_BY).filter(|(held, _)| *held != 0) {
                let share = 100.0 * held as f64 / duration as f64;
                let _ = writeln!(out, "  clock held back by {reason} · {share:.0}% of the interval");
                result.push(json!({"sensor":name,"held_back_by":reason,"percent":share,"covered_ns":duration}));
            }
            continue;
        }
        let avg = integral as f64 / duration as f64;
        let card = name.strip_prefix("amdgpu ").or_else(|| name.strip_prefix("nouveau "));
        if card.is_some() && unit == "Hz" {
            let _ = writeln!(
                out,
                "  {name} · {:.0} MHz time-weighted ({} to {})",
                avg / 1e6,
                low / 1_000_000,
                high / 1_000_000
            );
        }
        if unit == "P" {
            let _ = writeln!(out, "  {name} · P{avg:.1} time-weighted (P{low} to P{high})");
        }
        if card == Some("power") && unit == "µW" {
            let _ = writeln!(
                out,
                "  board sensor · {:.1} W time-weighted · ~{:.1} J in the interval",
                avg / 1e6,
                integral as f64 / 1e15
            );
        }
        result.push(json!({"sensor":name,"unit":unit,"time_weighted_mean":avg,"min":low,"max":high,"covered_ns":duration,"joules":(unit=="µW").then_some(integral as f64/1e15)}));
    }
    result
}

pub fn report(recording: &Recording, ask: &picture::Ask<'_>) -> Result<String, String> {
    let range = picture::chosen(recording, ask.frames, ask.at)?;
    let frames = recording.frames_in(range.from, range.to);
    if frames.is_empty() {
        return Err("no frames in this interval".to_owned());
    }
    let mut out = String::new();
    let mut groups = Vec::new();
    let _ = writeln!(
        out,
        "frames {}..{} · {} · lost across run: {} perf records, {} events, {} scheduling records",
        range.first,
        range.last,
        if recording.whole() {
            "complete"
        } else {
            "incomplete recording"
        },
        recording.fact("lost_samples"),
        recording.fact("lost_events"),
        recording.fact("lost_switches")
    );
    let quality = super::integrity::report(recording, &mut out);
    let probe = recording.rows_between("probe loss", range.from, range.to.saturating_sub(1));
    let dropped = recording.column("probe loss", &probe, "events");
    let mut notices: Vec<_> = probe
        .t
        .iter()
        .zip(&probe.stream)
        .zip(dropped)
        .map(|((&t, &s), &n)| (std::cmp::Reverse(n), t, s))
        .collect();
    notices.sort_unstable();
    let largest: Vec<_> = notices
        .iter()
        .take(ask.limit)
        .map(|&(std::cmp::Reverse(n), t, s)| {
            let frame = recording.frame_at(t).map(|i| recording.frames[i].frame);
            let _ = writeln!(
                out,
                "  {n} lost probe events on stream {s} · reported at {:.3} s",
                t as f64 / 1e9
            );
            json!({"stream":s,"events":n,"reported_ns":t,"reported_frame":frame})
        })
        .collect();
    let mut losses = recording.rows4(
        schema::PERF_LOSS.kind,
        range.from,
        range.to.saturating_sub(1),
        ["t", "cpu", "records", "scheduling"],
    );
    losses.sort_unstable_by_key(|&[t, cpu, count, side]| (std::cmp::Reverse(count), t, cpu, side));
    let reports: Vec<_> = losses
        .iter()
        .take(ask.limit)
        .map(|&[t, cpu, count, side]| {
            let frame = recording.frame_at(t).map(|at| recording.frames[at].frame);
            let ring = if side == 0 {
                "samples, faults and ops"
            } else {
                "scheduling"
            };
            let _ = writeln!(
                out,
                "  {count} lost on cpu {cpu} ({ring}) · reported at {:.3} s",
                t as f64 / 1e9
            );
            json!({"reported_ns":t,"reported_frame":frame,"cpu":cpu,"ring":ring,"records":count})
        })
        .collect();
    let mut lost_threads = recording.thread_totals();
    lost_threads.retain(|row| row[6] > 0);
    lost_threads.sort_unstable_by_key(|row| (std::cmp::Reverse(row[6]), row[0]));
    let event_losses: Vec<_> = lost_threads
        .iter()
        .take(ask.limit)
        .map(|&[stream, _, _, _, _, events, lost, _]| {
            let name = recording.thread(stream as u32);
            let _ = writeln!(
                out,
                "  {name} (stream {stream}) · {lost} lost events across run · {events} recorded"
            );
            json!({"stream":stream,"thread":name,"lost":lost,"events":events})
        })
        .collect();
    let (lost_meta, without_room) = (
        recording.fact("meta_lost"),
        recording.fact("threads_without_room"),
    );
    if lost_meta > 0 || without_room > 0 {
        let _ = writeln!(
            out,
            "  {lost_meta} lost metadata records · {without_room} threads without a buffer"
        );
    }
    let mut by_mode = std::collections::BTreeMap::<_, Vec<_>>::new();
    for frame in frames {
        by_mode
            .entry(super::investigation::mode(recording, frame.frame))
            .or_default()
            .push(frame.took);
    }
    for mode in super::investigation::MODES {
        let Some(mut times) = by_mode.remove(mode) else {
            continue;
        };
        let name = if mode == "deep" { "isolated" } else { mode };
        times.sort_unstable();
        let mean = times.iter().sum::<u64>() as f64 / times.len() as f64 / 1e6;
        let p99 = super::text::percentile(&times, 99) as f64 / 1e6;
        let _ = writeln!(
            out,
            "  {name:<9} {:>6} frames · {mean:.2} ms · p99 {p99:.2} ms",
            times.len()
        );
        groups.push(json!({"mode":name,"frames":times.len(),"mean_ms":mean,"p99_ms":p99}));
    }
    let _ = writeln!(
        out,
        "\nwork across the entire selection; overlapping times are not additive"
    );
    let sensors = sensors(recording, range.from, range.to, &mut out);
    let cpu = cpu::report(recording, &range, ask.limit, &mut out);
    let gpu = gpu::report(recording, &range, ask.limit, &mut out)?;
    if ask.json {
        let value = json!({"run":recording.meta.get("run"),"first":range.first,"last":range.last,"complete":recording.whole(),"integrity":quality,"loss":{"probe_notices_in_selection":notices.len(),"largest_probe_notices":largest,"meta":lost_meta,"threads_without_room":without_room,"perf_records":recording.fact("lost_samples"),"events":recording.fact("lost_events"),"scheduling_records":recording.fact("lost_switches"),"notices_in_selection":losses.len(),"largest_notices":reports,"threads_with_event_loss":lost_threads.len(),"largest_event_losses_run":event_losses},"timing":groups,"sensors":sensors,"cpu":cpu,"gpu":gpu});
        Ok(format!("{value}\n"))
    } else {
        Ok(out)
    }
}
