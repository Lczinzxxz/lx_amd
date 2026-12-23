//! Retired CPU sides of two-sided shadows. The card side is always fresh.
//! LX has one eligible size: the 1 MiB overlap of CARD_LEAST and ac171bd3's
//! maximum. Both branches still use the host's normal card allocation policy.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host;

const SIZE: u64 = 1 << 20;
const MAX_IDLE: usize = 16;
const IDLE: Duration = Duration::from_secs(10);

type Mapped = (ID3D12Resource, *mut u8);

struct Spare {
    buffer: ID3D12Resource,
    data: usize,
    since: Instant,
}

impl Spare {
    fn cleared(self) -> Mapped {
        let data = self.data as *mut u8;
        // SAFETY: the sole resource reference keeps its persistent mapping
        // valid for SIZE bytes. The old shadow and all GPU uses have retired.
        // A new committed allocation reads as zero, including untouched tail.
        unsafe { data.write_bytes(0, SIZE as usize) };
        (self.buffer, data)
    }
}

struct Idle {
    buffers: VecDeque<Spare>,
    pressure: bool,
}

struct StagingPool(Mutex<Idle>);

static POOL: StagingPool = StagingPool::new();

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::exact_on("LARP_RETIRED_STAGING_POOL", "1"))
}

pub(super) fn wants(size: u64) -> bool {
    size == SIZE && enabled() && !host::relieving()
}

pub(super) fn acquire(
    size: u64,
    fresh: impl FnOnce() -> Option<Mapped>,
    card: impl FnOnce() -> Option<ID3D12Resource>,
) -> Option<(Mapped, Option<ID3D12Resource>)> {
    POOL.acquire(wants(size), fresh, card)
}

/// # Safety
/// The old shadow and its GPU work must have retired. `data` must be the
/// persistent, writable SIZE-byte mapping of this committed staging buffer.
pub(super) unsafe fn offer(buffer: ID3D12Resource, data: *mut u8) {
    // SAFETY: the caller supplies the retired buffer and its live mapping.
    unsafe { POOL.offer(buffer, data) };
}

pub(super) fn trim(force: bool) {
    if enabled() {
        let low_ram = !force && !host::host_ram_ok();
        // Recheck the OOM window under the pool lock: a periodic sweep that
        // sampled RAM before an OOM must not reopen the pool during relief.
        POOL.trim(Instant::now(), || force || low_ram || host::relieving());
    }
}

impl StagingPool {
    const fn new() -> Self {
        Self(Mutex::new(Idle { buffers: VecDeque::new(), pressure: false }))
    }

    fn acquire<C>(
        &self,
        reuse: bool,
        fresh: impl FnOnce() -> Option<Mapped>,
        card: impl FnOnce() -> Option<C>,
    ) -> Option<(Mapped, Option<C>)> {
        if reuse && let Some(spare) = self.take() {
            if let Some(on_card) = card() {
                return Some((spare.cleared(), Some(on_card)));
            }
            // A single-sided shadow uses its original fresh allocation.
            // Release the idle spare before asking for more host memory.
            drop(spare);
            return Some((fresh()?, None));
        }
        Some((fresh()?, card()))
    }

    fn take(&self) -> Option<Spare> {
        let spare = {
            let mut idle = self.0.try_lock().ok()?;
            if idle.pressure {
                return None;
            }
            idle.buffers.pop_back()?
        };
        (spare.since.elapsed() < IDLE && host::references(&spare.buffer) == 1).then_some(spare)
    }

    /// # Safety
    /// The caller must provide a retired buffer with a live SIZE-byte
    /// persistent mapping, and no future use by the previous owner.
    unsafe fn offer(&self, buffer: ID3D12Resource, data: *mut u8) -> bool {
        if data.is_null() || host::references(&buffer) != 1 {
            return false;
        }
        let Ok(mut idle) = self.0.try_lock() else {
            return false;
        };
        if idle.pressure || idle.buffers.len() == MAX_IDLE {
            return false;
        }
        idle.buffers.push_back(Spare { buffer, data: data as usize, since: Instant::now() });
        true
    }

    fn trim(&self, now: Instant, under_pressure: impl FnOnce() -> bool) {
        let released = {
            let mut idle = self.0.lock().unwrap_or_else(|e| e.into_inner());
            idle.pressure = under_pressure();
            if idle.pressure {
                std::mem::take(&mut idle.buffers)
            } else {
                let expired = idle.buffers.iter()
                    .take_while(|spare| now.saturating_duration_since(spare.since) >= IDLE)
                    .count();
                idle.buffers.drain(..expired).collect()
            }
        };
        // Releasing a D3D12 resource may call the driver's allocator.
        drop(released);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shadow::{CARD_BYTES, Card, CardWrites, Shadow};
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};
    use windows::core::Interface;

    fn device() -> ID3D12Device {
        let mut device = None;
        // SAFETY: writes one COM reference to a valid output.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.unwrap();
        device.unwrap()
    }

