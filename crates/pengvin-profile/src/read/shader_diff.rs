use super::{Quick, Recording, cause, context, gpu, holds, integrity, picture};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

const METHOD: &str = "Match the complete bound stage set, command kind, queue family and sampling mode. A timing lead requires at least three observed frames per side and a rise of at least 10% in both mean and median command time. These flags are leads. Workload and overlap can change command intervals. Static counts describe individual stages.";

#[derive(Eq, PartialEq, Ord, PartialOrd)]
struct Key {
    stages: Vec<(String, String)>,
    kind: &'static str,
    queue: &'static str,
    mode: &'static str,
}

#[derive(Default)]
struct Samples {
    times: Vec<u64>,
    frames: BTreeSet<u64>,
    states: BTreeSet<u64>,
}

struct Group {
    samples: Samples,
    handles: Vec<u64>,
    names: Vec<String>,
    ambiguous: bool,
}

struct Selection {
    groups: BTreeMap<Key, Group>,
    skipped: usize,
    name: String,
}

fn shader_keys(r: &Recording) -> Result<Quick<u64, String>, String> {
    let rows = r.rows_between("shader keys", 0, u64::MAX);
    let cols =
        ["driver", "a", "b", "c", "d", "plain"].map(|field| r.column("shader keys", &rows, field));
    if cols.iter().any(|c| c.len() != rows.len()) {
        return Err("incomplete shader keys".into());
    }
    let [handle, a, b, c, d, plain] = cols;
    let mut keys = Quick::default();
    for i in 0..rows.len() {
        let mut key = String::new();
        for word in [a[i], b[i], c[i], d[i]] {
            let _ = write!(key, "{:016x}", word.swap_bytes());
        }
        if plain[i] != 0 {
            key.push_str("/plain");
        }
        keys.insert(handle[i], key);
    }
    Ok(keys)
}

fn collect(
    r: &Recording,
    at: Option<&str>,
    keys: Option<&Quick<u64, String>>,
) -> Result<Selection, String> {
    let card = r.card();
    if !r.whole() || r.invalid_frames > 0 {
        return Err(
            "shader comparisons require finished recordings with continuous frame markers".into(),
        );
    }
    if !card.calibrated || card.stamped_lists == 0 {
        return Err("shader comparisons require calibrated GPU timestamps".into());
    }
    let span = picture::chosen(r, None, at)?;
    let sampled = r.sampled_stamps();
    let extra = if sampled {
        BTreeSet::new()
    } else {
        gpu::resubmitted(r, None)
    };
    let queries = r.query_stamps();
    let mut states = BTreeMap::new();
    let mut skipped = 0;
    let frames: BTreeSet<_> = r
        .frames_in(span.from, span.to)
        .iter()
        .map(|f| f.frame)
        .collect();
    card.commands_of(r, Some(span.frames()), |cmd| {
        if !cause::shaded(cmd.kind) || !frames.contains(&cmd.frame) {
            return;
        }
        if cmd.state == 0 || cmd.ended < cmd.began {
            skipped += 1;
            return;
        }
        let mode = if sampled {
            "sampled"
        } else if cmd.isolated || (queries && (r.is_deep(cmd.frame) || extra.contains(&cmd.frame)))
        {
            "deep"
        } else if r.steady_stamps(cmd.frame) == Some(true)
            && extra
                .range(cmd.frame.saturating_sub(2)..=cmd.frame)
                .next()
                .is_none()
        {
            "steady"
        } else {
            return;
        };
        let group = states
            .entry((
                cmd.state,
                cmd.kind.unwrap().name(),
                holds::family(card, cmd),
                mode,
            ))
            .or_insert_with(Samples::default);
        group.times.push(cmd.took());
        group.frames.insert(cmd.frame);
        group.states.insert(cmd.state);
    })?;
    let mut groups = BTreeMap::new();
    for ((state, kind, queue, mode), mut samples) in states {
        let Some((_, handles)) = card.states.get(&state) else {
            skipped += samples.times.len();
            continue;
        };
        let stages: Option<Vec<_>> = handles
            .iter()
            .copied()
            .filter(|&h| h != 0)
            .map(|h| {
                let shader = card.shaders.get(card.programs.get(&h)?)?;
                let key = match keys {
                    Some(keys) => keys.get(&h)?.clone(),
                    None if shader.hash != 0 => format!("{:016x}", shader.hash),
                    None => return None,
                };
                Some(((shader.stage.clone(), key), h, shader.name.clone()))
            })
            .collect();
        let Some(mut stages) = stages.filter(|s| !s.is_empty()) else {
            skipped += samples.times.len();
            continue;
        };
        stages.sort_unstable();
        let key = Key {
            stages: stages.iter().map(|s| s.0.clone()).collect(),
            kind,
            queue,
            mode,
        };
        let (handles, names): (Vec<_>, Vec<_>) = stages.into_iter().map(|(_, h, n)| (h, n)).unzip();
        let group = groups.entry(key).or_insert_with(|| Group {
            samples: Samples::default(),
            handles: handles.clone(),
            names,
            ambiguous: false,
        });
        // A source hash can describe multiple compiled variants in an older
        // recording. Don't average unrelated objects or compare their registers.
        group.ambiguous |= group.handles != handles;
        group.samples.times.append(&mut samples.times);
        group.samples.frames.append(&mut samples.frames);
        group.samples.states.append(&mut samples.states);
    }
    Ok(Selection {
        groups,
        skipped,
        name: span.name,
    })
}

