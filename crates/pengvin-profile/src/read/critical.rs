use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::Write;

use serde_json::{Value, json};

use super::holds::{self, Role};
use super::path::{self, Class, NOBODY, Part, Reason, State, Timeline};
use super::text::ms;
use super::{FrameTime, Recording, picture};

const NOTES: &str = "The path follows the frame thread back through observed wakeups and wait holders. Running, scheduling, GPU wait, terminal lock, other blocked and unknown time partition the frame. Inclusive waits can overlap that work. Function samples show where a thread ran. A waker need not own the lock.";

#[derive(Default)]
struct Path {
    running: u64,
    preempted: u64,
    wake_delay: u64,
    longest_scheduling: Option<(u64, u64, u32, &'static str)>,
    worker_run: Option<path::Seg>,
    gpu: u64,
    lock: u64,
    blocked: u64,
    unknown: u64,
    lock_dependency: u64,
    terminal: Option<(u64, u32, Reason)>,
    threads: BTreeMap<u32, u64>,
    runs: Vec<(u64, u64, u32)>,
    samples: Vec<(u64, u32, u32)>,
    waits: Vec<Wait>,
}

struct Wait {
    stream: u32,
    start: u64,
    end: u64,
    reason: Reason,
    holder: Option<u32>,
    wake: Option<(u32, u64)>,
}

fn role(roles: &[Role], stream: u32) -> &'static str {
    roles
        .get(stream as usize)
        .copied()
        .unwrap_or(Role::Other)
        .side()
}

impl Wait {
    fn handoff(&self) -> bool {
        matches!(path::class(self.reason), Class::Lock | Class::Signal)
            && (self.holder.is_some()
                || self
                    .wake
                    .is_some_and(|(who, _)| who != NOBODY && who != self.stream))
    }

    fn json(&self, r: &Recording, roles: &[Role]) -> Value {
        let waker = self.wake.map(|w| w.0).filter(|&s| s != NOBODY);
        let holder = self.holder.and_then(|tid| r.stream_of(tid));
        json!({
            "stream":self.stream, "tid":r.tid(self.stream), "thread":r.named(self.stream), "role":role(roles,self.stream),
            "start_ns":self.start, "end_ns":self.end, "wait_ns":self.end-self.start,
            "reason": if self.reason == Reason::Unknown { "unknown".to_owned() } else { path::label(r,self.reason) },
            "holder_tid":self.holder,"holder_stream":holder,"holder":holder.map(|s| r.named(s)),
            "holder_role":holder.map(|s| role(roles,s)),
            "waker_stream":waker,"waker_tid":waker.map(|s| r.tid(s)),"waker":waker.map(|s| r.named(s)),
            "waker_role":waker.map(|s| role(roles,s)), "wake_ns":self.wake.map(|w| w.1),
        })
    }
}

