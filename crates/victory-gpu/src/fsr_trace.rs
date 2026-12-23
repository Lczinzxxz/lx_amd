//! Lab-only paired color captures and GPU timing around one upscaler dispatch.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;

use crate::host::HostList;

const MAX_SAMPLES: u32 = 168;
const MAX_IN_FLIGHT: u32 = 4;
static SAMPLES: AtomicU32 = AtomicU32::new(0);
static IN_FLIGHT: AtomicU32 = AtomicU32::new(0);

type Target<'a> = (&'a ID3D12Resource, u32, [u32; 2]);

#[derive(Clone, Copy, PartialEq, Eq)]
enum PixelFormat {
    Float16,
    Rgb9e5,
    Depth32,
}

impl PixelFormat {
    fn for_texture(texture: &ID3D12Resource) -> Option<Self> {
        // SAFETY: the caller retains the live texture.
        match unsafe { texture.GetDesc() }.Format.0 {
            10 => Some(Self::Float16),
            67 => Some(Self::Rgb9e5),
            _ => None,
        }
    }

    fn bytes(self) -> usize {
        match self {
            Self::Float16 => 8,
            Self::Rgb9e5 | Self::Depth32 => 4,
        }
    }

    fn decode(self, pixel: &[u8]) -> [f32; 3] {
        match self {
            Self::Float16 => [0, 2, 4].map(|i| {
                crate::capture::half(u16::from_le_bytes([pixel[i], pixel[i + 1]]))
            }),
            Self::Rgb9e5 => {
                let bits = u32::from_le_bytes(pixel.try_into().expect("packed pixel"));
                let scale = 2.0_f32.powi((bits >> 27) as i32 - 24);
                [0, 9, 18].map(|shift| ((bits >> shift) & 511) as f32 * scale)
            }
            Self::Depth32 => [f32::from_le_bytes(pixel.try_into().expect("depth pixel")); 3],
        }
    }
}

struct ReadBack {
    resource: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    size: [u32; 2],
    format: PixelFormat,
}

impl ReadBack {
    fn record(
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        (texture, state, size): Target<'_>,
        format: PixelFormat,
    ) -> Option<Self> {
        let state = D3D12_RESOURCE_STATES(state as i32);
        let copy = D3D12_RESOURCE_STATE_COPY_SOURCE;
        // Both barriers are local to this capture. The provider and the
        // host state tracker see the original state at each boundary.
        if state != copy {
            // SAFETY: open list, live texture in the named state.
            unsafe { list.ResourceBarrier(&[crate::host::transition(texture, state, copy)]) };
        }
        let buffer = crate::capture::read_back(device, list, texture);
        if state != copy {
            // SAFETY: the barrier above put the texture in copy-source state.
            unsafe { list.ResourceBarrier(&[crate::host::transition(texture, copy, state)]) };
        }
        let (resource, footprint) = buffer?;
        Some(Self { resource, footprint, size, format })
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        let [source_width, source_height] = self.size;
        let f = self.footprint.Footprint;
        if source_width == 0 || source_height == 0
            || source_width > f.Width || source_height > f.Height
        {
            return Err(std::io::Error::other("capture rectangle outside the readback"));
        }
        let width = source_width.min(640);
        let height = (source_height * width / source_width).max(1);
        let bytes = self.format.bytes();
        let pitch = f.RowPitch as usize;
        let byte_range = (source_height as usize - 1) * pitch + source_width as usize * bytes;
        let mut address = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: byte_range };
        // SAFETY: submission finished, and the active rows fit the mapped footprint.
        let is_depth = self.format == PixelFormat::Depth32;
        if is_depth && !matches!(f.Format.0, 39..=41) {
            return Err(std::io::Error::other(format!("unrecognized depth-plane footprint {}", f.Format.0)));
        }
        let mut picture = if is_depth {
            // Preserve the sampled depth as little-endian f32, row by row.
            format!("{width} {height}\n").into_bytes()
        } else {
            format!("P6\n{width} {height}\n255\n").into_bytes()
        };
        picture.reserve((width * height) as usize * if is_depth { 4 } else { 3 });
        unsafe {
            self.resource.Map(0, Some(&range), Some(&mut address)).map_err(std::io::Error::other)?;
            let data = std::slice::from_raw_parts(address.cast::<u8>(), byte_range);
            for y in 0..height {
                let row = (y as usize * source_height as usize / height as usize) * pitch;
                for x in 0..width {
                    let offset = row + x as usize * source_width as usize / width as usize * bytes;
                    let pixel = &data[offset..offset + bytes];
                    if is_depth {
                        picture.extend_from_slice(pixel);
                        continue;
                    }
                    let color = self.format.decode(pixel);
                    picture.extend(color.map(|value| {
                        let linear = if value.is_finite() { value.max(0.0) } else { 0.0 };
                        ((linear / (1.0 + linear)).sqrt() * 255.0).round() as u8
                    }));
                }
            }
            self.resource.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        }
        std::fs::write(path, picture)
    }
}

struct Timer {
    heap: ID3D12QueryHeap,
    readback: ID3D12Resource,
}

impl Timer {
    fn new(host: &crate::host::Host) -> Option<Self> {
        let description = D3D12_QUERY_HEAP_DESC {
            Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
            Count: 2,
            NodeMask: 0,
        };
        // SAFETY: a timestamp query heap on the same device as the list.
        let mut heap = None;
        unsafe { host.device.CreateQueryHeap(&description, &mut heap) }.ok()?;
        let readback = host.read_back_buffer(16)?;
        Some(Self { heap: heap?, readback })
    }