struct Timing {
    mean: f64,
    median: f64,
    json: Value,
}

fn timing(s: &mut Samples) -> Timing {
    s.times.sort_unstable();
    let n = s.times.len();
    let mean = s.times.iter().sum::<u64>() as f64 / n as f64;
    let median = (s.times[(n - 1) / 2] as f64 + s.times[n / 2] as f64) / 2.;
    Timing {
        mean,
        median,
        json: json!({"frames":s.frames.len(),"commands":n,"states":s.states,"mean_ns":mean,
        "median_ns":median,"p95_ns":s.times[(95*n).div_ceil(100)-1]}),
    }
}

fn metrics(r: &Recording, handle: u64) -> Option<[u64; 6]> {
    let e = r.card().executables.get(&handle)?;
    Some([
        e.gprs,
        e.memory_spills,
        e.register_spills,
        e.scratch_bytes,
        e.instructions,
        e.code_bytes,
    ])
}

const FIELDS: [&str; 6] = [
    "gprs",
    "memory_spills",
    "register_spills",
    "scratch_bytes",
    "instructions",
    "code_bytes",
];

fn stage_data(x: Option<[u64; 6]>) -> Value {
    x.map_or(Value::Null, |values| {
        Value::Object(
            FIELDS
                .into_iter()
                .zip(values)
                .map(|(k, v)| (k.to_owned(), json!(v)))
                .collect(),
        )
    })
}

