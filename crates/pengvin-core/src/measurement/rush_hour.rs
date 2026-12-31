use crate::bench_stats::{FrameSample, Segment, SegmentWindow, summarize_intervals};
use crate::config::en;
use serde::{Deserialize, Serialize};

pub const WARMUP: f32 = 8.;
pub const DURATION: f32 = 150.;
pub const COOLDOWN: f32 = 2.;
pub const RUN_SECONDS: u32 = (WARMUP + DURATION + COOLDOWN) as u32;
pub const DRIVE: u32 = 18;
pub const EXIT: u32 = 49;
pub const COMBAT: u32 = 61;
pub const ESCAPE: u32 = 77;
pub const GETAWAY: u32 = 105;
pub const SCENES: [(&str, u32); 5] = [
    ("Garage", 0),
    ("Driving", DRIVE),
    ("C4", EXIT),
    ("Combat", COMBAT),
    ("Escape", ESCAPE),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Breakdown {
    pub peak_vram_bytes: Option<u64>,
    pub total: Slice,
    pub scenes: [Slice; SCENES.len()],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slice {
    pub name: String,
    pub start_s: u32,
    pub end_s: u32,
    pub intervals: usize,
    pub median_fps: Option<f64>,
    pub mean_fps: Option<f64>,
    pub low_1_percent_fps: Option<f64>,
    pub over_50_ms: usize,
    pub over_100_ms: usize,
    pub worst_frame_ms: Option<f64>,
    pub worst_at_s: Option<f64>,
    pub sim_to_present_p50_ms: Option<f64>,
    pub cpu_busy_mean_ms: Option<f64>,
    pub gpu_busy_mean_ms: Option<f64>,
    pub urgent_compiles: Option<u64>,
    pub urgent_links: Option<u64>,
}

/// The step of the route that went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Loading,
    Boarding,
    Strayed,
    Crash,
    Charges,
    Pistol,
    Explosion,
    Police,
    Speed,
    Lost,
}

impl Failure {
    /// What the player reads. `newest_first` are the frame times before the stop, the last one first.
    pub fn text(self, newest_first: impl Iterator<Item = u64>) -> &'static str {
        let slow = too_slow(newest_first);
        match self {
            // These steps follow the clock, not the frames, so a slow run gets behind.
            Self::Boarding | Self::Strayed | Self::Charges | Self::Pistol if slow => {
                en("The frame rate was probably too low for the route")
            }
            Self::Loading => en("The car or the weapons did not load"),
            Self::Boarding => en("The player did not get into the car"),
            Self::Strayed => en("The player strayed from the route"),
            Self::Crash => en("The car crashed"),
            Self::Charges => en("Not all the C4 charges were placed"),
            Self::Pistol => en("The pistol did not fire or reload in time"),
            Self::Explosion => en("The C4 did not go off as planned"),
            Self::Police => en("The police search did not start"),
            Self::Speed => en("The getaway car was too slow"),
            Self::Lost => en("The player, the car or the camera disappeared"),
        }
    }
}

/// By the last five seconds. The slowest run known to finish had 24 FPS, and one at 21 FPS stopped.
fn too_slow(newest_first: impl Iterator<Item = u64>) -> bool {
    let (mut frames, mut ns) = (0u64, 0u64);
    for frame_ns in newest_first {
        (frames, ns) = (frames + 1, ns.saturating_add(frame_ns));
        if ns >= 5_000_000_000 {
            break;
        }
    }
    frames * 1_000_000_000 < ns.saturating_mul(24)
}

pub fn breakdown(
    samples: &[FrameSample],
    measured: SegmentWindow,
    peak_vram_bytes: Option<u64>,
) -> Breakdown {
    let start = measured.start_ns;
    // A route that stopped early ends where it stopped: the scenes after that hold no frames and end there too.
    let stop = (measured.end_ns.saturating_sub(start) as f64 * 1e-9).ceil().min(f64::from(DURATION)) as u32;
    let frames = samples
        .iter()
        .filter(|f| f.segment == Segment::Measured && measured.contains(f.at_ns))
        .collect::<Vec<_>>();
    let segment = |name: &'static str, start_s: u32, end_s: u32| {
        let (start_s, end_s) = (start_s.min(stop), end_s.min(stop));
        let index =
            |s: u32| frames.partition_point(|f| f.at_ns - start < u64::from(s) * 1_000_000_000);
        let end = if end_s == stop {
            frames.len()
        } else {
            index(end_s)
        };
        let data = &frames[index(start_s)..end];
        let stats = summarize_intervals(data.iter().map(|f| f.frame_ns));
        let avg = |metric: fn(&FrameSample) -> Option<u64>| {
            let (sum, count) = data
                .iter()
                .filter_map(|f| metric(f))
                .fold((0u128, 0usize), |(sum, count), v| {
                    (sum + u128::from(v), count + 1)
                });
            (count > 0).then(|| sum as f64 * 1e-6 / count as f64)
        };
        let mut latency = data
            .iter()
            .filter_map(|f| f.sim_to_present_ns)
            .collect::<Vec<_>>();
        latency.sort_unstable();
        let p50 = (!latency.is_empty()).then(|| {
            let a = latency[(latency.len() - 1) / 2];
            let b = latency[latency.len() / 2];
            (a as f64 + b as f64) * 0.5e-6
        });
        let worst = data.iter().max_by_key(|f| f.frame_ns);
        Slice {
            name: name.into(),
            start_s,
            end_s,
            intervals: data.len(),
            median_fps: stats.as_ref().map(|s| 1000. / s.median_frame_ms),
            mean_fps: stats.as_ref().map(|s| s.mean_fps),
            low_1_percent_fps: stats.and_then(|s| s.low_1_percent_fps),
            over_50_ms: data.iter().filter(|f| f.frame_ns > 50_000_000).count(),
            over_100_ms: data.iter().filter(|f| f.frame_ns > 100_000_000).count(),
            worst_frame_ms: worst.map(|f| f.frame_ns as f64 * 1e-6),
            worst_at_s: worst.map(|f| (f.at_ns - start) as f64 * 1e-9),
            sim_to_present_p50_ms: p50,
            cpu_busy_mean_ms: avg(|f| f.cpu_busy_ns),
            gpu_busy_mean_ms: avg(|f| f.gpu_busy_ns),
            urgent_compiles: data.iter().map(|f| f.compiles).sum(),
            urgent_links: data.iter().map(|f| f.links).sum(),
        }
    };
    Breakdown {
        peak_vram_bytes,
        total: segment("Rush hour", 0, DURATION as u32),
        scenes: std::array::from_fn(|i| {
            segment(
                SCENES[i].0,
                SCENES[i].1,
                SCENES.get(i + 1).map_or(DURATION as u32, |s| s.1),
            )
        }),
    }
}