impl Path {
    fn trace(r: &Recording, timeline: &Timeline, frame: FrameTime, root: u32) -> Self {
        let mut row = Self::default();
        let (mut segments, mut waits) = (Vec::new(), Vec::new());
        timeline.follow(
            r,
            root,
            frame.at,
            frame.at + frame.took,
            &mut segments,
            &mut waits,
        );
        for seg in segments.into_iter().rev() {
            let time = seg.to - seg.from;
            match seg.part {
                Part::Run(stream) => {
                    row.runs.push((seg.from, seg.to, stream));
                    row.running += time;
                    if seg.depth > 0 && row.worker_run.is_none_or(|old| time > old.to - old.from) {
                        row.worker_run = Some(seg);
                    }
                    *row.threads.entry(stream).or_default() += time;
                }
                Part::Preempted(stream) | Part::Latency(stream) => {
                    let what = if matches!(seg.part, Part::Preempted(_)) {
                        row.preempted += time;
                        "preempted"
                    } else {
                        row.wake_delay += time;
                        "resume delay"
                    };
                    if row
                        .longest_scheduling
                        .is_none_or(|(start, end, ..)| time > end - start)
                    {
                        row.longest_scheduling = Some((seg.from, seg.to, stream, what));
                    }
                }
                Part::Card(_) | Part::CardHeld(_) => row.gpu += time,
                Part::Unobserved | Part::Blocked(_, Reason::Unknown) => row.unknown += time,
                Part::Blocked(stream, reason) => {
                    match path::class(reason) {
                        Class::Lock => row.lock += time,
                        Class::Card => row.gpu += time,
                        _ => row.blocked += time,
                    }
                    if row.terminal.is_none_or(|(ns, ..)| time > ns) {
                        row.terminal = Some((time, stream, reason));
                    }
                }
            }
        }
        let mut locks = Vec::new();
        for (stream, start, end) in waits {
            // Timeline::follow clips nested waits to their parent's interval. Resolve the
            // original switch-out before looking up its wait site and recorded holder.
            let State::Off { since, .. } = timeline.state(stream, end) else {
                continue;
            };
            let (reason, holder) = timeline.reason(stream, since, end);
            if path::class(reason) == Class::Lock {
                locks.push((start, end));
            }
            row.waits.push(Wait {
                stream,
                start,
                end,
                reason,
                holder: (holder != 0).then_some(holder),
                wake: timeline
                    .woken(stream, since, end)
                    .filter(|&(_, at)| at >= start),
            });
        }
        row.lock_dependency = path::merged(locks)
            .iter()
            .map(|(start, end)| end - start)
            .sum();
        row.waits.sort_by_key(|wait| Reverse(wait.end - wait.start));
        row
    }

    fn json(mut self, r: &Recording, frame: FrameTime, root: u32, roles: &[Role]) -> Value {
        self.samples
            .sort_unstable_by_key(|&(count, stream, id)| (Reverse(count), stream, id));
        let symbols = r.symbols();
        let hot = self.samples.first().copied();
        let functions: Vec<_> = self.samples.iter().take(5).map(|&(samples, stream, id)| json!({
            "function":symbols.short(id), "module":symbols.module(id), "samples":samples,
            "stream":stream,"tid":r.tid(stream),"thread":r.named(stream),"role":role(roles,stream),
        })).collect();
        let mut threads: Vec<_> = self.threads.into_iter().collect();
        threads.sort_unstable_by_key(|&(stream, time)| (Reverse(time), stream));
        let worker = threads.iter().find(|&&(stream, _)| stream != root).copied();
        let mut by_role = BTreeMap::<_, u64>::new();
        for &(stream, time) in &threads {
            *by_role.entry(role(roles, stream)).or_default() += time;
        }
        let workers:Vec<_> = threads.iter().take(5).map(|&(stream,time)| {
            let function = self.samples.iter().find(|&&(_,s,_)|s == stream);
            json!({"stream":stream,"tid":r.tid(stream),"thread":r.named(stream),"role":role(roles,stream),
                "running_ns":time, "function":function.map(|&(_,_,id)|symbols.short(id)),
                "samples":function.map(|&(n,..)|n)})
        }).collect();
        let transitions: Vec<_> = self
            .waits
            .iter()
            .filter(|w| w.handoff())
            .take(3)
            .map(|w| w.json(r, roles))
            .collect();
        let worker_run = self.worker_run.and_then(|seg| {
            let Part::Run(stream) = seg.part else {
                return None;
            };
            Some(json!({
                "stream":stream,"thread":r.named(stream),"role":role(roles,stream),
                "start_ns":seg.from,"end_ns":seg.to,"running_ns":seg.to-seg.from,"depth":seg.depth,
                "via":(seg.via != Reason::Unknown).then(||path::label(r,seg.via)),
                "first_thread":(seg.first < path::CARD).then(||r.named(seg.first))
            }))
        });
        let scheduling = self.longest_scheduling.map(|(start, end, stream, what)| {
            json!({
                "stream":stream,"thread":r.named(stream),"role":role(roles,stream),"reason":what,
                "start_ns":start,"end_ns":end,"took_ns":end-start,
            })
        });
        let known = self.unknown < frame.took;
        json!({
            "frame":frame.frame, "frame_ns":frame.took, "root_stream":root, "root_thread":r.named(root),
            "running_ns":known.then_some(self.running), "scheduling_ns":known.then_some(self.preempted+self.wake_delay),
            "preempted_ns":known.then_some(self.preempted),"resume_delay_ns":known.then_some(self.wake_delay),
            "longest_scheduling":scheduling,"longest_worker_run":worker_run,
            "gpu_wait_ns":known.then_some(self.gpu), "lock_ns":known.then_some(self.lock),
            "blocked_ns":known.then_some(self.blocked), "unknown_ns":self.unknown,
            "lock_dependency_ns":known.then_some(self.lock_dependency),
            "running_by_role_ns":by_role, "threads":workers,"top_worker":worker.map(|(s,_)|r.named(s)),
            "top_worker_ns":worker.map(|(_,ns)|ns), "top_worker_role":worker.map(|(s,_)|role(roles,s)),
            "hot_function":hot.map(|(_,_,id)|symbols.short(id)),"hot_samples":hot.map(|(n,..)|n),
            "hot_stream":hot.map(|(_,s,_)|s),"hot_role":hot.map(|(_,s,_)|role(roles,s)),
            "samples":self.samples.iter().map(|&(n,..)|n).sum::<u64>(),"functions":functions,
            "blocking_reason":self.terminal.map(|(_,_,reason)|path::label(r,reason)),
            "blocking_ns":self.terminal.map(|(ns,..)|ns), "blocking_stream":self.terminal.map(|(_,s,_)|s),
            "longest_wait":self.waits.first().map(|w|w.json(r,roles)),
            "longest_lock":self.waits.iter().find(|w|path::class(w.reason)==Class::Lock).map(|w|w.json(r,roles)),
            "handoffs":transitions,"wait_count":self.waits.len()
        })
    }
}

