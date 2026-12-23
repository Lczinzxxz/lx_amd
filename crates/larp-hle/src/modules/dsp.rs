//! The console's audio DSP (`chad.dll`): streams that convolve blocks of
//! float samples with an impulse response (reverb), or run other block
//! transforms, on a coprocessor.
//!
//! A title connects once with a memory block for the DSP, activates
//! streams, and submits one command per block (gains, an input and an
//! output buffer). Activation hands back a status block whose second word is
//! the ticket of the last completed command and whose fourth is its result;
//! the title checks it one block later and treats a late command as an
//! overrun. Commands complete when submitted here.
//!
//! Mono 1024-sample convolution streams are computed on the CPU using
//! partitioned frequency-domain convolution with a 2048-point radix-2 FFT.
//! Unsupported stream kinds, channel counts, or block sizes output silence.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use super::audio::{AudioWorker, async_audio_requested};
use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

#[cfg(target_arch = "x86_64")]
mod avx2;

const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;

const CONVOLUTION: u32 = 1;
/// Option bits that need a stereo stream, and one convolution refuses.
const STEREO_OPTIONS: u32 = 2 | 8;
const NOT_FOR_CONVOLUTION: u32 = 4;

const BLOCK_SIZE: usize = 1024;
const FFT_SIZE: usize = 2048;
const HALF_BINS: usize = 1024;
const FFT_LOG2: u32 = 11;
const IR_SENTINEL: u32 = 0xFFFF_ACE1;
// The longest title response is below 0x40000 floats. Cap the declared
// size before creating a slice or allocating the convolution buffers.
const MAX_IR_FLOATS: u32 = 0x8_0000;
const IFFT_SCALE: f32 = 2.0 / (FFT_SIZE as f32);

// AVX2 loads adjacent interleaved real and imaginary f32 values.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Complex {
    re: f32,
    im: f32,
}

impl Complex {
    const ZERO: Self = Self { re: 0.0, im: 0.0 };

    #[inline]
    fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }

    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Self {
            re: self.re * rhs.re - self.im * rhs.im,
            im: self.re * rhs.im + self.im * rhs.re,
        }
    }

    #[inline]
    fn mul_add_to(&self, rhs: Self, acc: &mut Self) {
        acc.re += self.re * rhs.re - self.im * rhs.im;
        acc.im += self.re * rhs.im + self.im * rhs.re;
    }
}

type Spectrum = [Complex; HALF_BINS];

#[derive(Clone, Copy)]
enum ConvolutionKernel {
    Scalar,
    #[cfg(target_arch = "x86_64")]
    Avx2,
}

impl ConvolutionKernel {
    fn detect() -> Self {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            return Self::Avx2;
        }
        Self::Scalar
    }
}

struct FftPlan {
    bit_rev: [u16; FFT_SIZE],
    fwd_twiddles: Vec<Complex>,
    inv_twiddles: Vec<Complex>,
}

static FFT_PLAN: OnceLock<FftPlan> = OnceLock::new();

/// What the computed convolutions are scaled by: `LARP_DSP_GAIN`, else 1
/// (unchanged; `2` makes TVs and phone calls louder against the mix).
fn gain_of(value: Option<&str>) -> f32 {
    value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|g| g.is_finite() && *g >= 0.0).unwrap_or(1.0)
}

fn gain() -> f32 {
    static GAIN_SET: OnceLock<f32> = OnceLock::new();
    *GAIN_SET.get_or_init(|| gain_of(std::env::var("LARP_DSP_GAIN").ok().as_deref()))
}

#[cfg(test)]
#[test]
fn the_convolution_gain_is_one_unless_set() {
    assert_eq!(gain_of(None), 1.0);
    assert_eq!(gain_of(Some(" 1.5 ")), 1.5);
    assert_eq!(gain_of(Some("x")), 1.0);
    assert_eq!(gain_of(Some("-1")), 1.0);
}