pub fn report(
    before: &Recording,
    after: &Recording,
    at: Option<&str>,
    limit: usize,
    as_json: bool,
) -> Result<String, String> {
    if before.query_stamps() != after.query_stamps()
        || before.sampled_stamps() != after.sampled_stamps()
    {
        return Err("select recordings with the same GPU timestamp and sampling modes".into());
    }
    let keys = [shader_keys(before)?, shader_keys(after)?];
    let exact = keys.iter().all(|k| !k.is_empty());
    let identity = if exact {
        "stage object keys"
    } else {
        "source hashes only · compiled variant identity unavailable"
    };
    let mut a = collect(before, at, exact.then_some(&keys[0]))?;
    let mut b = collect(after, at, exact.then_some(&keys[1]))?;
    let mut out = format!("{} → {} · {identity}\n{METHOD}\n", a.name, b.name);
    let quality = [before, after].map(|r| integrity::report(r, &mut out));
    let contexts = [before, after].map(context::context);
    let differences: Vec<_> = context::differing(&contexts)
        .into_iter()
        .filter(|(k, _)| !k.starts_with("paths.") && k != "commit")
        .map(|(key, v)| json!({"key":key,"before":v[0],"after":v[1]}))
        .collect();
    if !differences.is_empty() {
        let _ = writeln!(
            out,
            "{} context differences · check settings before attributing changes",
            differences.len()
        );
    }
    let mut rows = Vec::new();
    let (mut ambiguous, mut flagged, mut common) = (0, 0, 0);
    for (key, left) in &mut a.groups {
        let Some(right) = b.groups.get_mut(key) else {
            continue;
        };
        common += 1;
        if left.ambiguous || right.ambiguous {
            ambiguous += 1;
            continue;
        }
        let (x, y) = (timing(&mut left.samples), timing(&mut right.samples));
        let delta = y.mean - x.mean;
        let pct = (x.mean > 0.).then(|| delta / x.mean * 100.);
        let supported = left.samples.frames.len().min(right.samples.frames.len()) >= 3;
        let mut flags = Vec::new();
        if supported
            && x.mean > 0.
            && x.median > 0.
            && y.mean * 10. >= x.mean * 11.
            && y.median * 10. >= x.median * 11.
        {
            flags.push("command time".to_owned());
        }
        let mut stages = Vec::new();
        for (i, (stage, id)) in key.stages.iter().enumerate() {
            let old = metrics(before, left.handles[i]);
            let new = metrics(after, right.handles[i]);
            let mut deltas = serde_json::Map::new();
            if let Some((l, r)) = old.zip(new) {
                for (j, &field) in FIELDS.iter().enumerate() {
                    let change = i128::from(r[j]) - i128::from(l[j]);
                    deltas.insert(field.into(), json!(change));
                    if j < 4 && change > 0 {
                        flags.push(format!("{stage} {field} +{change}"));
                    }
                }
            }
            stages.push(json!({"stage":stage,"identity":id,"name":right.names[i],"before":stage_data(old),"after":stage_data(new),
                "delta":(!deltas.is_empty()).then_some(deltas)}));
        }
        let lead = !flags.is_empty();
        flagged += usize::from(lead);
        let name = right.names.join(" + ");
        let line = format!(
            "  {name} · {} · {} {} · states {:?} → {:?} · {:.3} → {:.3} µs/command · {:+.3} µs · {}/{} frames · {}",
            key.kind,
            key.queue,
            key.mode,
            left.samples.states,
            right.samples.states,
            x.mean / 1e3,
            y.mean / 1e3,
            delta / 1e3,
            left.samples.frames.len(),
            right.samples.frames.len(),
            if lead {
                flags.join(", ")
            } else if !supported {
                "few frames".into()
            } else {
                "no flag".into()
            }
        );
        rows.push((lead,delta,line,json!({"name":name,"kind":key.kind,"queue":key.queue,"mode":key.mode,
            "stages":stages,"before":x.json,"after":y.json,"mean_delta_ns":delta,"mean_delta_pct":pct,
            "enough_frames":supported,"flags":flags})));
    }
    rows.sort_by(|x, y| y.0.cmp(&x.0).then_with(|| y.1.total_cmp(&x.1)));
    let matched = rows.len();
    let unmatched = [a.groups.len() - common, b.groups.len() - common];
    let _ = writeln!(
        out,
        "{matched} matched groups · {flagged} flagged · {ambiguous} ambiguous · {}/{} unmatched · {}/{} commands without usable identity or timing",
        unmatched[0], unmatched[1], a.skipped, b.skipped
    );
    let results: Vec<_> = rows
        .into_iter()
        .take(limit)
        .map(|(_, _, line, row)| {
            let _ = writeln!(out, "{line}");
            row
        })
        .collect();
    if as_json {
        Ok(format!(
            "{}\n",
            json!({"identity":identity,"method":METHOD,"integrity":quality,"differences":differences,
            "commits":[before.meta.get("commit"),after.meta.get("commit")],"stretches":[a.name,b.name],
            "matched":matched,"flagged":flagged,"ambiguous":ambiguous,"unmatched":unmatched,
            "skipped_commands":[a.skipped,b.skipped],"rows":results})
        ))
    } else {
        Ok(out)
    }
}
