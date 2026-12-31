use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::Write;

use pengvin_probe::facts::MemoryOp;
use serde_json::{Value, json};

use super::{Quick, Recording, blocked, facts::Rows, picture, text::ms};

const NOTE: &str = "Only VM_BIND calls lasting at least 50 µs appear individually. Attribution requires the entire syscall inside a recorded call on the same thread. Jobs are matched by enqueue time on that thread. Nested and concurrent durations are not additive. Mapping ranges describe the batch, not individual ioctls.";

fn columns<'a, const N: usize>(
    r: &Recording,
    table: &str,
    rows: &'a Rows,
    names: [&str; N],
) -> Result<[&'a [u64]; N], String> {
    let fields = names.map(|s| r.column(table, rows, s));
    if fields.iter().any(|c| c.len() != rows.len()) {
        return Err(format!("incomplete {table} fields"));
    }
    Ok(fields)
}

#[derive(Default, Clone, Copy)]
struct Context {
    allocation: Option<usize>,
    creation: Option<usize>,
    binding: Option<usize>,
}

#[derive(Default)]
struct Stats {
    times: Vec<u64>,
    failures: usize,
}

impl Stats {
    fn add(&mut self, took: u64, failed: bool) {
        self.times.push(took);
        self.failures += usize::from(failed);
    }
}

fn summary(groups: BTreeMap<&str, Stats>, out: &mut String) -> Vec<Value> {
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, s)| Reverse(s.times.iter().sum::<u64>()));
    groups.into_iter().map(|(name,mut group)| {
        let v = &mut group.times;
        v.sort_unstable();
        let total = v.iter().sum::<u64>();
        let p99 = v[(v.len()*99).div_ceil(100)-1];
        let worst = v[v.len()-1];
        let _ = writeln!(out,"  {name} · {} calls · {} ms total · {} ms p99 · {} ms max · {} failed",v.len(),ms(total),ms(p99),ms(worst),group.failures);
        json!({"operation":name,"count":v.len(),"total_ns":total,"p99_ns":p99,"max_ns":worst,"failed":group.failures})
    }).collect()
}