pub(crate) fn evidence(r: &Recording, frames: &[FrameTime]) -> Result<Vec<Value>, String> {
    let mut order: Vec<_> = (0..frames.len()).collect();
    order.sort_unstable_by_key(|&i| frames[i].at);
    let (Some(&first), Some(&last)) = (order.first(), order.last()) else {
        return Ok(Vec::new());
    };
    let from = frames[first].at;
    let to = frames[last]
        .at
        .checked_add(frames[last].took)
        .ok_or("frame end overflows the recording clock")?;
    if order.windows(2).any(|pair| {
        let a = frames[pair[0]];
        a.took > frames[pair[1]].at - a.at
    }) {
        return Err("overlapping frames cannot share a unique CPU sample".to_owned());
    }
    let root = r.frame_stream();
    let timeline = Timeline::load(r, from, to);
    let Some(root) = root.filter(|&s| {
        timeline
            .switches
            .get(s as usize)
            .is_some_and(|events| !events.is_empty())
    }) else {
        return Ok(frames.iter().map(|f|json!({
            "frame":f.frame,"frame_ns":f.took,"root_stream":root,"running_ns":null,"scheduling_ns":null,
            "blocked_ns":null,"gpu_wait_ns":null,"lock_ns":null,"unknown_ns":f.took,"lock_dependency_ns":null,
            "unavailable":"no frame thread with scheduling events"
        })).collect());
    };
    let roles = holds::roles(r, frames[first].frame, frames[last].frame);
    let mut paths: Vec<_> = frames
        .iter()
        .map(|&frame| Path::trace(r, &timeline, frame, root))
        .collect();
    drop(timeline);
    let symbols = r.symbols();
    // A worker can execute outside the submission dependency. As in gpu::slow::correlate,
    // only count a sample when its stream and timestamp both land on a running segment.
    let samples = r.sampled_by(from, to, |at, stream, stack| {
        if stack < 2 {
            return None;
        }
        let i = order[order
            .partition_point(|&i| frames[i].at <= at)
            .checked_sub(1)?];
        let runs = &paths[i].runs;
        let &(begin, _, owner) = runs.get(runs.partition_point(|&(_, end, _)| end <= at))?;
        if owner != stream || at < begin {
            return None;
        }
        let &id = symbols.path_function.get(stack as usize)?;
        symbols.functions.get(id as usize)?;
        Some((i, stream, id))
    });
    for ((i, stream, id), count) in samples {
        paths[i].samples.push((count, stream, id));
    }
    Ok(paths
        .into_iter()
        .zip(frames)
        .map(|(row, &frame)| row.json(r, frame, root, &roles))
        .collect())
}

