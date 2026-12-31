use super::{FrameTime, Recording};
use crate::schema;
use serde_json::{Value, json};
use std::fmt::Write;

#[derive(Default)]
pub(super) struct Notices {
    rows: Vec<(u64, u64, usize)>,
}

pub(super) const NOTE: &str =
    "Loss notices are dated when detected. Missing records can precede the reporting frame.";

impl Notices {
    pub fn load(r: &Recording, from: u64, to: u64) -> Self {
        let mut rows = Vec::new();
        for [t, _, count, side] in r.rows4(
            schema::PERF_LOSS.kind,
            from,
            to.saturating_sub(1),
            ["t", "cpu", "records", "scheduling"],
        ) {
            rows.push((t, count, usize::from(side != 0)));
        }
        let lost = r.rows_between("probe loss", from, to.saturating_sub(1));
        for (&t, &count) in lost.t.iter().zip(r.column("probe loss", &lost, "events")) {
            rows.push((t, count, 2));
        }
        rows.sort_unstable();
        Self { rows }
    }
    pub fn during(&self, frame: FrameTime) -> [u64; 3] {
        let mut lost = [0u64; 3];
        let first = self.rows.partition_point(|&(t, _, _)| t < frame.at);
        for &(t, n, i) in &self.rows[first..] {
            if t >= frame.at + frame.took {
                break;
            }
            lost[i] = lost[i].saturating_add(n);
        }
        lost
    }
}

pub(super) fn loss([samples, switches, events]: [u64; 3]) -> Value {
    json!({"perf_records":samples,"scheduling_records":switches,"probe_events":events})
}

pub(super) fn incomplete(r: &Recording) -> bool {
    !r.whole()
        || [
            "lost_events",
            "lost_switches",
            "meta_lost",
            "threads_without_room",
        ]
        .iter()
        .any(|key| r.fact(key) > 0)
}

pub(super) fn report(r: &Recording, out: &mut String) -> Value {
    let count = r.invalid_frames;
    if count != 0 {
        let _ = writeln!(
            out,
            "Excluded {count} intervals with missing, repeated or out-of-order frame markers in the recording."
        );
    }
    if incomplete(r) {
        let _ = writeln!(
            out,
            "Incomplete recording or event, scheduling or metadata loss. Attribution may be incomplete."
        );
    }
    if r.fact("lost_samples") > 0 || r.fact("lost_events") > 0 || r.fact("lost_switches") > 0 {
        let _ = writeln!(out, "{NOTE}");
    }
    json!({"file_complete":r.whole(),"invalid_intervals_in_run":count,"in_turns":r.in_turns(),
      "lost_events":r.fact("lost_events"),"lost_switches":r.fact("lost_switches"),"lost_perf_records":r.fact("lost_samples"),
      "meta_lost":r.fact("meta_lost"),"threads_without_room":r.fact("threads_without_room"),"notice_timing":NOTE})
}
