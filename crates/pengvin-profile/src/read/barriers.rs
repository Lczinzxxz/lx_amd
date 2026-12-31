use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use pengvin_probe::facts::Command as Kind;
use serde_json::json;

use super::card::Command;
use super::cause::{self, Causes, Owner};
use super::picture::{self, Ask};
use super::text::ms;
use super::{Quick, Recording};

const TIMING: &str = "Timestamp intervals can include earlier work, especially grouped dispatches (#169). Their sum can overlap across queues. The preceding command is context only.";

#[derive(Eq, PartialEq, Ord, PartialOrd)]
struct Group {
    queue: u64,
    detail: u64,
    masks: Option<[u64; 6]>,
    owner: Owner,
    origin: u64,
    previous: &'static str,
    shader: Option<String>,
}

struct Intervals {
    count: usize,
    total: u64,
    frames: BTreeSet<u64>,
    worst: Command,
    before: Option<Command>,
}

pub fn report(recording: &Recording, ask: &Ask<'_>) -> Result<String, String> {
    let stretch = picture::chosen(recording, ask.frames, ask.at)?;
    let card = recording.card();
    if card.stamped_lists == 0 || !card.calibrated {
        return Err("no calibrated GPU timestamps in this recording".to_owned());
    }
    let causes = Causes::new(recording);
    let deep_lists = if recording.query_stamps() {
        let details = recording.table_unsorted("details").unwrap_or_default();
        recording
            .column("details", &details, "list")
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
    } else {
        Default::default()
    };
    let scopes = recording
        .table_unsorted("barrier scopes")
        .unwrap_or_default();
    let [
        lists,
        indices,
        src,
        dst,
        reads,
        writes,
        transitions,
        families,
    ] = [
        "list",
        "index",
        "src_stage",
        "dst_stage",
        "src_access",
        "dst_access",
        "transitions",
        "families",
    ]
    .map(|field| recording.column("barrier scopes", &scopes, field));
    if [
        lists,
        indices,
        src,
        dst,
        reads,
        writes,
        transitions,
        families,
    ]
    .iter()
    .any(|c| c.len() != scopes.len())
    {
        return Err("this recording lacks barrier scope fields".into());
    }
    let indices: Quick<_, _> = (0..scopes.len())
        .map(|i| ((lists[i], indices[i] as u32), i))
        .collect();
    let mut raw = 0usize;
    let mut previous = Quick::<u64, Command>::default();
    let mut groups = BTreeMap::new();
    let mut sampled_frames = BTreeSet::new();
    let mut barrier_frames = BTreeSet::new();
    let (mut count, mut scoped, mut adjacent, mut origins, mut starts) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut total, mut excluded, mut reversed) = (0u64, 0usize, 0usize);
    card.commands_of(recording, Some(stretch.frames()), |cmd| {
        let barrier = cmd.kind == Some(Kind::Barrier);
        // Queries::submitted can replay a shallow list in a deep frame or vice versa.
        // Commands::emit writes details only for lists recorded with deep stamps.
        let list = card.lists.get(&cmd.list);
        let deep = cmd.isolated || deep_lists.contains(&cmd.list);
        if !deep {
            excluded += usize::from(barrier);
            return;
        }
        sampled_frames.insert(cmd.frame);
        // Card::commands_of interleaves queues. A missing stamp must break the chain.
        let before = previous.insert(cmd.list, *cmd).filter(|p| {
            p.index.checked_add(1) == Some(cmd.index) && p.began <= p.ended && p.ended <= cmd.began
        });
        if list.is_some_and(|l| cmd.index.checked_add(1) == Some(l.stamped)) {
            previous.remove(&cmd.list);
        }
        if !barrier {
            return;
        }
        if cmd.ended < cmd.began {
            reversed += 1;
            return;
        }
        barrier_frames.insert(cmd.frame);
        count += 1;
        total += cmd.took();
        scoped += usize::from(cmd.detail != 0);
        origins += usize::from(cmd.origin != 0);
        starts += usize::from(cmd.index == 0);
        adjacent += usize::from(before.is_some());

        let masks = indices.get(&(cmd.list, cmd.index)).map(|&i| {
            [
                src[i],
                dst[i],
                reads[i],
                writes[i],
                transitions[i],
                families[i],
            ]
        });
        raw += usize::from(masks.is_some());
        let group = Group {
            masks,
            queue: cmd.queue,
            detail: cmd.detail,
            owner: causes.owner(cmd),
            origin: cmd.origin,
            previous: match before {
                Some(p) => p.kind.map_or("unknown command", Kind::name),
                None if cmd.index == 0 => "start of list",
                None => "missing command",
            },
            shader: before
                .filter(|p| cause::shaded(p.kind))
                .and_then(|p| card.programs_name(p.state)),
        };
        let row = groups.entry(group).or_insert_with(|| Intervals {
            count: 0,
            total: 0,
            frames: BTreeSet::new(),
            worst: *cmd,
            before,
        });
        row.count += 1;
        row.total += cmd.took();
        row.frames.insert(cmd.frame);
        if cmd.took() > row.worst.took() {
            row.worst = *cmd;
            row.before = before;
        }
    })?;
    if sampled_frames.is_empty() {
        return Err(if recording.deep_frames().is_empty() {
            recording.no_deep_frame()
        } else {
            "no stamped deep commands in the selected frames".to_owned()
        });
    }

    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, row)| Reverse(row.total));
    let mut rows = Vec::new();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} · frames {}..{} · {} frames with deep samples · {} with barriers",
        stretch.name,
        stretch.first,
        stretch.last,
        sampled_frames.len(),
        barrier_frames.len()
    );
    let _ = writeln!(
        out,
        "{count} barrier intervals · {} ms summed · {scoped} with scope · {raw} with full masks · {origins} with origin",
        ms(total)
    );
    let missing = count - starts - adjacent;
    let _ = writeln!(
        out,
        "{adjacent} with a previous command · {starts} at list start · {missing} missing a previous command"
    );
    let _ = writeln!(
        out,
        "Excluded {excluded} outside deep samples and {reversed} with reversed timestamps. {TIMING}"
    );
    for (group, row) in groups
        .iter()
        .take(if ask.json { groups.len() } else { ask.limit })
    {
        let worst = &row.worst;
        let queue = card
            .queues
            .get(&group.queue)
            .map(String::as_str)
            .unwrap_or("unknown queue");
        let scope = cause::detail(worst.kind, group.detail);
        let site = causes.site(worst);
        let entry = causes.entry(worst);
        let owner = group.owner.short();
        if ask.json {
            rows.push(json!({
                "masks":group.masks.map(|[s,d,a,b,t,f]|json!({
                    "src_stage":s,"dst_stage":d,"src_access":a,"dst_access":b,"layout_changes":t,"family_changes":f
                })),
                "queue": queue, "queue_id": group.queue, "scope": scope, "owner": owner,
                "entry": entry, "site": site, "origin": (group.origin != 0).then(|| format!("{:#x}", group.origin)),
                "previous": group.previous, "previous_shader": group.shader,
                "count": row.count, "frames": row.frames.len(), "interval_ms": row.total as f64 / 1e6,
                "worst": {
                    "frame": worst.frame, "list": worst.list, "index": worst.index, "call": worst.call,
                    "interval_ms": worst.took() as f64 / 1e6,
                    "previous": row.before.map(|p| json!({
                        "index": p.index, "state": p.state, "call": p.call, "entry": causes.entry(&p),
                        "site": causes.site(&p), "interval_ms": p.took() as f64 / 1e6,
                    })),
                },
            }));
        } else {
            let _ = writeln!(
                out,
                "\n  {} ms · {} barriers over {} frames · {queue} · {}",
                ms(row.total),
                row.count,
                row.frames.len(),
                scope.as_deref().unwrap_or("scope unavailable")
            );
            if let Some([s, d, a, b, t, f]) = group.masks {
                let _ = writeln!(
                    out,
                    "    stage union {s:#x} → {d:#x} · access union {a:#x} → {b:#x} · {t} layout changes · {f} family changes"
                );
            }
            let _ = write!(out, "    {owner}");
            for label in [entry, site].into_iter().flatten() {
                let _ = write!(out, " · {label}");
            }
            let _ = write!(out, "\n    previous · {}", group.previous);
            if let Some(shader) = &group.shader {
                let _ = write!(out, " · {shader}");
            }
            let _ = writeln!(
                out,
                "\n    worst {} ms · frame {} list {} index {} call {}",
                ms(worst.took()),
                worst.frame,
                worst.list,
                worst.index,
                worst.call
            );
        }
    }
    if ask.json {
        let value = json!({
            "stretch": stretch.name, "first": stretch.first, "last": stretch.last, "frames": stretch.count,
            "sampled_frames": sampled_frames.len(), "barrier_frames": barrier_frames.len(),
            "interval_ms": total as f64 / 1e6, "count": count, "with_scope": scoped, "with_masks":raw,
            "with_origin": origins, "with_previous": adjacent, "list_starts": starts, "missing_previous": missing,
            "outside_deep": excluded, "reversed_timestamps": reversed, "timing": TIMING, "rows": rows,
        });
        return Ok(format!("{value}\n"));
    }
    if groups.len() > ask.limit {
        let _ = writeln!(
            out,
            "{} more groups. Use --json for all.",
            groups.len() - ask.limit
        );
    }
    Ok(out)
}