    fn milliseconds(&self, frequency: u64) -> Option<f64> {
        let mut data = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: 16 };
        // SAFETY: the list resolved these two timestamps and has completed.
        unsafe {
            self.readback.Map(0, Some(&range), Some(&mut data)).ok()?;
            let points = data.cast::<[u64; 2]>().read();
            self.readback.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            Some(points[1].checked_sub(points[0])? as f64 * 1000.0 / frequency.max(1) as f64)
        }
    }
}

pub(crate) struct Sample {
    id: u32,
    ms: u64,
    present_hint: u64,
    before: ReadBack,
    after: Option<ReadBack>,
    depth: Option<ReadBack>,
    timer: Option<Timer>,
    announced: AtomicBool,
}

impl Drop for Sample {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Relaxed);
    }
}

struct Job {
    sample: Arc<Sample>,
    fence: ID3D12Fence,
    signal: u64,
    frequency: u64,
}

fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER.get_or_init(|| std::env::var_os("VICTORY_FSR_PAIR_DIR").map(PathBuf::from)).as_deref()
}

fn sender() -> Option<&'static mpsc::Sender<Job>> {
    static WORKER: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let folder = folder()?.to_owned();
        std::fs::create_dir_all(&folder).ok()?;
        let (send, recv) = mpsc::channel::<Job>();
        std::thread::Builder::new().name("FSR color trace".into()).spawn(move || {
            while let Ok(job) = recv.recv() {
                let started = Instant::now();
                // SAFETY: this fence is retained by the job.
                while unsafe { job.fence.GetCompletedValue() } < job.signal
                    && started.elapsed() < Duration::from_secs(8)
                {
                    std::thread::sleep(Duration::from_millis(1));
                }
                // A removed device reports u64::MAX.
                let completed = unsafe { job.fence.GetCompletedValue() };
                if completed < job.signal || completed == u64::MAX {
                    continue;
                }
                let sample = &job.sample;
                let Some(after) = &sample.after else { continue };
                let base = format!("{:04}-{:07}-p{:06}", sample.id, sample.ms, sample.present_hint);
                let saved = sample.before.save(&folder.join(format!("{base}-before.ppm")))
                    .and_then(|()| after.save(&folder.join(format!("{base}-after.ppm"))));
                if let Some(depth) = &sample.depth {
                    if let Err(error) = depth.save(&folder.join(format!("{base}-depth.f32"))) {
                        tracing::warn!(sample = sample.id, %error, "FSR depth capture failed");
                    }
                }
                let gpu_ms = sample.timer.as_ref().and_then(|timer| timer.milliseconds(job.frequency));
                match saved {
                    Ok(()) => tracing::info!(sample = sample.id, at_ms = sample.ms, ?gpu_ms,
                        "paired FSR color capture"),
                    Err(error) => tracing::warn!(sample = sample.id, %error, "FSR color capture failed"),
                }
            }
        }).ok()?;
        Some(send)
    }).as_ref()
}

pub(crate) fn enabled() -> bool {
    folder().is_some()
}

pub(crate) fn dispatch(
    host_list: &HostList,
    color: Target<'_>,
    depth: Target<'_>,
    output: Target<'_>,
    run: impl FnOnce() -> u32,
) -> u32 {
    if !enabled() || !crate::popwatch::on() || SAMPLES.load(Relaxed) >= MAX_SAMPLES {
        return run();
    }
    let Some(host) = crate::host::host() else { return run() };
    let Some(color_format) = PixelFormat::for_texture(color.0) else { return run() };
    let Some(output_format) = PixelFormat::for_texture(output.0) else { return run() };
    if sender().is_none()
        || IN_FLIGHT.fetch_update(Relaxed, Relaxed, |n| (n < MAX_IN_FLIGHT).then_some(n + 1)).is_err()
    {
        return run();
    }
    let id = SAMPLES.fetch_add(1, Relaxed);
    let at_ms = crate::host::now_ms();
    let native_list = &*host_list.list;
    let Some(before) = ReadBack::record(&host.device, native_list, color, color_format) else {
        IN_FLIGHT.fetch_sub(1, Relaxed);
        return run();
    };
    static DEPTH: OnceLock<bool> = OnceLock::new();
    let want_depth = *DEPTH.get_or_init(|| std::env::var_os("VICTORY_FSR_DEPTH").is_some_and(|v| v == "1"));
    // SAFETY: the provider's depth resource is still retained by the recording.
    let depth = if want_depth && matches!(unsafe { depth.0.GetDesc() }.Format.0, 19 | 20 | 39..=41) {
        ReadBack::record(&host.device, native_list, depth, PixelFormat::Depth32)
    } else {
        None
    };
    let timer = Timer::new(host);
    if let Some(timer) = &timer {
        // SAFETY: the list and both queries live through submission.
        unsafe { native_list.EndQuery(&timer.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
    }
    let code = run();
    if let Some(timer) = &timer {
        // SAFETY: two timestamps on the same direct queue; the target is readback memory.
        unsafe {
            native_list.EndQuery(&timer.heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            native_list.ResolveQueryData(&timer.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &timer.readback, 0);
        }
    }
    let after = if code == 0 {
        ReadBack::record(&host.device, native_list, output, output_format)
    } else {
        None
    };
    // Keep even an incomplete capture alive since its first copy was recorded.
    host_list.keep_fsr_sample(Arc::new(Sample {
        id, ms: at_ms, present_hint: crate::queue::presented() + 1,
        before, after, depth, timer, announced: AtomicBool::new(false),
    }));
    code
}

pub(crate) fn submitted(sample: &Arc<Sample>, fence: &ID3D12Fence, signal: u64, frequency: u64) {
    if sample.after.is_none() || sample.announced.swap(true, Relaxed) {
        return;
    }
    if let Some(send) = sender() {
        let _ = send.send(Job { sample: sample.clone(), fence: fence.clone(), signal, frequency });
    }
}
