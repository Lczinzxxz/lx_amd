mod diagnosis;
use diagnosis::{Creations, Diagnosis};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

use serde_json::json;

use super::{By, Causes, Command, CommandReport, command_counts, key};
use crate::read::frame::Present;
use crate::read::holds::{self, Role};
use crate::read::integrity;
use crate::read::path::{self, Class, Part, Reason, Seg, Timeline};
use crate::read::scheduler::{self, Job};
use crate::read::text::ms;
use crate::read::{FrameTime, Recording, picture};

fn millis(ns: u64) -> f64 {
    ns as f64 / 1e6
}

fn category(part: Part, roles: &[Role]) -> &'static str {
    match part {
        Part::Run(stream) => match roles.get(stream as usize) {
            Some(Role::Simulation) => "simulation",
            Some(Role::Recording) => "list recording",
            Some(Role::Submission) => "submission",
            Some(Role::Ours) => "runtime",
            _ => "other CPU",
        },
        Part::Preempted(_) | Part::Latency(_) => "CPU scheduling",
        Part::Card(_) => "GPU job",
        Part::CardHeld(_) => "GPU job gap",
        Part::Unobserved | Part::Blocked(_, Reason::Unknown) => "unknown",
        Part::Blocked(_, reason) => match path::class(reason) {
            Class::Card => "GPU wait",
            Class::Timer => "timer",
            Class::Display => "display or poll",
            Class::Io => "I/O",
            Class::Lock | Class::Signal => "unresolved synchronization",
            Class::Kernel => "kernel call",
        },
    }
}

struct Candidate {
    command: Command,
    overlap: u64,
    on_path: u64,
}

#[derive(Default)]
struct Schedule {
    jobs: usize,
    queued: Vec<(u64, u64)>,
    pending: Vec<(u64, u64)>,
    longest: Option<(u64, Job)>,
}

impl Schedule {
    fn observe(&mut self, job: Job, frame: FrameTime) {
        let start = job.queued.max(frame.at);
        let end = job.done.min(frame.at + frame.took);
        if start >= end {
            return;
        }
        self.jobs += 1;
        if start < job.ran {
            self.queued.push((start, job.ran.min(end)));
        }
        if job.ran < end {
            self.pending.push((job.ran.max(start), end));
        }
        if self.longest.is_none_or(|(time, _)| end - start > time) {
            self.longest = Some((end - start, job));
        }
    }

    fn summary(self, recording: &Recording) -> Option<(u64, u64, String, Job)> {
        let (_, job) = self.longest?;
        let label = job.source(recording);
        let duration = |spans| path::merged(spans).iter().map(|(a, b)| b - a).sum();
        Some((duration(self.queued), duration(self.pending), label, job))
    }
}

fn schedules(recording: &Recording, slow: &mut [Slow]) {
    scheduler::visit(recording, |job| {
        let first = slow.partition_point(|row| row.frame.at + row.frame.took <= job.queued);
        for row in slow[first..]
            .iter_mut()
            .take_while(|row| row.frame.at < job.done)
        {
            row.schedule.observe(job, row.frame);
        }
    });
}

struct Slow {
    diagnosis: Diagnosis,
    schedule: Schedule,
    frame: FrameTime,
    mode: &'static str,
    parts: BTreeMap<&'static str, u64>,
    detail: String,
    running: Vec<(u64, u64, u32)>,
    hot: Option<(u32, u64)>,
    waits: Vec<(u64, u64)>,
    stamped: Vec<(u64, u64)>,
    best: Option<Candidate>,
}