pub fn report(r: &Recording, ask: &picture::Ask<'_>) -> Result<String, String> {
    let stretch = picture::chosen(r, ask.frames, ask.at)?;
    let inside = r.frames_in(stretch.from, stretch.to);
    let mut rows = evidence(r, inside)?;
    rows.sort_by_key(|row| Reverse(row["frame_ns"].as_u64()));
    let covered = rows
        .iter()
        .filter(|row| row["running_ns"].is_number())
        .count();
    rows.truncate(ask.limit);
    if ask.json {
        let value = json!({"where":stretch.name,"frames":inside.len(),"traced_frames":covered,"notes":NOTES,"rows":rows});
        return Ok(format!("{value}\n"));
    }
    let mut out = format!(
        "{} · {covered}/{} frames traced\n{NOTES}\n",
        stretch.name,
        inside.len()
    );
    for row in rows {
        let time = |key: &str| row[key].as_u64().map_or_else(|| "-".to_owned(), ms);
        let _ = writeln!(
            out,
            "frame {} · {} ms · CPU {} · scheduling {} · GPU wait {} · lock {} · other blocked {} · unknown {}",
            row["frame"],
            time("frame_ns"),
            time("running_ns"),
            time("scheduling_ns"),
            time("gpu_wait_ns"),
            time("lock_ns"),
            time("blocked_ns"),
            time("unknown_ns")
        );
        if let Some(function) = row["functions"][0]["function"].as_str() {
            let hot = &row["functions"][0];
            let _ = writeln!(
                out,
                "  {} · {} · {function} · {} samples",
                hot["thread"].as_str().unwrap_or("?"),
                hot["role"].as_str().unwrap_or("?"),
                hot["samples"]
            );
        }
        if let Some(worker) = row["top_worker"].as_str() {
            let _ = writeln!(
                out,
                "  worker {worker} · {} · {} ms running",
                row["top_worker_role"].as_str().unwrap_or("?"),
                time("top_worker_ns")
            );
        }
        let scheduling = &row["longest_scheduling"];
        if let Some(thread) = scheduling["thread"].as_str() {
            let _ = writeln!(
                out,
                "  {thread} · {} · {} ms",
                scheduling["reason"].as_str().unwrap_or("?"),
                ms(scheduling["took_ns"].as_u64().unwrap_or(0))
            );
        }
        if let Some(reason) = row["blocking_reason"].as_str() {
            let _ = writeln!(out, "  {reason} · {} ms", time("blocking_ns"));
        }
        if let Some(waits) = row["handoffs"].as_array() {
            for wait in waits {
                let name = |k: &str| wait[k].as_str().unwrap_or("-");
                let _ = writeln!(
                    out,
                    "  {} · {} ms · {} · holder {} · waker {}",
                    name("thread"),
                    ms(wait["wait_ns"].as_u64().unwrap_or(0)),
                    name("reason"),
                    name("holder"),
                    name("waker")
                );
            }
        }
    }
    Ok(out)
}
