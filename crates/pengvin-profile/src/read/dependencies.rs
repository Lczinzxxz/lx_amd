use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::Write;

use pengvin_probe::facts::QueueKind;
use serde_json::{Value, json};

use super::{Quick, Recording, picture};

#[derive(Clone, Copy)]
enum Source {
    Queue(usize),
    Host(u64, u64),
    Unified(u64, u64, u64),
}

#[derive(Default)]
struct Timeline {
    events: BTreeMap<(u64, u64), (u64, u64)>,
    signals: BTreeMap<(u64, u64, u64), Option<Source>>,
}

impl Timeline {
    fn lifetime(&self, handle: u64, at: u64) -> (u64, u64, u64) {
        self.events
            .range((handle, 0)..=(handle, at))
            .next_back()
            .map_or((0, 0, 0), |(&(_, began), &(op, initial))| {
                (began, op, initial)
            })
    }

    fn signal(&mut self, handle: u64, at: u64, value: u64, source: Source) {
        let (began, op, _) = self.lifetime(handle, at);
        if value > 0 && matches!(op, 0 | 2) {
            self.signals
                .entry((handle, began, value))
                .and_modify(|s| *s = None)
                .or_insert(Some(source));
        }
    }

    fn find(&self, handle: u64, at: u64, value: u64) -> (&'static str, Option<Source>) {
        let (began, op, initial) = self.lifetime(handle, at);
        match op {
            1 => return ("binary", None),
            2 if value <= initial => return ("initial", None),
            3 => return ("outside lifetime", None),
            0 | 2 => {}
            _ => return ("ambiguous lifetime", None),
        }
        if value == 0 {
            return ("zero", None);
        }
        // Vulkan timeline waits accept a greater value, but an absent exact signal could
        // also indicate a missed host operation. Keep the next recorded value as a candidate.
        match self
            .signals
            .range((handle, began, value)..=(handle, began, u64::MAX))
            .next()
        {
            None => ("missing", None),
            Some((_, None)) => ("ambiguous", None),
            Some((&(_, _, found), &Some(source))) => {
                let status = match (source, found == value) {
                    (Source::Unified(..), true) => "memory batch",
                    (Source::Unified(..), false) => "higher memory candidate",
                    (Source::Host(..), true) => "host",
                    (Source::Host(..), false) => "higher host candidate",
                    (Source::Queue(_), true) => "exact",
                    (Source::Queue(_), false) => "higher queue candidate",
                };
                (status, Some(source))
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Acquisition {
    returned: u64,
    swapchain: u64,
    image: u64,
    suboptimal: bool,
}

fn acquisitions(
    recording: &Recording,
    timeline: &Timeline,
    handles: &[u64],
    signals: &[u64],
    times: &[u64],
) -> Result<Quick<usize, Acquisition>, String> {
    #[derive(Clone, Copy)]
    enum Event {
        Acquire(Acquisition),
        Wait(usize),
        Signal,
    }

    let mut matched = Quick::default();
    let Some(rows) = recording
        .table_unsorted("swapchain acquires")
        .filter(|r| !r.is_empty())
    else {
        return Ok(matched);
    };
    let [sem, swapchain, image, suboptimal] = ["semaphore", "swapchain", "image", "suboptimal"]
        .map(|field| recording.column("swapchain acquires", &rows, field));
    if [sem, swapchain, image, suboptimal]
        .iter()
        .any(|column| column.len() != rows.len())
    {
        return Err("this recording lacks swapchain acquisition fields".to_owned());
    }
    let mut events = Quick::<u64, Vec<(u64, Event)>>::default();
    for i in 0..rows.len() {
        let acquire = Acquisition {
            returned: rows.t[i],
            swapchain: swapchain[i],
            image: image[i],
            suboptimal: suboptimal[i] != 0,
        };
        events
            .entry(sem[i])
            .or_default()
            .push((rows.t[i], Event::Acquire(acquire)));
    }
    // A binary wait consumes its signal even outside the selected frames. Queue
    // signals and tied timestamps break the link to vkAcquireNextImageKHR.
    for (i, &handle) in handles.iter().enumerate() {
        if let Some(history) = events.get_mut(&handle) {
            let event = if signals[i] == 0 {
                Event::Wait(i)
            } else {
                Event::Signal
            };
            history.push((times[i], event));
        }
    }
    for (handle, mut history) in events {
        history.sort_unstable_by_key(|&(at, _)| at);
        let mut pending = None;
        for group in history.chunk_by(|a, b| a.0 == b.0) {
            let prior = pending.take();
            let &[(at, event)] = group else { continue };
            let (began, kind, _) = timeline.lifetime(handle, at);
            if kind != 1 || at == began {
                continue;
            }
            match event {
                Event::Acquire(acquire) => pending = Some((began, acquire)),
                Event::Wait(i) => {
                    if let Some((created, acquire)) = prior
                        && created == began
                    {
                        matched.insert(i, acquire);
                    }
                }
                Event::Signal => {}
            }
        }
    }
    Ok(matched)
}

fn stages(mut mask: u64) -> String {
    if mask == 0 {
        return "none".into();
    }
    let mut names = Vec::new();
    for (bit, name) in [
        (0, "top"),
        (1, "indirect"),
        (2, "vertex input"),
        (3, "vertex"),
        (4, "tessellation control"),
        (5, "tessellation evaluation"),
        (6, "geometry"),
        (7, "fragment"),
        (8, "early tests"),
        (9, "late tests"),
        (10, "color output"),
        (11, "compute"),
        (12, "transfer"),
        (13, "bottom"),
        (14, "host"),
        (15, "all graphics"),
        (16, "all commands"),
        (17, "command preprocess"),
        (18, "conditional rendering"),
        (21, "task"),
        (22, "mesh"),
        (23, "ray tracing"),
        (25, "acceleration structure build"),
        (32, "copy"),
        (33, "resolve"),
        (34, "blit"),
        (35, "clear"),
        (36, "index input"),
        (37, "vertex attribute input"),
        (38, "pre-raster"),
    ] {
        if mask & (1u64 << bit) != 0 {
            names.push(name.to_owned());
            mask &= !(1u64 << bit);
        }
    }
    if mask != 0 {
        names.push(format!("{mask:#x}"));
    }
    names.join(" | ")
}

#[derive(Default)]
struct Counts {
    waits: usize,
    cross: usize,
    unresolved: usize,
}

const NOTES: &str = "Wait counts alone cannot establish stall time. Higher signal values are candidates. Host and swapchain timestamps mark successful returns. Acquisition does not timestamp GPU readiness. Observing a unified memory point identifies its timeline only, without identifying a producer or proving completion. Missing events can hide handle reuse, binary waits or host signals.";

pub fn report(recording: &Recording, ask: &picture::Ask<'_>) -> Result<String, String> {
    resolve(recording, Some(ask), &mut Quick::default(), None)
}

pub(super) fn trace(
    recording: &Recording,
    selected: &mut Quick<u64, Vec<Value>>,
) -> Result<(), String> {
    resolve(recording, None, selected, None).map(|_| ())
}

pub(super) struct Wait {
    pub consumer: u64,
    pub producer: Option<u64>,
    pub semaphore: u64,
    pub value: u64,
    pub status: &'static str,
}

pub(super) fn visit(recording: &Recording, mut observe: impl FnMut(Wait)) -> Result<(), String> {
    resolve(recording, None, &mut Quick::default(), Some(&mut observe)).map(|_| ())
}

fn resolve(
    recording: &Recording,
    ask: Option<&picture::Ask<'_>>,
    selected: &mut Quick<u64, Vec<Value>>,
    mut observe: Option<&mut dyn FnMut(Wait)>,
) -> Result<String, String> {
    let range = ask
        .map(|a| picture::chosen(recording, a.frames, a.at).map(|s| s.frames()))
        .transpose()?;
    let inside = |frame| range.is_none_or(|(first, last)| (first..=last).contains(&frame));
    let edges = recording
        .table_unsorted("semaphores")
        .filter(|rows| ask.is_none() || !rows.is_empty())
        .ok_or("this recording has no queue semaphore operations")?;
    let [submit, handle, value, mask, signal] =
        ["submit", "semaphore", "value", "stages", "signal"]
            .map(|field| recording.column("semaphores", &edges, field));
    if [submit, handle, value, mask, signal]
        .iter()
        .any(|column| column.len() != edges.len())
    {
        return Err("this recording lacks semaphore fields".to_owned());
    }
    let batches = recording
        .table_unsorted("submits")
        .ok_or("this recording has no queue submissions")?;
    let [ids, queue, frame] =
        ["id", "queue", "frame"].map(|field| recording.column("submits", &batches, field));
    if [ids, queue, frame]
        .iter()
        .any(|column| column.len() != batches.len())
    {
        return Err("this recording lacks submission fields".to_owned());
    }
    let index: Quick<_, _> = ids
        .iter()
        .copied()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    let mut queues = BTreeMap::new();
    if let Some(rows) = recording.table_unsorted("queues") {
        let [id, kind, family, slot] =
            ["id", "kind", "family", "index"].map(|field| recording.column("queues", &rows, field));
        if [id, kind, family, slot]
            .iter()
            .any(|column| column.len() != rows.len())
        {
            return Err("this recording lacks queue fields".to_owned());
        }
        for i in 0..rows.len() {
            let name = QueueKind::from_value(kind[i]).map_or("?", |kind| kind.name());
            queues.insert(
                id[i],
                format!("{name} {}:{} (q{})", family[i], slot[i], id[i]),
            );
        }
    }
    let name = |id: u64| queues.get(&id).cloned().unwrap_or_else(|| format!("q{id}"));

    let mut timeline = Timeline::default();
    let mut host_signals = 0;
    if let Some(rows) = recording.table_unsorted("semaphore events") {
        let [sem, op, point] = ["semaphore", "operation", "value"]
            .map(|field| recording.column("semaphore events", &rows, field));
        if [sem, op, point]
            .iter()
            .any(|column| column.len() != rows.len())
        {
            return Err("this recording lacks semaphore lifetime fields".to_owned());
        }
        for i in 0..rows.len() {
            if op[i] != 4 {
                timeline
                    .events
                    .entry((sem[i], rows.t[i]))
                    .and_modify(|e| *e = (u64::MAX, 0))
                    .or_insert((op[i], point[i]));
            }
        }
        for i in 0..rows.len() {
            if op[i] == 4 {
                timeline.signal(
                    sem[i],
                    rows.t[i],
                    point[i],
                    Source::Host(rows.t[i], point[i]),
                );
                host_signals += 1;
            }
        }
    }

    let mut observed = Quick::default();
    let mut inputs = Quick::<u64, Vec<(u64, u64, u64)>>::default();
    if let Some(rows) = recording.table_unsorted("unified points") {
        let [batch, sem, point, published] = ["batch", "semaphore", "value", "signal"]
            .map(|field| recording.column("unified points", &rows, field));
        if [batch, sem, point, published]
            .iter()
            .any(|column| column.len() != rows.len())
        {
            return Err("this recording lacks unified memory point fields".to_owned());
        }
        for i in 0..rows.len() {
            let at = rows.t[i];
            if batch[i] == 0 {
                let (began, _, _) = timeline.lifetime(sem[i], at);
                let first = observed.entry((sem[i], began, point[i])).or_insert(at);
                *first = at.min(*first);
            } else if published[i] != 0 {
                timeline.signal(
                    sem[i],
                    at,
                    point[i],
                    Source::Unified(batch[i], at, point[i]),
                );
            } else {
                inputs
                    .entry(batch[i])
                    .or_default()
                    .push((sem[i], point[i], at));
            }
        }
    }

    // vkQueueSubmit2 permits wait-before-signal. Resolve against the entire recording,
    // including producers outside the selected consumer frames.
    for i in 0..edges.len() {
        if signal[i] != 0 {
            timeline.signal(handle[i], edges.t[i], value[i], Source::Queue(i));
        }
    }
    let acquired = acquisitions(recording, &timeline, handle, signal, &edges.t)?;
    let mut totals = Counts::default();
    let mut statuses = BTreeMap::<_, usize>::new();
    let mut links = BTreeMap::<_, usize>::new();
    let mut frames = BTreeMap::<u64, Counts>::new();
    let mut orphan_waits = 0;
    let mut untyped = 0;
    let mut waits = Vec::new();
    for i in 0..edges.len() {
        if signal[i] != 0 {
            continue;
        }
        let Some(&to) = index.get(&submit[i]) else {
            orphan_waits += 1;
            continue;
        };
        if !inside(frame[to])
            || (ask.is_none() && observe.is_none() && !selected.contains_key(&submit[i]))
        {
            continue;
        }
        let (began, op, initial) = timeline.lifetime(handle[i], edges.t[i]);
        untyped += usize::from(op == 0);
        let (mut status, mut source) = timeline.find(handle[i], edges.t[i], value[i]);
        if status == "binary" && acquired.get(&i).is_some_and(|a| a.returned < batches.t[to]) {
            status = "swapchain acquire";
        }
        if matches!(status, "missing" | "higher memory candidate")
            && observed.contains_key(&(handle[i], began, value[i]))
        {
            status = "memory point observed";
            source = None;
        }
        let mut cross = false;
        if let Some(Source::Queue(j)) = source {
            if let Some(&from) = index.get(&submit[j]) {
                if from == to || (queue[from] == queue[to] && batches.t[from] > batches.t[to]) {
                    status = "same or later submit";
                    source = None;
                } else if status == "exact" {
                    cross = queue[from] != queue[to];
                    *links
                        .entry((queue[from], queue[to], mask[j], mask[i]))
                        .or_default() += 1;
                }
            } else {
                status = "missing submit";
                source = None;
            }
        }
        if let Some(notify) = &mut observe {
            notify(Wait {
                consumer: submit[i],
                producer: match source {
                    Some(Source::Queue(j)) if status == "exact" => Some(submit[j]),
                    _ => None,
                },
                semaphore: handle[i],
                value: value[i],
                status,
            });
            continue;
        }
        if let Some(matches) = selected.get_mut(&submit[i]) {
            let producer = match source {
                Some(Source::Queue(j)) if status == "exact" => {
                    let k = index[&submit[j]];
                    json!({"submit":submit[j],"queue":queue[k],"frame":frame[k],"stream":batches.stream[k],"signal_mask":mask[j]})
                }
                Some(Source::Host(t, _)) if status == "host" => json!({"host_return_ns":t}),
                Some(Source::Unified(batch, t, _)) if status == "memory batch" => {
                    json!({"memory_batch":batch,"returned_ns":t})
                }
                _ if status == "swapchain acquire" => {
                    let a = acquired[&i];
                    json!({"swapchain":format!("{:#x}",a.swapchain),"image":a.image,"acquire_return_ns":a.returned})
                }
                _ => Value::Null,
            };
            matches.push(
                json!({"semaphore":format!("{:#x}",handle[i]),"value":value[i],"status":status,
                "wait_mask":mask[i],"cross_queue":cross,"producer":producer}),
            );
            continue;
        }
        *statuses.entry(status).or_default() += 1;
        for counts in [&mut totals, frames.entry(frame[to]).or_default()] {
            counts.waits += 1;
            counts.cross += usize::from(cross);
            counts.unresolved += usize::from(!matches!(
                status,
                "exact" | "host" | "initial" | "memory batch" | "swapchain acquire"
            ));
        }
        waits.push((i, to, status, source, (op == 2).then_some((began, initial))));
    }

    let Some(ask) = ask else {
        return Ok(String::new());
    };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} waits in {} frames · {} exact across queues · {} unresolved · {} without creation records",
        totals.waits,
        frames.len(),
        totals.cross,
        totals.unresolved,
        untyped
    );
    let _ = writeln!(out, "{NOTES}");
    for (status, count) in &statuses {
        let _ = write!(out, "  {status} {count}");
    }
    let _ = writeln!(
        out,
        "\n{orphan_waits} waits without a recorded submission across the recording"
    );
    let mut links: Vec<_> = links.into_iter().collect();
    links.sort_unstable_by_key(|&(key, n)| (Reverse(n), key));
    let links: Vec<_> = links.into_iter().map(|((from, to, signal, wait), n)| {
        let _ = writeln!(out, "  {n} exact · {} [{}] → {} [{}]", name(from), stages(signal), name(to), stages(wait));
        json!({"from": from, "to": to, "signal_stage_mask": signal, "wait_stage_mask": wait, "count": n})
    }).collect();
    let mut ranked: Vec<_> = frames.iter().collect();
    ranked.sort_unstable_by_key(|&(&frame, n)| (Reverse(n.cross), Reverse(n.waits), frame));
    let top: Vec<_> = ranked.iter().take(ask.limit).map(|&(&frame, n)| {
        let _ = writeln!(out, "  frame {frame} · {} waits · {} exact across queues · {} unresolved", n.waits, n.cross, n.unresolved);
        json!({"frame": frame, "waits": n.waits, "cross_queue": n.cross, "unresolved": n.unresolved})
    }).collect();

    waits.sort_by_cached_key(|&(i, to, ..)| {
        (
            Reverse(frames[&frame[to]].cross),
            Reverse(frames[&frame[to]].waits),
            frame[to],
            batches.t[to],
            submit[i],
            i,
        )
    });
    let endpoint = |i: usize, batch: usize| {
        json!({
            "submit": submit[i], "recorded_ns": batches.t[batch], "frame": frame[batch], "queue": queue[batch], "name": name(queue[batch]),
            "lists": batches.list(batch), "stage_mask": mask[i], "stages": stages(mask[i]), "in_selection": inside(frame[batch]),
        })
    };
    let _ = writeln!(
        out,
        "Showing {} of {} waits, ordered by frame cross-queue count",
        ask.limit.min(waits.len()),
        waits.len()
    );
    let rows: Vec<_> = waits.iter().take(ask.limit).map(|&(i, to, status, source, created)| {
        let mut producer = Value::Null;
        let _ = write!(out, "  frame {} · {} submit {} waits {:#x} value {} [{} {:#x}] · {status}",
            frame[to], name(queue[to]), submit[i], handle[i], value[i], stages(mask[i]), mask[i]);
        if let Some(Source::Queue(j)) = source {
            let from = index[&submit[j]];
            producer = endpoint(j, from);
            producer["value"] = json!(value[j]);
            let _ = write!(out, " · {} submit {} frame {} value {} [{} {:#x}]",
                name(queue[from]), submit[j], frame[from], value[j], stages(mask[j]), mask[j]);
        }
        if status == "swapchain acquire" {
            let a = acquired[&i];
            producer = json!({"acquire_return_ns":a.returned, "swapchain":format!("{:#x}",a.swapchain),
                "image":a.image, "suboptimal":a.suboptimal});
            let _ = write!(out, " · swapchain {:#x} image {} returned at {} ns{}", a.swapchain, a.image,
                a.returned, if a.suboptimal { " (suboptimal)" } else { "" });
        }
        if let Some(Source::Host(at, point)) = source {
            producer = json!({"host_signal_ns":at, "value":point});
            let _ = write!(out, " · host value {point} at {at} ns");
        }
        if let Some(Source::Unified(batch,at,point))=source {
            let waits:Vec<_>=inputs.get(&batch).into_iter().flatten().map(|&(s,v,t)|{
                let (state,signal)=timeline.find(s,t,v);
                let from=match signal {
                    Some(Source::Queue(j)) if state=="exact"=>index.get(&submit[j]).map(|&from|endpoint(j,from)),
                    _=>None,
                };
                json!({"semaphore":format!("{s:#x}"),"value":v,"status":state,"queue_producer":from})
            }).collect();
            producer=json!({"memory_batch":batch,"returned_ns":at,"value":point,"waits":waits});
            let _=write!(out," · memory batch {batch} value {point}");
        }
        if status == "initial" && let Some((_, value)) = created {
            let _ = write!(out, " · initial value {value}");
        }
        out.push('\n');
        let candidate = if status.ends_with("candidate") { producer.take() } else { Value::Null };
        json!({"semaphore":format!("{:#x}", handle[i]), "created_ns":created.map(|c| c.0).or_else(|| (status == "swapchain acquire").then(|| timeline.lifetime(handle[i],edges.t[i]).0)), "initial_value":created.map(|c| c.1), "value":value[i],
            "observed_ns":observed.get(&(handle[i],timeline.lifetime(handle[i],edges.t[i]).0,value[i])),
            "status":status, "consumer":endpoint(i, to), "producer":producer, "candidate":candidate})
    }).collect();

    if !ask.json {
        return Ok(out);
    }
    let result = json!({
        "frames": range, "waits": totals.waits, "frames_with_waits": frames.len(),
        "cross_queue": totals.cross, "unresolved": totals.unresolved, "status": statuses,
        "unknown_lifetime":untyped, "orphan_waits_recording":orphan_waits,
        "host_signals_recording":host_signals, "queues":queues, "links":links,
        "top_frames":top, "rows":rows, "notes":NOTES,
    });
    Ok(format!("{result}\n"))
}
