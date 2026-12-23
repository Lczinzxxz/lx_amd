//! `startup-timings`: summarise startup milestones and pipeline waits from a `play.log`.
//!
//! Adapted from Larp #4897 to cover both upstream Larp startup markers and
//! LX-specific direct-play / prefetch / wait-sample markers.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Milestone {
    pub label: &'static str,
    pub offset_ms: u64,
    pub detail: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WaitBucket {
    pub count: u64,
    pub total_ms: u64,
    pub max_ms: u64,
    pub compute: u64,
    pub graphics: u64,
}

impl WaitBucket {
    fn record(&mut self, ms: u64, compute: bool) {
        self.count += 1;
        self.total_ms = self.total_ms.saturating_add(ms);
        self.max_ms = self.max_ms.max(ms);
        if compute {
            self.compute += 1;
        } else {
            self.graphics += 1;
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub lines: usize,
    pub duration_ms: Option<u64>,
    pub milestones: Vec<Milestone>,
    pub entry_waits: WaitBucket,
    pub play_waits: WaitBucket,
    pub wait_episodes: u64,
    pub longest_episode_ms: u64,
    pub replay_prefetch_events: u64,
    pub replay_first_use_events: u64,
}

pub fn run(log: Option<&Path>) -> Result<()> {
    let path = resolve_log_path(log)?;
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("could not read log {}", path.display()))?;
    let report = parse_log(&text);
    print!("{}", format_report(&path, &report));
    Ok(())
}

fn resolve_log_path(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return Ok(path.to_path_buf());
    }
    let mut candidates = Vec::new();
    if let Ok(cfg) = larp_core::Config::load() {
        candidates.push(cfg.data_dir.join("play.log"));
        if let Some(parent) = cfg.data_dir.parent() {
            candidates.push(parent.join("play.log"));
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("play.log"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("play.log"));
    }
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }
    bail!("no play.log found; pass a path explicitly (`startup-timings <path/to/play.log>`)");
}

/// Parses a tracing timestamp at the start of a log line into milliseconds.
/// Supports ISO-8601 (`YYYY-MM-DDTHH:MM:SS(.frac)(Z|±HH:MM)`) and relative
/// durations (`12.345s` or `12345ms`).
fn parse_timestamp_ms(line: &str) -> Option<u64> {
    let line = strip_ansi_prefix(line).trim_start();
    let token = line.split_ascii_whitespace().next()?;
    if let Some(ms) = parse_iso8601_ms(token) {
        return Some(ms);
    }
    if let Some(rest) = token.strip_suffix("ms") {
        return rest.parse::<u64>().ok();
    }
    if let Some(rest) = token.strip_suffix('s') {
        let secs = rest.parse::<f64>().ok()?;
        if secs.is_finite() && secs >= 0.0 {
            return Some((secs * 1000.0).round() as u64);
        }
    }
    None
}

fn strip_ansi_prefix(mut s: &str) -> &str {
    while let Some(rest) = s.strip_prefix('\x1b') {
        if let Some(after) = rest.strip_prefix('[')
            && let Some(end) = after.find('m')
        {
            s = &after[end + 1..];
            continue;
        }
        break;
    }
    s
}