pub fn report(r: &Recording, ask: &picture::Ask<'_>) -> Result<String, String> {
    use MemoryOp::*;
    let span = picture::chosen(r, ask.frames, ask.at)?;
    let overlaps = |start: u64, end: u64| start < span.to && end > span.from;
    let frame = |at: u64| {
        let i = r.frames.partition_point(|f| f.at <= at);
        r.frames
            .get(i.checked_sub(1)?)
            .filter(|f| at < f.at.saturating_add(f.took))
            .map(|f| f.frame)
    };
    let ops = r.table_unsorted("memory operations").unwrap_or_default();
    let [
        start,
        end,
        kind,
        result,
        res,
        mem,
        offset,
        bytes,
        ty,
        usage,
        format,
        width,
        height,
        depth,
        batch,
        site,
        submit,
    ] = columns(
        r,
        "memory operations",
        &ops,
        [
            "began",
            "ended",
            "operation",
            "result",
            "resource",
            "memory",
            "offset",
            "bytes",
            "memory_type",
            "usage",
            "format",
            "width",
            "height",
            "depth",
            "batch",
            "site",
            "submit",
        ],
    )?;
    let op = |i: usize| MemoryOp::from_value(kind[i]);
    let mut order: Vec<_> = (0..ops.len())
        .filter(|&i| op(i).is_some() && end[i] >= start[i])
        .collect();
    // A freed handle can already be reused on a different thread when the destroy call returns.
    order.sort_unstable_by_key(|&i| match op(i) {
        Some(Allocate | CreateBuffer | CreateImage) => (end[i], 0, i),
        _ => (start[i], 1, i),
    });
    let mut live = Quick::default();
    let mut objects = Quick::default();
    let mut context = vec![Context::default(); ops.len()];
    let mut calls = BTreeMap::<_, Stats>::new();
    let mut streams = Quick::<u32, Vec<usize>>::default();
    let mut selected = Vec::new();
    for i in order {
        let kind = op(i).unwrap();
        if overlaps(start[i], end[i]) {
            calls
                .entry(kind.name())
                .or_default()
                .add(end[i] - start[i], result[i] != 0);
            streams.entry(ops.stream[i]).or_default().push(i);
            selected.push(i);
        }
        let key = (
            matches!(kind, CreateImage | DestroyImage | BindImage),
            res[i],
        );
        context[i] = match kind {
            Allocate => {
                if result[i] == 0 && mem[i] != 0 {
                    live.insert(mem[i], i);
                }
                Context {
                    allocation: Some(i),
                    ..Context::default()
                }
            }
            Free => Context {
                allocation: live.remove(&mem[i]),
                ..Context::default()
            },
            CreateBuffer | CreateImage => {
                let c = Context {
                    creation: Some(i),
                    ..Context::default()
                };
                if result[i] == 0 && res[i] != 0 {
                    objects.insert(key, c);
                }
                c
            }
            BindBuffer | BindImage => {
                let c = Context {
                    allocation: live.get(&mem[i]).copied(),
                    creation: objects.get(&key).and_then(|c| c.creation),
                    binding: Some(i),
                };
                if result[i] == 0 && res[i] != 0 {
                    objects.insert(key, c);
                }
                c
            }
            DestroyBuffer | DestroyImage => objects.remove(&key).unwrap_or_default(),
            Sparse | Unified | Immediate => Context::default(),
        };
    }
    for list in streams.values_mut() {
        list.sort_unstable_by_key(|&i| start[i]);
    }
    let ranges = r.table_unsorted("sparse ranges").unwrap_or_default();
    let [id, buffer, at, len, backing, off] = columns(
        r,
        "sparse ranges",
        &ranges,
        ["batch", "buffer", "start", "bytes", "memory", "offset"],
    )?;
    let mut sparse = Quick::<u64, Vec<usize>>::default();
    for (j, &id) in id.iter().enumerate() {
        sparse.entry(id).or_default().push(j);
    }
    let mappings = r.table_unsorted("unified ranges").unwrap_or_default();
    let [batches, addresses, sizes, pools, offsets, flags] = columns(
        r,
        "unified ranges",
        &mappings,
        ["batch", "address", "bytes", "pool", "offset", "flags"],
    )?;
    let mut unified = Quick::<u64, Vec<usize>>::default();
    for (j, &id) in batches.iter().enumerate() {
        unified.entry(id).or_default().push(j);
    }
    let mapping_count = selected
        .iter()
        .filter_map(|&i| unified.get(&batch[i]))
        .map(Vec::len)
        .sum::<usize>();
    let describe = |i: usize| {
        let c = context[i];
        let mut parts:Vec<_> = sparse.get(&batch[i]).into_iter().flatten().map(|&j|json!({
            "buffer":buffer[j],"start":at[j],"bytes":len[j],"memory":backing[j],"offset":off[j],"unmap":backing[j]==0
        })).collect();
        parts.extend(unified.get(&batch[i]).into_iter().flatten().map(|&j|json!({
            "address":addresses[j],"bytes":sizes[j],"pool":pools[j],"offset":offsets[j],"flags":flags[j],"unmap":pools[j]==0
        })));
        json!({"operation":op(i).unwrap().name(),"frame":frame(start[i]),"stream":ops.stream[i],"start_ns":start[i],"end_ns":end[i],
            "result":result[i] as i32,"resource":res[i],"memory":c.binding.map_or(mem[i],|b|mem[b]),"offset":c.binding.map(|b|offset[b]),
            "allocation":c.allocation.map(|a|json!({"bytes":bytes[a],"type":ty[a],"at_ns":end[a],"site":r.entity_name(pengvin_probe::facts::MemoryOperation::CODE,site[a])})),
            "creation":c.creation.map(|a|if op(a)==Some(CreateImage) {
                json!({"image":[width[a],height[a],depth[a]],"format":format[a],"usage":usage[a],"at_ns":end[a]})
            }else{ json!({"buffer_bytes":bytes[a],"usage":usage[a],"at_ns":end[a]}) }),
            "submit":(submit[i]!=0).then_some(submit[i]),"batch":(batch[i]!=0).then_some(batch[i]),"batch_bytes":(batch[i]!=0).then_some(bytes[i]),"ranges":parts})
    };
    let is_bind = |ioctl| blocked::nouveau_ioctl(r, ioctl) == Some("NOUVEAU_VM_BIND");
    let jobs = r.table_unsorted("card jobs").unwrap_or_default();
    let [request, queued, ran, done, ctx, seq] = columns(
        r,
        "card jobs",
        &jobs,
        ["ioctl", "queued", "ran", "done", "context", "seqno"],
    )?;
    let mut fences = Quick::<u32, Vec<usize>>::default();
    for j in 0..jobs.len() {
        if is_bind(request[j]) && jobs.stream[j] != u32::MAX {
            fences.entry(jobs.stream[j]).or_default().push(j);
        }
    }
    for list in fences.values_mut() {
        list.sort_unstable_by_key(|&j| queued[j]);
    }
    let sys = r.rows_between("syscalls", 0, span.to);
    let [number, ioctl, took, rc] =
        columns(r, "syscalls", &sys, ["number", "ioctl", "took", "result"])?;
    let mut groups = BTreeMap::<_, Stats>::new();
    let mut binds = Vec::new();
    let (mut attributed, mut with_jobs) = (0usize, 0usize);
    for j in 0..sys.len() {
        let (from, to, thread) = (sys.t[j], sys.t[j].saturating_add(took[j]), sys.stream[j]);
        if number[j] != 16 || !is_bind(ioctl[j]) || !overlaps(from, to) {
            continue;
        }
        let owner = streams.get(&thread).and_then(|list| {
            let pos = list.partition_point(|&i| start[i] <= from);
            let i = list[pos.checked_sub(1)?];
            (thread != u32::MAX && to <= end[i]).then_some(i)
        });
        let list = fences.get(&thread).map_or(&[][..], Vec::as_slice);
        let matching = &list[list.partition_point(|&k| queued[k] < from)
            ..list.partition_point(|&k| queued[k] < to)];
        attributed += usize::from(owner.is_some());
        with_jobs += usize::from(!matching.is_empty());
        let name = owner.and_then(op).map_or("unattributed", MemoryOp::name);
        groups.entry(name).or_default().add(took[j], rc[j] != 0);
        binds.push((j, owner, matching));
    }
    let mut out = format!(
        "{} · {} Vulkan calls · {} long VM_BIND calls · {attributed} attributed · {with_jobs} with jobs\n{NOTE}\n",
        span.name,
        selected.len(),
        binds.len()
    );
    if ops.is_empty() {
        out.push_str("No Vulkan memory records available.\n");
    }
    if sys.is_empty() {
        out.push_str("No individual kernel calls available.\n");
    }
    let _ = writeln!(out, "{mapping_count} unified address ranges");
    out.push_str("Vulkan host calls\n");
    let vulkan = summary(calls, &mut out);
    out.push_str("VM_BIND by enclosing call\n");
    let by_call = summary(groups, &mut out);
    selected.sort_unstable_by_key(|&i| (Reverse(end[i] - start[i]), start[i], i));
    binds.sort_unstable_by_key(|&(j, ..)| (Reverse(took[j]), sys.t[j], j));
    out.push_str("Longest Vulkan host calls\n");
    let mut show = |i: usize| {
        let details = describe(i);
        let _ = writeln!(
            out,
            "    {} · {} ms · resource {:#x} · memory {:#x} · {} ranges",
            op(i).unwrap().name(),
            ms(end[i] - start[i]),
            res[i],
            details["memory"].as_u64().unwrap_or(0),
            details["ranges"].as_array().unwrap().len()
        );
        details
    };
    let worst: Vec<_> = selected.iter().take(ask.limit).map(|&i| show(i)).collect();
    out.push_str("Longest VM_BIND calls\n");
    let rows:Vec<_>=binds.iter().take(ask.limit).map(|&(j,owner,matching)|{
        let fences:Vec<_>=matching.iter().map(|&k|json!({"context":ctx[k],"seqno":seq[k],"queued_ns":queued[k],"ran_ns":ran[k],"done_ns":done[k]})).collect();
        let at=frame(sys.t[j].max(span.from));
        let _=writeln!(out,"  VM_BIND {} ms · frame {} · thread {} · {} jobs · {}",ms(took[j]),at.map_or("?".into(),|f|f.to_string()),sys.stream[j],matching.len(),owner.and_then(op).map_or("unattributed",MemoryOp::name));
        json!({"frame":at,"start_ns":sys.t[j],"duration_ns":took[j],"stream":sys.stream[j],"result":rc[j] as i64,"call":owner.map(describe),"jobs":fences})
    }).collect();
    if !ask.json {
        return Ok(out);
    }
    let data = json!({"frames":[span.first,span.last],"unified_ranges":mapping_count,"vulkan_calls":selected.len(),"vulkan":vulkan,"long_vm_binds":binds.len(),"attributed":attributed,"with_jobs":with_jobs,"by_call":by_call,"worst_calls":worst,"rows":rows,"notes":NOTE,"memory_records":!ops.is_empty(),"kernel_records":!sys.is_empty()});
    Ok(format!("{data}\n"))
}