    fn committed(
        device: &ID3D12Device,
        heap: D3D12_HEAP_PROPERTIES,
        flags: D3D12_RESOURCE_FLAGS,
        state: D3D12_RESOURCE_STATES,
    ) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: SIZE,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        };
        let mut resource = None;
        // SAFETY: well-formed buffer description and heap properties.
        unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut resource) }
            .unwrap();
        resource.unwrap()
    }

    // Same committed, persistently mapped WRITE_BACK/L0 buffer as Host::shared_buffer.
    fn fresh_staging(device: &ID3D12Device) -> Mapped {
        let resource = committed(
            device,
            D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COMMON,
        );
        let mut data = std::ptr::null_mut();
        // SAFETY: buffer has one mappable subresource of SIZE bytes.
        unsafe { resource.Map(0, None, Some(&mut data)) }.unwrap();
        assert!(!data.is_null());
        (resource, data.cast())
    }

    #[test]
    #[ignore = "requires a local D3D12 device"]
    fn staging_pool_bounds_expiry_and_pressure() {
        let device = device();
        let pool = StagingPool::new();

        for index in 0..=MAX_IDLE {
            let (buffer, data) = fresh_staging(&device);
            // SAFETY: newly mapped resources have no prior users or GPU work.
            assert_eq!(unsafe { pool.offer(buffer, data) }, index < MAX_IDLE);
        }
        assert_eq!(pool.0.lock().unwrap().buffers.len() as u64 * SIZE, 16 << 20);
        pool.trim(Instant::now() + IDLE, || false);
        assert!(pool.take().is_none());
        assert!(pool.0.lock().unwrap().buffers.is_empty());

        let (buffer, data) = fresh_staging(&device);
        // SAFETY: newly mapped, with no GPU work.
        assert!(unsafe { pool.offer(buffer, data) });
        pool.trim(Instant::now(), || true);
        assert!(pool.0.lock().unwrap().buffers.is_empty());
        let (buffer, data) = fresh_staging(&device);
        // SAFETY: newly mapped, with no GPU work.
        assert!(!unsafe { pool.offer(buffer, data) });
        pool.trim(Instant::now(), || false);
        let (buffer, data) = fresh_staging(&device);
        // SAFETY: newly mapped, with no GPU work.
        assert!(unsafe { pool.offer(buffer, data) });
        assert!(pool.take().is_some());
    }

    #[test]
    #[ignore = "requires a local D3D12 device"]
    fn staging_pool_checks_exclusivity_and_uses_fresh_fallback() {
        let device = device();
        let pool = StagingPool::new();
        let (buffer, data) = fresh_staging(&device);
        let retained = buffer.clone();
        // SAFETY: the fixture holds a COM reference but will do no work on the buffer.
        assert!(!unsafe { pool.offer(buffer, data) });
        assert!(pool.take().is_none());
        // SAFETY: the remaining reference is mapped and has never been submitted.
        assert!(unsafe { pool.offer(retained, data) });
        let retained = pool.0.lock().unwrap().buffers.back().unwrap().buffer.clone();
        assert!(pool.take().is_none(), "a separately retained COM object was reused");
        // SAFETY: the test's last COM reference still owns the live mapping.
        assert!(unsafe { pool.offer(retained, data) });

        let mut allocated = 0;
        let (_, on_card) = pool.acquire(
            true,
            || {
                allocated += 1;
                Some(fresh_staging(&device))
            },
            || None::<()>,
        ).unwrap();
        assert!(on_card.is_none());
        assert_eq!(allocated, 1, "a card refusal must use a fresh single-sided buffer");
        assert!(pool.0.lock().unwrap().buffers.is_empty());

        let failed = pool.acquire(false, || None, || -> Option<()> { panic!("attempted GPU allocation after a staging failure") });
        assert!(failed.is_none());
    }

    fn wait_for(fence: &ID3D12Fence, value: u64) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            // SAFETY: this test owns a reference to the fence.
            let completed = unsafe { fence.GetCompletedValue() };
            assert_ne!(completed, u64::MAX, "D3D12 device removed");
            if completed >= value {
                return;
            }
            assert!(Instant::now() < until, "D3D12 fence timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn expect_readback(readback: &ID3D12Resource, prefix: usize, first: u8, tail: u8) {
        let mut data = std::ptr::null_mut();
        // SAFETY: the test waited for the copy into this SIZE-byte readback buffer.
        unsafe {
            readback.Map(0, None, Some(&mut data)).unwrap();
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), SIZE as usize);
            assert!(bytes[..prefix].iter().all(|&byte| byte == first));
            assert!(bytes[prefix..].iter().all(|&byte| byte == tail));
            readback.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        }
    }

    #[test]
    #[ignore = "requires a local D3D12 device and LARP_RETIRED_STAGING_POOL=1"]
    fn staging_pool_recycles_after_a_fenced_shadow_retires() {
        assert!(wants(SIZE), "enable LARP_RETIRED_STAGING_POOL=1 for this test");
        assert!(POOL.0.lock().unwrap().buffers.is_empty());
        let device = device();
        let (staging, data) = fresh_staging(&device);
        let identity = staging.as_raw();
        let readback = committed(
            &device,
            D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        let mut shadow = Shadow::new(readback.clone(), data, 0, 0x100000, SIZE - 1);
        shadow.card = Some(Card { staging, before: Mutex::default(), writes: CardWrites::default(), size: SIZE });
        CARD_BYTES[0].fetch_add(SIZE, Ordering::Relaxed);
        let shadow = Arc::new(shadow);
        let flight = shadow.clone();
        // SAFETY: owns the queue and commands. Each CPU write happens before
        // submission, and the flight holds the Shadow through GPU completion.
        unsafe {
            data.write_bytes(0xA5, SIZE as usize);
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(
                0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None::<&ID3D12PipelineState>,
            ).unwrap();
            list.CopyBufferRegion(&readback, 0, flight.card_sides().unwrap().0, 0, SIZE);
            list.Close().unwrap();
            let lists = [Some(list.cast::<ID3D12CommandList>().unwrap())];
            let gate: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let done: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.Wait(&gate, 1).unwrap();
            queue.ExecuteCommandLists(&lists);
            let signalled = queue.Signal(&done, 1);
            drop(shadow);
            let while_pending = done.GetCompletedValue() == 0 && POOL.take().is_none();
            gate.Signal(1).unwrap();
            signalled.unwrap();
            wait_for(&done, 1);
            assert!(while_pending, "the staging buffer became available during the flight");
            assert!(POOL.take().is_none(), "a flight still holds the shadow");
            expect_readback(&readback, 4096, 0xA5, 0xA5);
            drop(flight);

            let ((reused, bytes), _) = acquire(SIZE, || panic!("retired staging not reused"), || Some(readback.clone())).unwrap();
            assert_eq!(reused.as_raw(), identity);
            assert_eq!(bytes, data);
            std::slice::from_raw_parts_mut(bytes, 4096).fill(0x3C);
            queue.ExecuteCommandLists(&lists);
            queue.Signal(&done, 2).unwrap();
            wait_for(&done, 2);
            expect_readback(&readback, 4096, 0x3C, 0);
        }
    }

    fn sample(device: &ID3D12Device, pool: &StagingPool, reuse: bool, written: usize, cycles: usize) -> (f64, usize) {
        let begin = Instant::now();
        let mut fresh = 0;
        for _ in 0..cycles {
            let ((buffer, data), _) = pool.acquire(
                reuse,
                || {
                    fresh += 1;
                    Some(fresh_staging(device))
                },
                || Some(()),
            ).unwrap();
            // SAFETY: there is one owner of this mapped buffer and no GPU work.
            unsafe { data.write_bytes(0x5A, written) };
            std::hint::black_box(data);
            if reuse {
                // SAFETY: no GPU work or other owner holds this mapped buffer.
                assert!(unsafe { pool.offer(buffer, data) });
            }
        }
        (begin.elapsed().as_secs_f64() * 1_000_000.0 / cycles as f64, fresh)
    }

    #[test]
    #[ignore = "isolated D3D12 staging microbenchmark"]
    fn staging_pool_measure_fresh_and_reused() {
        const ROUNDS: usize = 7;
        const CYCLES: usize = 128;
        let device = device();
        // SAFETY: plain DXGI queries for the device already created.
        let adapter: IDXGIAdapter1 = unsafe {
            CreateDXGIFactory1::<IDXGIFactory4>().unwrap().EnumAdapterByLuid(device.GetAdapterLuid()).unwrap()
        };
        let description = unsafe { adapter.GetDesc1() }.unwrap().Description;
        let len = description.iter().position(|&ch| ch == 0).unwrap_or(description.len());
        println!("adapter={}", String::from_utf16_lossy(&description[..len]));
        for written in [4096, SIZE as usize] {
            let fresh = StagingPool::new();
            let reused = StagingPool::new();
            sample(&device, &fresh, false, written, 8);
            sample(&device, &reused, true, written, 8);
            let mut baseline_us = Vec::new();
            let mut reused_us = Vec::new();
            let mut fresh_allocations = [0, 0];
            for round in 0..ROUNDS {
                for reuse in [round % 2 == 1, round % 2 == 0] {
                    let pool = if reuse { &reused } else { &fresh };
                    let (us, count) = sample(&device, pool, reuse, written, CYCLES);
                    fresh_allocations[usize::from(reuse)] += count;
                    if reuse { reused_us.push(us) } else { baseline_us.push(us) }
                }
            }
            baseline_us.sort_unstable_by(f64::total_cmp);
            reused_us.sort_unstable_by(f64::total_cmp);
            assert_eq!(fresh_allocations, [ROUNDS * CYCLES, 0]);
            println!(
                "written={written} cycles={} fresh={:.2}us reused={:.2}us committed={fresh_allocations:?}",
                ROUNDS * CYCLES, baseline_us[ROUNDS / 2], reused_us[ROUNDS / 2],
            );
        }
    }
}
