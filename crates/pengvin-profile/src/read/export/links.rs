use super::{FRAMES, INSTANT, SUBMIT_FLOW, THREADS, Trace, annotation};
use crate::read::{Quick, Recording, blocked, dependencies, gpu::chain, scheduler};
use std::io;

const CALL_TRACK: u64 = 1 << 32;
const JOB_TRACK: u64 = 1 << 33;
const WAIT_FLOW: u64 = 1 << 42;
const JOB_FLOW: u64 = 1 << 43;
const CALL_FLOW: u64 = 1 << 44;

struct Batch {
    at: u64,
    queue: u64,
    stream: u32,
    lists: Vec<u64>,
    waits: Vec<dependencies::Wait>,
    signals: Vec<u64>,
    incoming: Vec<u64>,
}

#[derive(Default)]
struct Call {
    queue: u64,
    count: u64,
}

pub(super) fn emit(
    r: &Recording,
    trace: &mut Trace<'_>,
    from: u64,
    to: u64,
) -> io::Result<Quick<u64, u64>> {
    let mut batches = Quick::default();
    let mut calls = std::collections::BTreeMap::new();
    if let Some(rows) = r.table_unsorted("submits") {
        let windows = chain::windows(r);
        let ids = r.column("submits", &rows, "id");
        let queues = r.column("submits", &rows, "queue");
        for (i, (&id, &queue)) in ids.iter().zip(queues).enumerate() {
            let stream = rows.stream[i];
            let mut at = rows.t[i];
            if let Some(&Some(w)) = windows.get(&id)
                && w.stream == stream
            {
                if w.ended <= from || w.began >= to {
                    continue;
                }
                let call = calls
                    .entry((stream, w.began, w.ended))
                    .or_insert_with(Call::default);
                call.queue = queue;
                call.count = w.size;
                at = w.began;
            }
            if !(from..to).contains(&at) {
                continue;
            }
            let b = batches.entry(id).or_insert_with(|| Batch {
                at,
                queue,
                stream,
                lists: Vec::new(),
                waits: Vec::new(),
                signals: Vec::new(),
                incoming: Vec::new(),
            });
            b.lists.extend_from_slice(rows.list(i));
        }
    }
    let mut next = WAIT_FLOW;
    if !batches.is_empty() && r.facts.contains_key("semaphores") {
        // Unresolved waits stay visible. A wait-before-signal is legal but must not
        // draw a backwards flow between host timestamps (dependencies::resolve).
        if let Err(why) = dependencies::visit(r, |wait| {
            let Some(consumer) = batches.get(&wait.consumer) else {
                return;
            };
            let at = consumer.at;
            if let Some(id) = wait.producer
                && let Some(producer) = batches.get_mut(&id)
                && producer.at < at
            {
                next += 1;
                producer.signals.push(next);
                batches.get_mut(&wait.consumer).unwrap().incoming.push(next);
            }
            batches.get_mut(&wait.consumer).unwrap().waits.push(wait);
        }) {
            trace.event(
                from,
                INSTANT,
                FRAMES,
                Some(&format!("Semaphore links unavailable · {why}")),
                |_| {},
            )?;
        }
    }
    let mut jobs = Vec::new();
    scheduler::visit(r, |job| {
        if job.done >= from && job.queued < to {
            jobs.push(job);
        }
    });
    jobs.sort_unstable_by_key(|j| (j.queued, j.stream, j.context, j.seqno));
    let mut by_thread = Quick::<u32, Vec<(u64, u64, usize)>>::default();
    for (i, &(stream, begin, end)) in calls.keys().enumerate() {
        by_thread.entry(stream).or_default().push((begin, end, i));
    }
    let mut links = Quick::<usize, Vec<u64>>::default();
    for (n, job) in jobs.iter().enumerate() {
        if job.queued < from || blocked::nouveau_ioctl(r, job.ioctl) != Some("NOUVEAU_EXEC") {
            continue;
        }
        let Some(spans) = by_thread.get(&job.stream) else {
            continue;
        };
        let end = spans.partition_point(|&(a, _, _)| a <= job.queued);
        if let Some(&(a, b, i)) = spans[..end].last()
            && a >= from
            && job.queued < b
        {
            links.entry(i).or_default().push(JOB_FLOW + 3 * n as u64);
        }
    }
    let mut sent = Quick::default();
    let mut batches: Vec<_> = batches.into_iter().collect();
    batches.sort_unstable_by_key(|(id, b)| (b.at, *id));
    for (id, b) in batches {
        trace.event(
            b.at,
            INSTANT,
            THREADS + u64::from(b.stream),
            Some("submit"),
            |mark| {
                annotation(mark, "submit", id);
                annotation(mark, "queue", b.queue);
                for list in b.lists {
                    sent.insert(list, b.at);
                    mark.fixed(47, SUBMIT_FLOW | list);
                }
                for flow in b.signals {
                    mark.fixed(47, flow);
                }
                for flow in b.incoming {
                    mark.fixed(48, flow);
                }
                for wait in b.waits {
                    mark.nested(4, |note| {
                        note.text(10, "semaphore wait").text(
                            6,
                            &format!(
                                "{:#x} = {} · {}{}",
                                wait.semaphore,
                                wait.value,
                                wait.status,
                                wait.producer
                                    .map_or_else(String::new, |id| format!(" · submit {id}"))
                            ),
                        );
                    });
                }
            },
        )?;
    }
    let mut tracks = Quick::default();
    for (i, ((stream, a, b), call)) in calls.into_iter().enumerate() {
        let track = CALL_TRACK + u64::from(stream);
        if tracks.insert(stream, ()).is_none() {
            trace.track(
                track,
                Some(FRAMES),
                &format!("Queue calls · {} ({stream})", r.thread(stream)),
                |_| {},
            )?;
        }
        let flow = CALL_FLOW + i as u64;
        if a >= from {
            trace.event(
                a,
                INSTANT,
                THREADS + u64::from(stream),
                Some("queue call"),
                |e| {
                    e.fixed(47, flow);
                },
            )?;
        }
        trace.slice(a.max(from), b.min(to), track, "Queue delivery", |e| {
            annotation(e, "queue", call.queue);
            annotation(e, "batches", call.count);
            if a >= from {
                e.fixed(48, flow);
            }
            if let Some(matches) = links.get(&i) {
                annotation(e, "same-thread EXEC candidates", matches.len() as u64);
                for &id in matches {
                    e.fixed(47, id);
                }
            }
        })?;
    }
    let linked: std::collections::HashSet<_> = links.into_values().flatten().collect();
    let mut rings = Quick::default();
    for (n, job) in jobs.into_iter().enumerate() {
        let next = JOB_TRACK + 3 * rings.len() as u64;
        let base = *rings.entry(job.context).or_insert(next);
        if base == next {
            for (offset, phase) in ["queued", "dispatched", "fence"].into_iter().enumerate() {
                trace.track(
                    base + offset as u64,
                    Some(FRAMES),
                    &format!("DRM {} · {phase}", job.context),
                    |_| {},
                )?;
            }
        }
        let id = JOB_FLOW + 3 * n as u64;
        let times = [job.queued, job.ran, job.done];
        let name = job.source(r);
        for (i, &t) in times.iter().enumerate() {
            if !(from..to).contains(&t) {
                continue;
            }
            trace.event(t, INSTANT, base + i as u64, Some(&name), |e| {
                annotation(e, "context", job.context);
                annotation(e, "sequence", job.seqno);
                annotation(e, "stream", u64::from(job.stream));
                annotation(e, "queue delay (ns)", job.ran - job.queued);
                annotation(e, "dispatch to fence (ns)", job.done - job.ran);
                if (i > 0 && times[i - 1] >= from) || (i == 0 && linked.contains(&id)) {
                    e.fixed(48, id + i as u64);
                }
                if i < 2 && times[i + 1] < to {
                    e.fixed(47, id + i as u64 + 1);
                }
            })?;
        }
    }
    Ok(sent)
}
