use super::{FrameTime, Recording, integrity, investigation, picture};
use serde_json::json;
use std::fmt::Write;

struct Capture {
    frame: FrameTime,
    first: u64,
    last: u64,
    clipped: bool,
    deep: usize,
}

fn windows(r: &Recording) -> Result<Vec<Capture>, String> {
    let Some(rows) = r.table_unsorted("hitch windows") else {
        return Err("this recording predates hitch capture".into());
    };
    let [number, took, first, last] =
        ["frame", "took", "first", "last"].map(|k| r.column("hitch windows", &rows, k));
    if [number, took, first, last]
        .iter()
        .any(|c| c.len() != rows.len())
    {
        return Err("incomplete hitch fields".into());
    }
    let before = setting(r, "hitch_before");
    let after = setting(r, "hitch_after");
    let mut windows = Vec::new();
    let mut bounds = vec![(0, 0); r.frames.len()];
    let mut start = 0;
    for i in 0..r.frames.len() {
        if i + 1 == r.frames.len()
            || r.frames[i].frame.checked_add(1) != Some(r.frames[i + 1].frame)
            || r.frames[i].at + r.frames[i].took != r.frames[i + 1].at
        {
            bounds[start..=i].fill((r.frames[start].frame, r.frames[i].frame));
            start = i + 1;
        }
    }
    for i in 0..rows.len() {
        // Recording::open removes missing markers and quiet intervals. Never
        // export a trigger or history across one of those gaps.
        let Some(at) = r.frame_at(rows.t[i]) else {
            continue;
        };
        let frame = r.frames[at];
        if frame.frame != number[i] || frame.at != rows.t[i] || frame.took != took[i] {
            continue;
        }
        let (a, b) = (first[i].max(bounds[at].0), last[i].min(bounds[at].1));
        if a > frame.frame || b < frame.frame {
            continue;
        }
        let deep = r.deep_frames().range(a..=b).count();
        let clipped = frame.frame - a != before || b - frame.frame != after;
        windows.push(Capture {
            frame,
            first: a,
            last: b,
            clipped,
            deep,
        });
    }
    Ok(windows)
}

fn setting(r: &Recording, name: &str) -> u64 {
    r.meta
        .get(name)
        .and_then(|v| v.parse().ok())
        .unwrap_or_default()
}

pub fn range(r: &Recording, trigger: u64) -> Result<(u64, u64), String> {
    let mut windows = windows(r)?.into_iter().filter(|w| w.frame.frame == trigger);
    let Some(w) = windows.next() else {
        return Err(format!(
            "no hitch captured at frame {trigger}. Use profiling captures to list triggers"
        ));
    };
    if windows.next().is_some() {
        return Err(format!("ambiguous hitch at frame {trigger}"));
    }
    Ok((w.first, w.last))
}

pub fn report(r: &Recording, ask: &picture::Ask<'_>) -> Result<String, String> {
    let threshold = setting(r, "hitch_ms");
    if threshold == 0 {
        return Err("no automatic hitch capture in this recording. Record with --set profiling.hitch_ms=100".into());
    }
    let mut hits = windows(r)?;
    if ask.frames.is_some() || ask.at.is_some() {
        let span = picture::chosen(r, ask.frames, ask.at)?;
        hits.retain(|w| (span.from..span.to).contains(&w.frame.at));
    }
    hits.sort_unstable_by_key(|w| (std::cmp::Reverse(w.frame.took), w.frame.at));
    let n = hits.len();
    let mut out = format!(
        "{n} frames over {threshold} ms · export a window with profiling export --hitch FRAME\n"
    );
    let quality = integrity::report(r, &mut out);
    let mut rows = Vec::new();
    for w in hits.iter().take(ask.limit) {
        let frame = w.frame.frame;
        let mode = investigation::mode(r, frame);
        let duration = w.frame.took as f64 / 1e6;
        let _ = writeln!(
            out,
            "  {frame} · {duration:.3} ms · {mode} · {}..{} · {} deep frames{}",
            w.first,
            w.last,
            w.deep,
            if w.clipped { " · clipped" } else { "" }
        );
        rows.push(json!({"frame":frame,"ms":duration,"mode":mode,"first":w.first,"last":w.last,"clipped":w.clipped,"deep_frames":w.deep}));
    }
    if ask.json {
        Ok(format!(
            "{}\n",
            json!({"threshold_ms":threshold,"before":setting(r,"hitch_before"),"after":setting(r,"hitch_after"),"captures":n,"integrity":quality,"rows":rows})
        ))
    } else {
        Ok(out)
    }
}