fn fft_plan() -> &'static FftPlan {
    FFT_PLAN.get_or_init(|| {
        let mut bit_rev = [0u16; FFT_SIZE];
        let shift = u16::BITS - FFT_LOG2;
        for i in 0..FFT_SIZE {
            bit_rev[i] = (i as u16).reverse_bits() >> shift;
        }
        let mut fwd_twiddles = Vec::with_capacity(FFT_SIZE - 1);
        let mut inv_twiddles = Vec::with_capacity(FFT_SIZE - 1);
        for stage in 0..FFT_LOG2 {
            let half = 1usize << stage;
            let len = (half << 1) as f64;
            for k in 0..half {
                let angle = 2.0 * std::f64::consts::PI * (k as f64) / len;
                let (sin, cos) = angle.sin_cos();
                fwd_twiddles.push(Complex {
                    re: cos as f32,
                    im: -sin as f32,
                });
                inv_twiddles.push(Complex {
                    re: cos as f32,
                    im: sin as f32,
                });
            }
        }
        FftPlan {
            bit_rev,
            fwd_twiddles,
            inv_twiddles,
        }
    })
}

/// In-place radix-2 DIT FFT (unnormalized for both forward and inverse).
fn fft(buf: &mut [Complex; FFT_SIZE], inverse: bool, kernel: ConvolutionKernel) {
    let plan = fft_plan();
    for i in 0..FFT_SIZE {
        let j = plan.bit_rev[i] as usize;
        if i < j {
            buf.swap(i, j);
        }
    }
    let twiddles_all = if inverse {
        &plan.inv_twiddles
    } else {
        &plan.fwd_twiddles
    };
    for stage in 0..FFT_LOG2 {
        let half = 1usize << stage;
        let twiddles = &twiddles_all[(half - 1)..(half - 1 + half)];
        match kernel {
            #[cfg(target_arch = "x86_64")]
            ConvolutionKernel::Avx2 if half >= avx2::BINS_PER_VECTOR => {
                // SAFETY: the kernel was selected after checking AVX2 support.
                unsafe { avx2::fft_stage(buf, twiddles) };
            }
            _ => {
                for block_start in (0..FFT_SIZE).step_by(half * 2) {
                    for k in 0..half {
                        let i0 = block_start + k;
                        let i1 = i0 + half;
                        let t = buf[i1].mul(twiddles[k]);
                        let u = buf[i0];
                        buf[i0] = Complex {
                            re: u.re + t.re,
                            im: u.im + t.im,
                        };
                        buf[i1] = Complex {
                            re: u.re - t.re,
                            im: u.im - t.im,
                        };
                    }
                }
            }
        }
    }
}

struct ConvolutionState {
    ir_partitions: Vec<Complex>,
    num_partitions: usize,
    ring: Vec<Complex>,
    ring_head: usize,
    fft_buf: Box<[Complex; FFT_SIZE]>,
    kernel: ConvolutionKernel,
}

impl ConvolutionState {
    /// Parses a partitioned frequency-domain IR for mono 1024-sample convolution.
    fn from_desc(desc: &StreamDesc) -> Option<Self> {
        let (kind, frames, channels, ir_floats, ir) =
            (desc.kind, desc.frames, desc.channels, desc.ir_floats, desc.ir);
        if kind != CONVOLUTION
            || channels != 1
            || frames != BLOCK_SIZE as u32
            || ir.is_null()
            || !ir.is_aligned()
            || ir_floats > MAX_IR_FLOATS
        {
            return None;
        }
        let mut num_partitions = (ir_floats as usize) / FFT_SIZE;
        if num_partitions == 0 {
            return None;
        }
        // SAFETY: `ir` is non-null and the title provides at least `ir_floats` f32 values.
        let ir_slice = unsafe { std::slice::from_raw_parts(ir, num_partitions * FFT_SIZE) };
        if ir_slice[(num_partitions - 1) * FFT_SIZE].to_bits() == IR_SENTINEL {
            num_partitions -= 1;
        }
        if num_partitions == 0 {
            return None;
        }
        let mut ir_partitions = Vec::with_capacity(num_partitions * HALF_BINS);
        for p in 0..num_partitions {
            let part = &ir_slice[p * FFT_SIZE..(p + 1) * FFT_SIZE];
            for b in 0..HALF_BINS {
                ir_partitions.push(Complex {
                    re: part[2 * b],
                    im: part[2 * b + 1],
                });
            }
        }
        Some(Self {
            ir_partitions,
            num_partitions,
            ring: vec![Complex::ZERO; num_partitions * HALF_BINS],
            ring_head: 0,
            fft_buf: Box::new([Complex::ZERO; FFT_SIZE]),
            kernel: ConvolutionKernel::detect(),
        })
    }