fn parse_iso8601_ms(token: &str) -> Option<u64> {
    let (date, time_tz) = token.split_once('T')?;
    let mut dparts = date.split('-');
    let year: i64 = dparts.next()?.parse().ok()?;
    let month: u32 = dparts.next()?.parse().ok()?;
    let day: u32 = dparts.next()?.parse().ok()?;
    if dparts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    // Separate timezone suffix (`Z`, `+HH:MM`, `-HH:MM`).
    let (time, tz_offset_ms): (&str, i64) = if let Some(t) = time_tz.strip_suffix('Z') {
        (t, 0)
    } else if let Some(pos) = time_tz.rfind(['+', '-']) {
        let sign = if &time_tz[pos..pos + 1] == "+" { 1i64 } else { -1i64 };
        let tz = &time_tz[pos + 1..];
        let (th, tm) = tz.split_once(':')?;
        let th: i64 = th.parse().ok()?;
        let tm: i64 = tm.parse().ok()?;
        (&time_tz[..pos], sign * (th * 3600 + tm * 60) * 1000)
    } else {
        (time_tz, 0)
    };

    let (hms, frac) = match time.split_once('.') {
        Some((h, f)) => (h, Some(f)),
        None => (time, None),
    };
    let mut tparts = hms.split(':');
    let hour: u64 = tparts.next()?.parse().ok()?;
    let minute: u64 = tparts.next()?.parse().ok()?;
    let second: u64 = tparts.next()?.parse().ok()?;
    if tparts.next().is_some() || hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }

    let frac_ms: u64 = match frac {
        None => 0,
        Some(f) if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) => return None,
        Some(f) => {
            let mut digits = [b'0'; 3];
            for (dst, src) in digits.iter_mut().zip(f.as_bytes()) {
                *dst = *src;
            }
            std::str::from_utf8(&digits).ok()?.parse::<u64>().ok()?
        }
    };

    let days = days_from_civil(year, month, day)?;
    let utc_ms = days
        .checked_mul(86_400_000)?
        .checked_add(((hour * 3600 + minute * 60 + second) * 1000 + frac_ms) as i64)?
        .checked_sub(tz_offset_ms)?;
    u64::try_from(utc_ms).ok()
}

/// Howard Hinnant's civil-from-days inverse (days since 1970-01-01).
fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn field_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=");
    let pos = line.find(&needle)?;
    let rest = &line[pos + needle.len()..];
    if let Some(quoted) = rest.strip_prefix('"') {
        let end = quoted.find('"')?;
        Some(&quoted[..end])
    } else {
        Some(rest.split(|c: char| c.is_ascii_whitespace() || c == ',' || c == ';').next().unwrap_or(rest))
    }
}

pub fn parse_log(text: &str) -> Report {
    let mut report = Report::default();
    let mut first_ts: Option<u64> = None;
    let mut last_ts: Option<u64> = None;

    let mut seen_start = false;
    let mut seen_queued = false;
    let mut seen_drawn = false;
    let mut seen_catalog_end = false;
    let mut seen_render_phases = false;
    let mut seen_first_tick = false;
    let mut seen_drained = false;

    for line in text.lines() {
        report.lines += 1;
        let ts = parse_timestamp_ms(line);
        if let Some(ts) = ts {
            first_ts.get_or_insert(ts);
            last_ts = Some(ts);
        }
        let offset_ms = ts.zip(first_ts).map_or(0, |(t, f)| t.saturating_sub(f));

        if !seen_start && ts.is_some() {
            seen_start = true;
            report.milestones.push(Milestone {
                label: "session start",
                offset_ms: 0,
                detail: String::new(),
            });
        }

        if !seen_queued
            && (line.contains("LX pipelines: direct play")
                || line.contains("pipelines: those of the title's creations in earlier runs are queued"))
        {
            seen_queued = true;
            let detail = field_value(line, "on_demand")
                .map(|v| format!("on_demand={v}"))
                .or_else(|| field_value(line, "queued").map(|v| format!("queued={v}")))
                .unwrap_or_default();
            report.milestones.push(Milestone {
                label: "pipelines queued",
                offset_ms,
                detail,
            });
        }

        if !seen_drawn && line.contains("LX pipelines: bounded prefetch for previously drawn graphics pipelines") {
            seen_drawn = true;
            let detail = field_value(line, "count")
                .map(|v| format!("count={v}"))
                .unwrap_or_default();
            report.milestones.push(Milestone {
                label: "drawn prefetch loaded",
                offset_ms,
                detail,
            });
        }

        if !seen_catalog_end && line.contains("LX pipelines: early preparation from the catalog ended") {
            seen_catalog_end = true;
            let mut parts = Vec::new();
            if let Some(v) = field_value(line, "submitted") {
                parts.push(format!("submitted={v}"));
            }
            if let Some(v) = field_value(line, "stop") {
                parts.push(format!("stop={v}"));
            }
            if let Some(v) = field_value(line, "ms") {
                parts.push(format!("took={v}ms"));
            }
            report.milestones.push(Milestone {
                label: "catalog prefetch ended",
                offset_ms,
                detail: parts.join(", "),
            });
        }

        if !seen_render_phases && line.contains("LX pipelines: the title can continue past its startup render phases") {
            seen_render_phases = true;
            let mut parts = Vec::new();
            if let Some(v) = field_value(line, "queued_at_its_start") {
                parts.push(format!("queued_start={v}"));
            }
            if let Some(v) = field_value(line, "still_queued") {
                parts.push(format!("still_queued={v}"));
            }
            if let Some(v) = field_value(line, "ms") {
                parts.push(format!("waited={v}ms"));
            }
            report.milestones.push(Milestone {
                label: "render phases ready",
                offset_ms,
                detail: parts.join(", "),
            });
        }

        if !seen_first_tick && line.contains("LX pipelines: the game's first world tick started") {
            seen_first_tick = true;
            report.milestones.push(Milestone {
                label: "first world tick",
                offset_ms,
                detail: String::new(),
            });
        }

        if !seen_drained && line.contains("host pipelines: all made") {
            seen_drained = true;
            let detail = field_value(line, "made")
                .map(|v| format!("made={v}"))
                .unwrap_or_default();
            report.milestones.push(Milestone {
                label: "pipelines drained",
                offset_ms,
                detail,
            });
        }

        if line.contains("LX pipelines: title wait sample") {
            let ms = field_value(line, "ms").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let compute = field_value(line, "compute") == Some("true");
            let entering = field_value(line, "entering") == Some("true");
            if entering {
                report.entry_waits.record(ms, compute);
            } else {
                report.play_waits.record(ms, compute);
            }
        }

        if line.contains("pipelines: title threads waited for pipelines being made") {
            report.wait_episodes += 1;
            if let Some(s) = field_value(line, "longest_s").and_then(|v| v.parse::<f64>().ok())
                && s.is_finite()
                && s >= 0.0
            {
                report.longest_episode_ms = report.longest_episode_ms.max((s * 1000.0).round() as u64);
            }
        }

        if line.contains("LX pipelines: replay trace") {
            match field_value(line, "event") {
                Some("prefetch") => report.replay_prefetch_events += 1,
                Some("first-use") => report.replay_first_use_events += 1,
                _ => {}
            }
        }
    }

    report.duration_ms = first_ts.zip(last_ts).map(|(f, l)| l.saturating_sub(f));
    report
}