impl Slow {
    fn trace(
        recording: &Recording,
        frame: FrameTime,
        roles: &[Role],
        segments: &[Seg],
        calls: &Creations,
    ) -> Self {
        let mode = crate::read::investigation::mode(recording, frame.frame);
        let mut parts = BTreeMap::new();
        let mut running = Vec::new();
        let mut waits = Vec::new();
        let mut by_part = std::collections::HashMap::new();
        for seg in segments {
            let time = seg.to - seg.from;
            *parts.entry(category(seg.part, roles)).or_default() += time;
            *by_part.entry(seg.part).or_insert(0_u64) += time;
            match seg.part {
                Part::Run(stream) => running.push((seg.from, seg.to, stream)),
                Part::Card(_) => waits.push((seg.from, seg.to)),
                Part::Blocked(_, reason) if path::class(reason) == Class::Card => {
                    waits.push((seg.from, seg.to))
                }
                _ => {}
            }
        }
        if parts.is_empty() {
            parts.insert("unknown", frame.took);
        }
        let (&leading, _) = parts.iter().max_by_key(|(_, n)| *n).unwrap();
        let detail = segments
            .iter()
            .filter(|s| category(s.part, roles) == leading)
            .max_by_key(|s| by_part[&s.part])
            .map_or_else(String::new, |seg| match seg.part {
                Part::Run(stream) | Part::Preempted(stream) | Part::Latency(stream) => {
                    recording.named(stream)
                }
                Part::Unobserved => "no scheduling data".to_owned(),
                Part::Blocked(_, Reason::Unknown) => String::new(),
                Part::Blocked(_, reason) => path::label(recording, reason),
                Part::Card(_) | Part::CardHeld(_) => String::new(),
            });
        running.reverse();
        waits.reverse();
        Self {
            diagnosis: Diagnosis::trace(recording, frame, mode, segments, roles, calls),
            schedule: Schedule::default(),
            frame,
            mode,
            parts,
            detail,
            running,
            hot: None,
            waits,
            stamped: Vec::new(),
            best: None,
        }
    }

    fn leading(&self) -> (&'static str, u64) {
        let (&name, &time) = self.parts.iter().max_by_key(|(_, time)| *time).unwrap();
        (name, time)
    }

    fn likely(&self) -> &'static str {
        let (name, time) = self.leading();
        if time > self.frame.took / 2 {
            name
        } else {
            "mixed"
        }
    }

    fn observe(&mut self, command: &Command) {
        let begin = command.began.max(self.frame.at);
        let end = command.ended.min(self.frame.at + self.frame.took);
        if begin >= end {
            return;
        }
        self.stamped.push((begin, end));
        let overlap = end - begin;
        let on_path = path::overlap(&self.waits, begin, end);
        if self
            .best
            .as_ref()
            .is_none_or(|old| (on_path, overlap) > (old.on_path, old.overlap))
        {
            self.best = Some(Candidate {
                command: *command,
                overlap,
                on_path,
            });
        }
    }
}

fn correlate(
    recording: &Recording,
    inside: &[FrameTime],
    budget: u64,
) -> Result<Vec<Slow>, String> {
    let slow: Vec<_> = inside.iter().copied().filter(|f| f.took > budget).collect();
    let (Some(first), Some(last)) = (slow.first(), slow.last()) else {
        return Ok(Vec::new());
    };
    let calls = Creations::load(recording)?;
    let (from, to) = (first.at, last.at + last.took);
    recording.only(from, to);
    let roles = holds::roles(recording, inside[0].frame, inside[inside.len() - 1].frame);
    let timeline = Timeline::load(recording, from, to);
    let root = recording.frame_stream();
    let (mut segments, mut waits) = (Vec::new(), Vec::new());
    let mut rows: Vec<_> = slow
        .into_iter()
        .map(|frame| {
            segments.clear();
            waits.clear();
            if let Some(stream) = root {
                timeline.follow(
                    recording,
                    stream,
                    frame.at,
                    frame.at + frame.took,
                    &mut segments,
                    &mut waits,
                );
            }
            Slow::trace(recording, frame, &roles, &segments, &calls)
        })
        .collect();
    drop(timeline);
    let notices = integrity::Notices::load(recording, from, to);
    for row in &mut rows {
        row.diagnosis.loss(notices.during(row.frame));
    }
    schedules(recording, &mut rows);
    let symbols = recording.symbols();
    let samples = recording.sampled_by(from, to, |at, stream, path| {
        let index = rows
            .partition_point(|row| row.frame.at <= at)
            .checked_sub(1)?;
        let runs = &rows[index].running;
        let &(begin, _, owner) = runs.get(runs.partition_point(|&(_, end, _)| end <= at))?;
        if owner != stream || begin > at {
            return None;
        }
        Some((index, *symbols.path_function.get(path as usize)?))
    });
    for ((index, function), count) in samples {
        let hot = &mut rows[index].hot;
        if hot.is_none_or(|(old, n)| (count, Reverse(function)) > (n, Reverse(old))) {
            *hot = Some((function, count));
        }
    }
    // A submitted list can execute several frames later (#337). Join calibrated intervals, not frame numbers.
    recording.card().commands(recording, from, to, |cmd| {
        let first = rows.partition_point(|row| row.frame.at + row.frame.took <= cmd.began);
        for row in rows[first..]
            .iter_mut()
            .take_while(|row| row.frame.at < cmd.ended)
        {
            row.observe(cmd);
        }
    });
    Ok(rows)
}