    fn sum_partitions(&mut self) {
        let (bins, _) = self.fft_buf.split_first_chunk_mut::<HALF_BINS>().unwrap();
        bins.fill(Complex::ZERO);

        let (ring, _) = self.ring.as_chunks::<HALF_BINS>();
        let (ir, _) = self.ir_partitions.as_chunks::<HALF_BINS>();
        let (through_head, after_head) = ring.split_at(self.ring_head + 1);
        let partitions = through_head.iter().rev().chain(after_head.iter().rev()).zip(ir);
        match self.kernel {
            ConvolutionKernel::Scalar => {
                for (x, h) in partitions {
                    for ((bin, x), h) in bins.iter_mut().zip(x).zip(h) {
                        x.mul_add_to(*h, bin);
                    }
                }
            }
            #[cfg(target_arch = "x86_64")]
            ConvolutionKernel::Avx2 => {
                // SAFETY: the kernel was selected after checking AVX2 support.
                unsafe { avx2::sum_partitions(bins, partitions) };
            }
        }
    }

    fn process(&mut self, input: &[f32], output: &mut [f32], gains: [f32; 2]) {
        for i in 0..BLOCK_SIZE {
            self.fft_buf[i] = Complex {
                re: input[i],
                im: 0.0,
            };
        }
        self.fft_buf[BLOCK_SIZE..FFT_SIZE].fill(Complex::ZERO);

        fft(&mut self.fft_buf, false, self.kernel);

        let head_offset = self.ring_head * HALF_BINS;
        self.ring[head_offset..head_offset + HALF_BINS]
            .copy_from_slice(&self.fft_buf[..HALF_BINS]);
        self.sum_partitions();

        self.ring_head = (self.ring_head + 1) % self.num_partitions;

        self.fft_buf[HALF_BINS] = Complex::ZERO;
        for b in 1..HALF_BINS {
            self.fft_buf[FFT_SIZE - b] = self.fft_buf[b].conj();
        }

        fft(&mut self.fft_buf, true, self.kernel);

        let gain_start = gains[0];
        let gain_step = (gains[1] - gains[0]) / (BLOCK_SIZE as f32);
        for i in 0..BLOCK_SIZE {
            let gain = gain_start + gain_step * (i as f32);
            output[i] = self.fft_buf[BLOCK_SIZE + i].re * IFFT_SCALE * gain;
        }
    }
}

pub struct Dsp {
    max_streams: u32,
    active: Mutex<u32>,
    worker: Option<AudioWorker<DspJob>>,
}

/// What activation describes.
#[repr(C, packed)]
pub struct StreamDesc {
    kind: u32,
    options: u32,
    frames: u32,
    channels: u32,
    ir_floats: u32,
    ir: *const f32,
}

/// The status block a stream's owner polls.
#[repr(C)]
pub struct Status {
    submitted: AtomicU32,
    completed: AtomicU32,
    reserved: u32,
    result: AtomicI32,
}

pub struct Stream {
    dsp: *mut Dsp,
    frames: u32,
    channels: u32,
    shared: Arc<StreamWork>,
}

struct StreamWork {
    status: Status,
    convolution: Option<Mutex<ConvolutionState>>,
    in_flight: Mutex<u32>,
    space: Condvar,
    buffers: Mutex<Vec<Box<[f32; BLOCK_SIZE]>>>,
}

impl StreamWork {
    fn publish(&self, ticket: u32, result: HRESULT) {
        self.status.result.store(result, Ordering::Relaxed);
        self.status.completed.store(ticket, Ordering::Release);
    }
}

struct DspJob {
    stream: Arc<StreamWork>,
    input: Option<Box<[f32; BLOCK_SIZE]>>,
    output: usize,
    gains: [f32; 2],
    samples: usize,
    ticket: u32,
}

impl DspJob {
    fn complete(mut self) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.mix()))
            .map_or(0x8000_4005_u32 as i32, |()| S_OK);
        if let Some(input) = self.input.take() {
            self.stream.buffers.lock().unwrap_or_else(|e| e.into_inner()).push(input);
        }
        let mut pending = self.stream.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        self.stream.publish(self.ticket, result);
        *pending -= 1;
        self.stream.space.notify_all();
    }

    fn mix(&self) {
        if self.output == 0 {
            return;
        }
        // SAFETY: the title retains the output until its DSP ticket is completed.
        let output = unsafe { std::slice::from_raw_parts_mut(self.output as *mut f32, self.samples) };
        if let (Some(input), Some(convolution)) = (&self.input, &self.stream.convolution) {
            convolution.lock().unwrap_or_else(|e| e.into_inner()).process(input.as_slice(), output, self.gains.map(|g| g * gain()));
        } else {
            output.fill(0.0);
        }
    }
}