pub fn format_report(path: &Path, report: &Report) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "startup timings: {}", path.display());
    let _ = writeln!(
        out,
        "lines          : {}{}",
        report.lines,
        report
            .duration_ms
            .map(|ms| format!(" (span {:.3} s)", ms as f64 / 1000.0))
            .unwrap_or_default()
    );
    if report.milestones.is_empty() {
        let _ = writeln!(out, "milestones     : none recognized");
    } else {
        let _ = writeln!(out, "milestones:");
        let mut prev = 0u64;
        for m in &report.milestones {
            let delta = m.offset_ms.saturating_sub(prev);
            prev = m.offset_ms;
            if m.detail.is_empty() {
                let _ = writeln!(
                    out,
                    "  +{:7.3} s (Δ +{:6.3} s)  {}",
                    m.offset_ms as f64 / 1000.0,
                    delta as f64 / 1000.0,
                    m.label
                );
            } else {
                let _ = writeln!(
                    out,
                    "  +{:7.3} s (Δ +{:6.3} s)  {} ({})",
                    m.offset_ms as f64 / 1000.0,
                    delta as f64 / 1000.0,
                    m.label,
                    m.detail
                );
            }
        }
    }
    if report.entry_waits.count > 0 || report.play_waits.count > 0 {
        let _ = writeln!(
            out,
            "entry waits    : {} samples (compute {}, graphics {}), total {} ms, max {} ms",
            report.entry_waits.count,
            report.entry_waits.compute,
            report.entry_waits.graphics,
            report.entry_waits.total_ms,
            report.entry_waits.max_ms
        );
        let _ = writeln!(
            out,
            "play waits     : {} samples (compute {}, graphics {}), total {} ms, max {} ms",
            report.play_waits.count,
            report.play_waits.compute,
            report.play_waits.graphics,
            report.play_waits.total_ms,
            report.play_waits.max_ms
        );
    }
    if report.wait_episodes > 0 {
        let _ = writeln!(
            out,
            "wait episodes  : {} (longest {:.3} s)",
            report.wait_episodes,
            report.longest_episode_ms as f64 / 1000.0
        );
    }
    if report.replay_prefetch_events > 0 || report.replay_first_use_events > 0 {
        let _ = writeln!(
            out,
            "replay trace   : prefetch={}, first-use={}",
            report.replay_prefetch_events, report.replay_first_use_events
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso8601_and_relative_timestamps() {
        let a = parse_timestamp_ms("2026-12-09T14:00:00.000Z INFO hello").unwrap();
        let b = parse_timestamp_ms("2026-12-09T14:00:12.345678Z INFO world").unwrap();
        assert_eq!(b - a, 12_345);

        let c = parse_timestamp_ms("2026-12-09T11:00:12.345-03:00 INFO tz").unwrap();
        assert_eq!(c, b);

        assert_eq!(parse_timestamp_ms("  12.500s INFO rel"), Some(12_500));
        assert_eq!(parse_timestamp_ms("250ms INFO rel"), Some(250));
        assert_eq!(parse_timestamp_ms("no timestamp here"), None);
    }

    #[test]
    fn parses_larp_and_lx_startup_milestones_and_wait_samples() {
        let log = "\
2026-12-09T14:00:00.000Z INFO boot started
2026-12-09T14:00:01.250Z INFO LX pipelines: direct play, the historical catalog is prepared separately on_demand=true
2026-12-09T14:00:01.500Z INFO LX pipelines: bounded prefetch for previously drawn graphics pipelines (LARP_KEEP_DRAWN_PIPELINES=0 to disable) count=420
2026-12-09T14:00:08.500Z INFO LX pipelines: the title can continue past its startup render phases queued_at_its_start=120 still_queued=14 ms=4001
2026-12-09T14:00:10.000Z INFO LX pipelines: early preparation from the catalog ended submitted=210 quad_variants=12 stop=\"catalog exhausted\" ms=8750
2026-12-09T14:00:12.000Z DEBUG LX pipelines: the game's first world tick started
2026-12-09T14:00:14.200Z INFO LX pipelines: title wait sample frame=42 pipeline=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa ms=180 compute=false made_by_this_thread=true entering=true
2026-12-09T14:00:45.000Z INFO LX pipelines: title wait sample frame=900 pipeline=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb ms=548 compute=false made_by_this_thread=true entering=false
2026-12-09T14:00:46.000Z INFO LX pipelines: replay trace pipeline=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb event=prefetch quad=false ready=false
2026-12-09T14:00:46.500Z INFO LX pipelines: replay trace pipeline=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb event=first-use quad=false ready=true
2026-12-09T14:00:50.000Z DEBUG pipelines: title threads waited for pipelines being made longest_s=1.035 waits=34
";
        let report = parse_log(log);
        assert_eq!(report.lines, 11);
        assert_eq!(report.duration_ms, Some(50_000));
        let labels: Vec<&str> = report.milestones.iter().map(|m| m.label).collect();
        assert_eq!(
            labels,
            [
                "session start",
                "pipelines queued",
                "drawn prefetch loaded",
                "render phases ready",
                "catalog prefetch ended",
                "first world tick",
            ]
        );
        assert_eq!(report.milestones[4].detail, "submitted=210, stop=catalog exhausted, took=8750ms");
        assert_eq!(report.entry_waits.count, 1);
        assert_eq!(report.entry_waits.max_ms, 180);
        assert_eq!(report.entry_waits.graphics, 1);
        assert_eq!(report.play_waits.count, 1);
        assert_eq!(report.play_waits.max_ms, 548);
        assert_eq!(report.wait_episodes, 1);
        assert_eq!(report.longest_episode_ms, 1035);
        assert_eq!(report.replay_prefetch_events, 1);
        assert_eq!(report.replay_first_use_events, 1);

        let text = format_report(Path::new("play.log"), &report);
        assert!(text.contains("first world tick"));
        assert!(text.contains("max 548 ms"));
        assert!(text.contains("longest 1.035 s"));
    }
}
