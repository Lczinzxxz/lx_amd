use super::category;
use crate::read::{
    FrameTime, Quick, Recording, blocked, compilation,
    holds::Role,
    path::{Part, Reason, Seg},
};
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::collections::BTreeMap;

pub(super) const METHOD: &str = "Ranked by time on the dependency path. A majority is more than half of the frame. High confidence requires a majority with direct timing, a complete path and no sampling transition or recorded event or switch loss. Confidence describes the observed activity, not its underlying cause.";

#[derive(Default)]
pub(super) struct Creations(Quick<u32, Vec<(u64, u64, &'static str)>>);

impl Creations {
    pub fn load(r: &Recording) -> Result<Self, String> {
        let mut data = Self::default();
        for call in compilation::calls(r)? {
            let (stream, begin, end, operation) =
                (call.stream, call.began, call.ended, call.operation);
            let list = data.0.entry(stream).or_default();
            if let Some((_, last, label)) = list.last_mut()
                && *last > begin
            {
                *last = (*last).max(end);
                if *label != operation {
                    *label = "nested pipeline creation";
                }
            } else {
                list.push((begin, end, operation));
            }
        }
        Ok(data)
    }
}

pub(super) struct Diagnosis {
    reported: [u64; 3],
    pub name: &'static str,
    pub confidence: &'static str,
    pub ranked: Vec<(&'static str, u64)>,
    pub caveats: Vec<&'static str>,
}

impl Diagnosis {
    pub fn trace(
        r: &Recording,
        frame: FrameTime,
        mode: &str,
        segments: &[Seg],
        roles: &[Role],
        calls: &Creations,
    ) -> Self {
        let mut spent = BTreeMap::new();
        for seg in segments {
            let mut label = category(seg.part, roles);
            let mut remaining = seg.to - seg.from;
            if let Part::Blocked(_, Reason::Call { number, ioctl }) = seg.part
                && i64::from(number) == libc::SYS_ioctl
                && let Some(name) = blocked::nouveau_ioctl(r, ioctl)
            {
                label = name;
            }
            // Only CPU execution on the creating thread belongs to that call.
            // Sleeping, preemption and work on unrelated threads keep their own labels.
            if let Part::Run(stream) = seg.part
                && let Some(list) = calls.0.get(&stream)
            {
                let start = list.partition_point(|&(_, end, _)| end <= seg.from);
                for &(a, b, op) in &list[start..] {
                    if a >= seg.to {
                        break;
                    }
                    let elapsed = seg.to.min(b).saturating_sub(seg.from.max(a));
                    remaining -= elapsed;
                    *spent.entry(op).or_insert(0u64) += elapsed;
                }
            }
            if remaining > 0 {
                *spent.entry(label).or_insert(0) += remaining;
            }
        }
        let mut caveats = Vec::new();
        let accounted = spent.values().sum::<u64>();
        if accounted < frame.took {
            *spent.entry("unknown").or_insert(0) += frame.took - accounted;
        }
        if spent.contains_key("unknown") || accounted > frame.took {
            caveats.push("incomplete path");
        }
        if crate::read::integrity::incomplete(r) {
            caveats.push("incomplete recording, lost records or missing thread buffers");
        }
        if mode != "bare" && mode != "stamped" {
            caveats.push("possible sampling disturbance");
        }
        let mut ranked: Vec<_> = spent.into_iter().filter(|(_, n)| *n > 0).collect();
        ranked.sort_by_key(|&(k, n)| (Reverse(n), k));
        let (first, time) = ranked.first().copied().unwrap_or(("unknown", 0));
        let name = if accounted > frame.took || first == "unknown" {
            "unknown"
        } else if time > frame.took / 2 {
            first
        } else {
            "mixed"
        };
        let direct = matches!(
            name,
            "shader SPIR-V"
                | "shader binary"
                | "shader objects"
                | "graphics pipeline"
                | "compute pipeline"
                | "CPU scheduling"
                | "GPU wait"
                | "timer"
                | "I/O"
        ) || name.starts_with("NOUVEAU_");
        let confidence = if matches!(name, "unknown" | "mixed" | "unresolved synchronization")
            || caveats.contains(&"incomplete path")
        {
            "low"
        } else if direct && caveats.is_empty() {
            "high"
        } else {
            "medium"
        };
        Self {
            reported: [0; 3],
            name,
            confidence,
            ranked,
            caveats,
        }
    }

    pub fn loss(&mut self, reported: [u64; 3]) {
        self.reported = reported;
        if reported[0] > 0 {
            self.caveats.push("perf record loss reported during frame");
            if self.confidence == "high" {
                self.confidence = "medium";
            }
        }
        if reported[1] > 0 || reported[2] > 0 {
            self.caveats
                .push("scheduling or probe loss reported during frame");
            self.confidence = "low";
        }
    }

    pub fn json(&self, frame: FrameTime) -> Value {
        let ranking: Vec<_> = self
            .ranked
            .iter()
            .map(|(name, time)| {
                json!({
                    "activity":name, "path_ns":time, "share":*time as f64/frame.took as f64
                })
            })
            .collect();
        json!({"loss_reported":crate::read::integrity::loss(self.reported),"activity":self.name,"confidence":self.confidence,"ranking":ranking,"caveats":self.caveats})
    }
}