fn leads(
    recording: &Recording,
    rows: &[Slow],
    budget: u64,
) -> Vec<(&'static str, String, usize, u64)> {
    let mut groups = BTreeMap::new();
    if rows.is_empty() {
        return Vec::new();
    }
    let causes = Causes::new(recording);
    for row in rows {
        let cause = row.likely();
        let name = match cause {
            "GPU wait" | "GPU job" if row.mode == "stamped" => {
                let Some(best) = &row.best else { continue };
                if best.on_path <= budget
                    || recording.steady_stamps(best.command.frame) != Some(true)
                {
                    continue;
                }
                key(&causes, recording.card(), &best.command, By::Shader)
            }
            "list recording" | "simulation" | "submission" | "runtime" | "other CPU" => {
                let Some((id, _)) = row.hot else { continue };
                recording.symbols().short(id)
            }
            _ => continue,
        };
        let entry = groups.entry((cause, name)).or_insert((0, row.frame.frame));
        entry.0 += 1;
    }
    let mut leads: Vec<_> = groups
        .into_iter()
        .map(|((cause, name), (n, frame))| (cause, name, n, frame))
        .collect();
    leads.sort_by_key(|(_, _, count, _)| Reverse(*count));
    leads
}

fn presents_for(presents: &[Present], frame: FrameTime) -> &[Present] {
    let start = presents.partition_point(|p| p.handed < frame.at);
    let end = presents.partition_point(|p| p.handed < frame.at + frame.took);
    &presents[start..end]
}