/// One block of work.
#[repr(C)]
pub struct Command {
    gains: [f32; 2],
    input: *const f32,
    output: *mut f32,
    reserved: u64,
}

pub extern "system" fn XDspConnectWithMaximumStreamLimit(
    base: *mut c_void,
    base_length: u32,
    ir_seconds: u32,
    max_streams: u32,
    max_channels: u32,
    out: *mut *mut Dsp,
) -> HRESULT {
    connect(base, base_length, ir_seconds, max_streams, max_channels, out, async_audio_requested())
}

fn connect(
    base: *mut c_void,
    base_length: u32,
    ir_seconds: u32,
    max_streams: u32,
    max_channels: u32,
    out: *mut *mut Dsp,
    asynchronous: bool,
) -> HRESULT {
    if base.is_null()
        || !(0x1_0000..=0x1F40_0000).contains(&base_length)
        || ir_seconds > 0x80
        || max_streams > 0x100
        || max_channels > 2
    {
        return E_INVALIDARG;
    }
    if out.is_null() {
        return E_POINTER;
    }
    tracing::debug!(
        base_length,
        ir_seconds,
        max_streams,
        max_channels,
        "audio DSP: connected"
    );
    let dsp = Box::new(Dsp {
        max_streams,
        active: Mutex::new(0),
        worker: if asynchronous {AudioWorker::start("lx-dsp", DspJob::complete)} else {None},
    });
    // SAFETY: checked non-null.
    unsafe { out.write(Box::into_raw(dsp)) };
    S_OK
}

pub extern "system" fn XDspDisconnect(dsp: *mut Dsp) -> HRESULT {
    if dsp.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XDspConnectWithMaximumStreamLimit`; disconnected
    // once, after its streams.
    let mut dsp = unsafe { Box::from_raw(dsp) };
    if let Some(worker) = dsp.worker.take() {
        worker.finish();
    }
    S_OK
}

fn valid(desc: &StreamDesc) -> bool {
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    let shape = if kind == CONVOLUTION {
        (1..=2).contains(&channels)
            && matches!(frames, 0x200 | 0x400)
            && options & NOT_FOR_CONVOLUTION == 0
    } else {
        channels == 1 && matches!(frames, 0x200 | 0x400 | 0x800)
    };
    shape && (options & STEREO_OPTIONS == 0 || channels == 2)
}

pub extern "system" fn XDspActivate(
    dsp: *mut Dsp,
    desc: *const StreamDesc,
    status: *mut *const Status,
    stream: *mut *mut Stream,
) -> HRESULT {
    if status.is_null() || stream.is_null() {
        return E_POINTER;
    }
    if dsp.is_null() || desc.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes its description.
    let desc = unsafe { &*desc };
    if !valid(desc) {
        return E_INVALIDARG;
    }
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    tracing::trace!(
        kind,
        options,
        frames,
        channels,
        "audio DSP stream: activated"
    );
    {
        // SAFETY: a connection from `XDspConnectWithMaximumStreamLimit`.
        let dsp = unsafe { &*dsp };
        let mut active = dsp.active.lock().unwrap_or_else(|e| e.into_inner());
        if *active >= dsp.max_streams {
            return E_OUTOFMEMORY;
        }
        *active += 1;
    }
    let new = Box::new(Stream {
        dsp,
        frames: desc.frames,
        channels: desc.channels,
        shared: Arc::new(StreamWork {
            status: Status {
                submitted: AtomicU32::new(0),
                completed: AtomicU32::new(0),
                reserved: 0,
                result: AtomicI32::new(S_OK),
            },
            convolution: ConvolutionState::from_desc(desc).map(Mutex::new),
            in_flight: Mutex::new(0),
            space: Condvar::new(),
            buffers: Mutex::new(Vec::new()),
        }),
    });
    // SAFETY: checked non-null.
    unsafe {
        status.write(&new.shared.status);
        stream.write(Box::into_raw(new));
    }
    S_OK
}

pub extern "system" fn XDspDeactivate(stream: *mut Stream) -> HRESULT {
    if stream.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XDspActivate`; deactivated once.
    let stream = unsafe { Box::from_raw(stream) };
    let pending = stream.shared.in_flight.lock().unwrap_or_else(|e| e.into_inner());
    let pending = stream.shared.space.wait_while(pending, |n| *n != 0).unwrap_or_else(|e| e.into_inner());
    drop(pending);
    // SAFETY: the connection outlives its streams.
    let dsp = unsafe { &*stream.dsp };
    *dsp.active.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    S_OK
}

