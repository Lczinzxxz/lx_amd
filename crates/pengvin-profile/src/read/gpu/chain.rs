use crate::read::{
    Quick, Recording, blocked, dependencies,
    scheduler::{self, Job},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
pub(super) struct Chains {
    lists: Quick<u64, Option<u64>>,
    batches: Quick<u64, Value>,
    fences: BTreeMap<(u64, u64, u64), Vec<u64>>,
}

#[derive(Clone, Copy)]
pub(in crate::read) struct Window {
    pub began: u64,
    pub ended: u64,
    pub slot: u64,
    pub size: u64,
    pub stream: u32,
}

pub(in crate::read) fn windows(r: &Recording) -> Quick<u64, Option<Window>> {
    let mut windows = Quick::default();
    if let Some(rows) = r.table_unsorted("queue deliveries") {
        let [submit, start, end, slot, size] = ["submit", "began", "ended", "batch", "batches"]
            .map(|k| r.column("queue deliveries", &rows, k));
        if [submit, start, end, slot, size]
            .iter()
            .all(|v| v.len() == rows.len())
        {
            for i in 0..rows.len() {
                if start[i] < end[i] && slot[i] < size[i] {
                    let window = Window {
                        began: start[i],
                        ended: end[i],
                        slot: slot[i],
                        size: size[i],
                        stream: rows.stream[i],
                    };
                    windows
                        .entry(submit[i])
                        .and_modify(|w| *w = None)
                        .or_insert(Some(window));
                }
            }
        }
    }
    windows
}

impl Chains {
    pub fn load(r: &Recording, lists: HashSet<u64>, fences: HashSet<(u64, u64, u64)>) -> Self {
        let mut out = Self::default();
        let Some(submits) = r.table_unsorted("submits") else {
            return out;
        };
        let [ids, queue, frames] =
            ["id", "queue", "frame"].map(|k| r.column("submits", &submits, k));
        if [ids, queue, frames]
            .iter()
            .any(|a| a.len() != submits.len())
        {
            return out;
        }
        let mut wanted = Quick::<u64, Vec<Value>>::default();
        for (i, &id) in ids.iter().enumerate() {
            for &list in submits.list(i) {
                if lists.contains(&list) {
                    out.lists
                        .entry(list)
                        .and_modify(|previous| {
                            if *previous != Some(id) {
                                *previous = None;
                            }
                        })
                        .or_insert(Some(id));
                }
            }
        }
        for &id in out.lists.values().flatten() {
            wanted.entry(id).or_default();
        }
        let windows = windows(r);
        let mut jobs = Quick::<u32, Vec<Job>>::default();
        // A driver may split one host delivery or defer it to another thread.
        // Match only same-thread EXEC enqueues inside the measured call (#337).
        if !windows.is_empty() {
            scheduler::visit(r, |job| {
                if job.stream != u32::MAX
                    && blocked::nouveau_ioctl(r, job.ioctl) == Some("NOUVEAU_EXEC")
                {
                    jobs.entry(job.stream).or_default().push(job);
                }
            });
            for stream in jobs.values_mut() {
                stream.sort_unstable_by_key(|j| j.queued);
            }
        }
        let mut deliveries = Quick::default();
        for (i, &id) in ids.iter().enumerate() {
            let Some(&Some(w)) = windows.get(&id) else {
                continue;
            };
            if w.stream != submits.stream[i] {
                continue;
            }
            let stream = jobs.get(&w.stream).map_or(&[][..], Vec::as_slice);
            let matched = &stream[stream.partition_point(|j| j.queued < w.began)
                ..stream.partition_point(|j| j.queued < w.ended)];
            for job in matched {
                let key = (job.context, job.seqno, job.queued);
                if job.context != 0 && fences.contains(&key) {
                    out.fences.entry(key).or_default().push(id);
                    wanted.entry(id).or_default();
                }
            }
            if wanted.contains_key(&id) {
                let exec: Vec<_> = matched
                    .iter()
                    .map(|j| {
                        json!({
                            "context":j.context,"sequence":j.seqno,"queued_ns":j.queued,
                            "dispatch_ns":j.ran,"completed_ns":j.done
                        })
                    })
                    .collect();
                deliveries.insert(
                    id,
                    json!({"began_ns":w.began,"ended_ns":w.ended,
                    "batch_index":w.slot,"batches":w.size,"exec_jobs":exec}),
                );
            }
        }
        if wanted.is_empty() {
            return out;
        }
        let error = dependencies::trace(r, &mut wanted).err();
        for (i, &id) in ids.iter().enumerate() {
            if let Some(waits) = wanted.remove(&id) {
                let stream = submits.stream[i];
                out.batches.insert(id,json!({"submit":id,"recorded_ns":submits.t[i],"stream":stream,
                    "thread":r.thread(stream),"queue":queue[i],"frame":frames[i],
                    "delivery":deliveries.remove(&id),"waits":error.is_none().then_some(waits),"waits_unavailable":error}));
            }
        }
        out
    }

    pub fn submission(&self, list: u64) -> Option<&Value> {
        self.batches.get(&self.lists.get(&list).copied().flatten()?)
    }

    pub fn candidates(&self, job: Job) -> Vec<&Value> {
        self.fences
            .get(&(job.context, job.seqno, job.queued))
            .into_iter()
            .flatten()
            .filter_map(|id| self.batches.get(id))
            .collect()
    }
}