pub fn report(
    recording: &Recording,
    ask: &picture::Ask<'_>,
    budget_ms: f64,
) -> Result<String, String> {
    let budget = (budget_ms * 1e6).floor() as u64;
    if budget == 0 || budget == u64::MAX {
        return Err(
            "--budget-ms needs a finite, positive duration of at least one nanosecond".to_owned(),
        );
    }
    let stretch = picture::chosen(recording, ask.frames, ask.at)?;
    let inside = recording.frames_in(stretch.from, stretch.to);
    let mut rows = correlate(recording, inside, budget)?;
    rows.sort_by_key(|r| Reverse(r.frame.took));
    let total = rows.len();
    let mut summary = BTreeMap::new();
    let mut activities = BTreeMap::new();
    for row in &rows {
        *activities.entry(row.diagnosis.name).or_insert(0_u64) += 1;
        *summary.entry(row.likely()).or_insert(0_u64) += 1;
    }
    let kernel = recording
        .summary
        .get("kernel")
        .map(String::as_str)
        .unwrap_or("unknown");
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} · {total}/{} frames over {} ms · kernel {kernel}",
        stretch.name,
        inside.len(),
        millis(budget)
    );
    for (name, count) in &summary {
        let _ = write!(out, "{name} {count}  ");
    }
    if total > 0 {
        out.push('\n');
    }
    let quality = integrity::report(recording, &mut out);
    let _ = writeln!(out, "{}", diagnosis::METHOD);
    let leads = leads(recording, &rows, budget);
    if !ask.json {
        if !leads.is_empty() {
            let _ = writeln!(
                out,
                "\nTop CPU samples and GPU intervals overlapping more than the budget on the GPU path in steady stamped frames"
            );
            for (cause, name, count, frame) in leads.iter().take(ask.limit.min(5)) {
                let _ = writeln!(out, "  {cause} · {name} · {count} frames · worst {frame}");
            }
        }
        rows.truncate(ask.limit);
    }
    let mut results = Vec::new();
    if !rows.is_empty() {
        let card = recording.card();
        let queries = recording.query_stamps();
        let wanted: HashSet<_> = rows
            .iter()
            .filter_map(|row| row.best.as_ref().map(|b| (b.command.list, b.command.index)))
            .collect();
        let chains = super::chain::Chains::load(
            recording,
            wanted.iter().map(|&(list, _)| list).collect(),
            rows.iter()
                .filter_map(|row| {
                    row.schedule
                        .longest
                        .map(|(_, job)| (job.context, job.seqno, job.queued))
                })
                .collect(),
        );
        let counts = if ask.json && !wanted.is_empty() {
            command_counts(recording, |list, index| wanted.contains(&(list, index)))
        } else {
            Default::default()
        };
        let causes = Causes::new(recording);
        let report = CommandReport {
            card,
            causes: &causes,
            counted: &counts,
            queries,
        };
        let (mut presents, _) = recording.presents(stretch.from, stretch.to);
        presents.sort_by_key(|p| p.handed);
        let _ = writeln!(
            out,
            "\nA likely cause covers over half the dependency path. GPU timestamps show overlap. Sampling can affect the next two frames (deep+1 and deep+2)."
        );
        for row in rows {
            let frame = row.frame;
            let (leading, time) = row.leading();
            let likely = row.likely();
            let intervals = path::merged(row.stamped);
            let coverage: u64 = intervals.iter().map(|&(a, b)| b - a).sum();
            let overlap: u64 = row
                .waits
                .iter()
                .map(|&(a, b)| path::overlap(&intervals, a, b))
                .sum();
            let presents = presents_for(&presents, frame);
            let jobs = row.schedule.jobs;
            let schedule = row.schedule.summary(recording);
            let hot = row
                .hot
                .map(|(id, count)| (recording.symbols().short(id), count));
            if ask.json {
                let candidate = row.best.map(|best| {
                    let cmd = &best.command;
                    let list = card.lists.get(&cmd.list);
                    let mut data = report.json(cmd);
                    data["recorded_frame"] = json!(list.map(|l| l.frame));
                    data["submitted_frame"] = json!(list.and_then(|l| l.submitted).map(|s| s.0));
                    data["submission"] = json!(chains.submission(cmd.list));
                    data["frame_overlap_ms"] = json!(millis(best.overlap));
                    data["gpu_path_overlap_ms"] = json!(millis(best.on_path));
                    data
                });
                results.push(json!({
                    "frame": frame.frame, "at_ns": frame.at, "ms": millis(frame.took), "over_ms": millis(frame.took - budget),
                    "diagnosis":row.diagnosis.json(frame),
                    "mode": row.mode, "likely_cause": likely, "leading": leading, "detail": row.detail,
                    "path_ms": row.parts.iter().map(|(name, n)| (*name, millis(*n))).collect::<BTreeMap<_,_>>(),
                    "hot_cpu": hot.map(|(name, count)| json!({"function": name, "samples": count})),
                    "gpu_stamp_ms": (!intervals.is_empty()).then(|| millis(coverage)),
                    "gpu_path_stamped_ms": (!intervals.is_empty()).then(|| millis(overlap)),
                    "gpu_command": candidate,
                    "delivery_candidates":schedule.as_ref().map(|(_,_,_,job)|chains.candidates(*job)),
                    "scheduler": schedule.map(|(queued, pending, label, job)| json!({
                        "jobs": jobs, "queue_overlap_ms": millis(queued),
                        "dispatch_to_completion_overlap_ms": millis(pending),
                        "longest_overlap": {
                            "source": label, "context": job.context, "sequence": job.seqno,
                            "queued_ns": job.queued, "dispatch_ns": job.ran, "completed_ns": job.done,
                        }
                    })),
                    "presents": presents.iter().map(|p| json!({
                        "id": p.id, "handed_ms": millis(p.handed - frame.at),
                        "outcome": p.settled.and_then(|(_, step)| step.outcome()),
                        "settled_ms": p.settled.map(|(at, _)| millis(at.saturating_sub(p.handed))),
                    })).collect::<Vec<_>>(),
                }));
            } else {
                let prefix = if likely == "mixed" {
                    "mixed, largest "
                } else {
                    ""
                };
                let _ = writeln!(
                    out,
                    "{}  {} ms  {}  {prefix}{leading} {} ms  {}",
                    frame.frame,
                    ms(frame.took),
                    row.mode,
                    ms(time),
                    row.detail
                );
                let d = &row.diagnosis;
                let _ = write!(out, "  {} confidence · {}", d.confidence, d.name);
                for &(label, t) in d.ranked.iter().take(3) {
                    let _ = write!(out, " · {label} {} ms", ms(t));
                }
                for why in &d.caveats {
                    let _ = write!(out, " · {why}");
                }
                out.push('\n');
                if let Some((name, count)) = hot {
                    let _ = writeln!(out, "  CPU on path: {name} ×{count} samples");
                }
                if let Some(best) = row.best {
                    let cmd = &best.command;
                    let name = key(&causes, card, cmd, By::Shader);
                    let sent = card
                        .lists
                        .get(&cmd.list)
                        .and_then(|l| l.submitted)
                        .map_or_else(|| "?".to_owned(), |s| s.0.to_string());
                    let _ = writeln!(
                        out,
                        "  GPU stamps {} ms, {} on GPU path · {name} {} ms in frame, {} on path · submitted {sent}, list {} index {}",
                        ms(coverage),
                        ms(overlap),
                        ms(best.overlap),
                        ms(best.on_path),
                        cmd.list,
                        cmd.index
                    );
                    if let Some(submit) = chains.submission(cmd.list) {
                        let waits = submit["waits"]
                            .as_array()
                            .map_or_else(|| "unknown".to_owned(), |v| v.len().to_string());
                        let _ = writeln!(
                            out,
                            "    state {} · submit {} · queue {} · {} · {waits} waits",
                            cmd.state,
                            submit["submit"],
                            submit["queue"],
                            submit["thread"].as_str().unwrap_or("?")
                        );
                    }
                }
                if let Some((queued, pending, label, job)) = schedule {
                    let _ = writeln!(
                        out,
                        "  DRM overlap: {} jobs, {} ms queued, {} ms awaiting completion · {label} fence {}/{}",
                        jobs,
                        ms(queued),
                        ms(pending),
                        job.context,
                        job.seqno
                    );
                    for batch in chains.candidates(job) {
                        let _ = writeln!(
                            out,
                            "    same-thread delivery · submit {} · frame {} · {} batches in call",
                            batch["submit"], batch["frame"], batch["delivery"]["batches"]
                        );
                    }
                }
                for p in presents {
                    if let Some((at, step)) = p.settled {
                        let _ = writeln!(
                            out,
                            "  present {} {} after {} ms",
                            p.id,
                            step.outcome().unwrap_or("?"),
                            ms(at.saturating_sub(p.handed))
                        );
                    }
                }
            }
        }
    }
    let lost = recording.fact("lost_switches");
    let events = recording.fact("lost_events");
    if ask.json {
        let value = json!({
            "stretch": stretch.name, "frames": inside.len(), "budget_ms": millis(budget), "slow_frames": total,
            "leads": leads.iter().map(|(cause, name, count, worst)| json!({
                "cause": cause, "name": name, "frames": count, "worst_frame": worst,
                "evidence": if cause.starts_with("GPU") { "steady stamped command over budget on GPU path" } else { "top CPU sample on path" },
            })).collect::<Vec<_>>(),
            "correlation":"Submission IDs follow unique list records. Delivery candidates share the longest overlapping EXEC job's thread and enqueue interval. A batch or command need not own that job.",
            "integrity":quality,"diagnosis_method":diagnosis::METHOD,"activities":activities,
            "causes": summary, "kernel": kernel, "lost_switches": lost, "lost_events": events, "rows": results,
        });
        return Ok(format!("{value}\n"));
    }
    if lost > 0 || events > 0 {
        let _ = writeln!(
            out,
            "Lost {lost} switches and {events} events in the recording. Paths may be incomplete."
        );
    }
    if total > ask.limit {
        let _ = writeln!(
            out,
            "{} more frames. Use --json for all.",
            total - ask.limit
        );
    }
    Ok(out)
}