/// Completes one mixer block synchronously or queues it on the DSP worker.
pub extern "system" fn XDspSubmitCommand(
    stream: *mut Stream,
    command: *const Command,
    ticket: *mut u32,
) -> HRESULT {
    if stream.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: live DSP stream, its connection, and the caller's command.
    let (stream, command) = unsafe { (&*stream, &*command) };
    let dsp = unsafe { &*stream.dsp };
    let shared = &stream.shared;
    let worker = dsp.worker.as_ref().filter(|_| shared.convolution.is_some());
    let mut pending = shared.in_flight.lock().unwrap_or_else(|e| e.into_inner());
    if worker.is_some() {
        // The title can submit a second block while its first completes.
        pending = shared.space.wait_while(pending, |n| *n >= 2).unwrap_or_else(|e| e.into_inner());
    }
    let next = shared.status.submitted.load(Ordering::Relaxed).wrapping_add(1);
    shared.status.submitted.store(next, Ordering::Release);
    if !ticket.is_null() {
        // SAFETY: optional out parameter.
        unsafe { ticket.write(next) };
    }
    let samples = (stream.frames * stream.channels) as usize;
    if let Some(worker) = worker {
        let input = if command.input.is_null() || command.output.is_null() {
            None
        } else {
            let mut block = shared.buffers.lock().unwrap_or_else(|e| e.into_inner()).pop()
                .unwrap_or_else(|| Box::new([0.0; BLOCK_SIZE]));
            // SAFETY: convolution commands supply a block of this size; the
            // worker keeps our own input copy and the title's completion ticket.
            unsafe { std::ptr::copy_nonoverlapping(command.input, block.as_mut_ptr(), BLOCK_SIZE) };
            Some(block)
        };
        *pending += 1;
        let queued = worker.submit(DspJob {
            stream: Arc::clone(shared),
            input,
            output: command.output as usize,
            gains: command.gains,
            samples,
            ticket: next,
        });
        drop(pending);
        if let Err(job) = queued {
            job.complete();
        }
    } else {
        if !command.output.is_null() {
            if let Some(conv) = &shared.convolution
                && !command.input.is_null()
            {
                // SAFETY: the caller supplies a convolution input and output
                // of BLOCK_SIZE samples each. Copy before borrowing the output
                // so an in-place command also works.
                let mut input = [0.0; BLOCK_SIZE];
                let output = unsafe {
                    std::ptr::copy_nonoverlapping(command.input, input.as_mut_ptr(), BLOCK_SIZE);
                    std::slice::from_raw_parts_mut(command.output, BLOCK_SIZE)
                };
                conv.lock().unwrap_or_else(|e| e.into_inner()).process(&input, output, command.gains.map(|g| g * gain()));
            } else {
                // SAFETY: the title's output holds one block of this stream.
                unsafe { std::ptr::write_bytes(command.output, 0, samples) };
            }
        }
        shared.publish(next, S_OK);
    }
    S_OK
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dsp",
        dlls: &["chad.dll"],
        exports: vec![
            hle_export!(XDspConnectWithMaximumStreamLimit),
            hle_export!(XDspDisconnect),
            hle_export!(XDspActivate),
            hle_export!(XDspDeactivate),
            hle_export!(XDspSubmitCommand),
        ],
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn async_dsp_finishes_queued_blocks_before_deactivation() {
        let mut memory = vec![0u8; 0x1_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(connect(memory.as_mut_ptr().cast(), memory.len() as u32, 1, 1, 1, &mut dsp, true), S_OK);
        // SAFETY: a successful connect produced the handle.
        assert!(unsafe { &*dsp }.worker.is_some());
        let mut ir = [0.0f32; FFT_SIZE];
        ir[2 * 4] = 1.0;
        let desc = make_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &ir);
        let mut status = std::ptr::null();
        let mut stream = std::ptr::null_mut();
        assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
        let mut input = [0.0f32; BLOCK_SIZE];
        input[0] = 1.0;
        let mut output = [[0.0f32; BLOCK_SIZE]; 4];
        for (i, block) in output.iter_mut().enumerate() {
            let cmd = Command { gains: [1.0, 1.0], input: input.as_ptr(), output: block.as_mut_ptr(), reserved: 0 };
            let mut ticket = 0;
            assert_eq!(XDspSubmitCommand(stream, &cmd, &mut ticket), S_OK);
            assert_eq!(ticket, i as u32 + 1);
        }
        assert_eq!(XDspDeactivate(stream), S_OK);
        let mut reference = ConvolutionState::from_desc(&desc).unwrap();
        let mut expected = [[0.0f32; BLOCK_SIZE]; 4];
        for block in &mut expected {
            reference.process(&input, block, [1.0, 1.0]);
        }
        assert_eq!(output, expected);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    use super::*;

    fn make_desc(kind: u32, frames: u32, channels: u32, ir: &[f32]) -> StreamDesc {
        StreamDesc {
            kind,
            options: 0,
            frames,
            channels,
            ir_floats: ir.len() as u32,
            ir: if ir.is_empty() {
                std::ptr::null()
            } else {
                ir.as_ptr()
            },
        }
    }

    #[test]
    fn convolution_bin_scale_and_gain_ramp() {
        let mut ir = vec![0.0f32; FFT_SIZE];
        ir[2 * 4] = 1.0;

        let desc = make_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &ir);
        let mut conv = ConvolutionState::from_desc(&desc).expect("mono 1024 convolution");

        let mut input = vec![0.0f32; BLOCK_SIZE];
        input[0] = 1.0;
        let mut output = vec![0.0f32; BLOCK_SIZE];

        conv.process(&input, &mut output, [0.25, 0.75]);

        for (i, &sample) in output.iter().enumerate() {
            let n = (BLOCK_SIZE + i) as f32;
            let gain = 0.25 + 0.5 * (i as f32 / BLOCK_SIZE as f32);
            let expected =
                2.0 * (2.0 * std::f32::consts::PI * 4.0 * n / FFT_SIZE as f32).cos()
                    * IFFT_SCALE
                    * gain;
            assert!(
                (sample - expected).abs() < 1e-5,
                "sample {i}: got {sample}, expected {expected}"
            );
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_convolution_matches_scalar_bit_for_bit() {
        if !matches!(ConvolutionKernel::detect(), ConvolutionKernel::Avx2) {
            return;
        }

        let mut seed = 0x73AD_520Bu32;
        let mut sample = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed as i32 >> 8) as f32 / 8_388_608.0
        };
        for partitions in [1, 2, 3, 17] {
            let mut ir: Vec<_> = (0..partitions * FFT_SIZE).map(|_| sample()).collect();
            ir[0] = -0.0;
            ir[1] = f32::from_bits(1);
            ir[FFT_SIZE - 1] = -f32::from_bits(1);
            let desc = make_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &ir);
            let mut simd = ConvolutionState::from_desc(&desc).unwrap();
            let mut scalar = ConvolutionState::from_desc(&desc).unwrap();
            scalar.kernel = ConvolutionKernel::Scalar;

            let mut expected = [0.0; BLOCK_SIZE];
            let mut actual = [0.0; BLOCK_SIZE];
            for block in 0..2 * partitions + 1 {
                let input = if block % 3 == 1 {
                    [0.0; BLOCK_SIZE]
                } else {
                    std::array::from_fn(|_| sample())
                };
                let gains = [0.25, -0.75];
                scalar.process(&input, &mut expected, gains);
                simd.process(&input, &mut actual, gains);
                assert_eq!(
                    actual.map(f32::to_bits),
                    expected.map(f32::to_bits),
                    "{partitions} partitions, block {block}"
                );
            }
        }
    }

    #[test]
    fn impulse_response_fits_the_supported_partition_budget() {
        let samples = vec![0.0; MAX_IR_FLOATS as usize + FFT_SIZE];
        let at_limit = make_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &samples[..MAX_IR_FLOATS as usize]);
        let supported = ConvolutionState::from_desc(&at_limit).unwrap();
        assert_eq!(supported.num_partitions, MAX_IR_FLOATS as usize / FFT_SIZE);

        let over_limit = make_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &samples);
        assert!(ConvolutionState::from_desc(&over_limit).is_none());
    }

    #[test]
    fn ir_sentinel_skips_final_partition() {
        let mut ir = vec![0.0f32; 2 * FFT_SIZE];
        ir[FFT_SIZE] = f32::from_bits(IR_SENTINEL);
        ir[FFT_SIZE + 2 * 4] = 1.0;

        let desc = make_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &ir);
        let mut conv = ConvolutionState::from_desc(&desc).expect("1 valid partition remains");
        assert_eq!(conv.num_partitions, 1);

        let mut impulse = vec![0.0f32; BLOCK_SIZE];
        impulse[0] = 1.0;
        let zeros = vec![0.0f32; BLOCK_SIZE];
        let mut output = vec![1.0f32; BLOCK_SIZE];

        conv.process(&impulse, &mut output, [1.0, 1.0]);
        assert!(output.iter().all(|&s| s.abs() < 1e-6));

        conv.process(&zeros, &mut output, [1.0, 1.0]);
        assert!(output.iter().all(|&s| s.abs() < 1e-6));

        let mut only_sentinel = vec![0.0f32; FFT_SIZE];
        only_sentinel[0] = f32::from_bits(IR_SENTINEL);
        let empty_desc = make_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &only_sentinel);
        assert!(ConvolutionState::from_desc(&empty_desc).is_none());
    }

    #[test]
    fn spectrum_ring_delays_by_partition() {
        let mut ir = vec![0.0f32; 2 * FFT_SIZE];
        ir[FFT_SIZE + 2 * 4] = 1.0;

        let desc = make_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &ir);
        let mut conv = ConvolutionState::from_desc(&desc).expect("2-partition convolution");

        let mut impulse = vec![0.0f32; BLOCK_SIZE];
        impulse[0] = 1.0;
        let zeros = vec![0.0f32; BLOCK_SIZE];
        let mut output = vec![0.0f32; BLOCK_SIZE];

        conv.process(&impulse, &mut output, [1.0, 1.0]);
        assert!(output.iter().all(|&s| s.abs() < 1e-6));

        conv.process(&zeros, &mut output, [1.0, 1.0]);
        for (i, &sample) in output.iter().enumerate() {
            let n = (BLOCK_SIZE + i) as f32;
            let expected =
                2.0 * (2.0 * std::f32::consts::PI * 4.0 * n / FFT_SIZE as f32).cos() * IFFT_SCALE;
            assert!(
                (sample - expected).abs() < 1e-5,
                "delayed sample {i}: got {sample}, expected {expected}"
            );
        }

        conv.process(&zeros, &mut output, [1.0, 1.0]);
        assert!(output.iter().all(|&s| s.abs() < 1e-6));
    }

    #[test]
    fn unsupported_modes_output_silence_and_publish_completion() {
        let mut dsp_mem = vec![0u8; 0x1_0000];
        let mut dsp = std::ptr::null_mut();
        let hr = XDspConnectWithMaximumStreamLimit(
            dsp_mem.as_mut_ptr().cast(),
            dsp_mem.len() as u32,
            1,
            4,
            2,
            &mut dsp,
        );
        assert_eq!(hr, S_OK);
        assert!(!dsp.is_null());

        for (kind, channels) in [(CONVOLUTION, 2), (2, 1)] {
            let desc = make_desc(kind, BLOCK_SIZE as u32, channels, &[]);
            let mut status_ptr = std::ptr::null();
            let mut stream = std::ptr::null_mut();
            assert_eq!(
                XDspActivate(dsp, &desc, &mut status_ptr, &mut stream),
                S_OK
            );
            assert!(!status_ptr.is_null());
            assert!(!stream.is_null());

            let samples = BLOCK_SIZE * channels as usize;
            let input = vec![1.0f32; samples];
            let mut output = vec![1.0f32; samples];
            let cmd = Command {
                gains: [1.0, 1.0],
                input: input.as_ptr(),
                output: output.as_mut_ptr(),
                reserved: 0,
            };
            let mut ticket = 0u32;
            assert_eq!(XDspSubmitCommand(stream, &cmd, &mut ticket), S_OK);
            assert_eq!(ticket, 1);
            assert!(output.iter().all(|&s| s == 0.0));

            // SAFETY: `status_ptr` points to the stream's live status block until deactivation.
            let status = unsafe { &*status_ptr };
            assert_eq!(status.submitted.load(Ordering::Acquire), 1);
            assert_eq!(status.completed.load(Ordering::Acquire), 1);
            assert_eq!(status.result.load(Ordering::Acquire), S_OK);

            assert_eq!(XDspDeactivate(stream), S_OK);
        }

        assert_eq!(XDspDisconnect(dsp), S_OK);
    }
}
