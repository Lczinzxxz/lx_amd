//! `pengvin win-check`: what the port needs of Windows and of the card, tried without a title.
// From k7Ysh5A41's Windows port, but for the memory's parts.
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::FromRawHandle;

use anyhow::{Context, Result, anyhow, ensure};

use crate::run::{channel, spec::Spec};

const MESSAGE: &str = "PengVIn Windows / Übergabe";
const ACK: &[u8] = b"PV-OK";

pub fn child(handoff_fd: u64, channel_fd: u64) -> Result<()> {
    ensure!(handoff_fd != channel_fd && handoff_fd != 0 && channel_fd != 0, "invalid handoff");
    let message = channel::handoff::<String>(handoff_fd).map_err(anyhow::Error::msg)?;
    ensure!(message == MESSAGE, "handoff contents did not match");
    // Use the disposable child: its synthetic title must not affect the Vulkan checks.
    // Keep the check bounded even if a regression locks the wait queue.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(check_startup_waits()); });
    rx.recv_timeout(std::time::Duration::from_secs(10)).context("Windows thread startup timeout")??;
    pengvin_loader::check_windows_seh().context("Windows title exception dispatch")?;
    pengvin_loader::check_windows_tls().context("Windows title TLS")?;
    // SAFETY: Spec transfers ownership of the child's inherited pipe handle.
    let mut writer = unsafe { File::from_raw_handle(channel_fd as usize as *mut _) };
    writer.write_all(ACK)?;
    Ok(())
}

fn check_startup_waits() -> Result<()> {
    use pengvin_linux::wait::{self, Ended, Event, Semaphore};
    use pengvin_win32::{sync, thread};
    use std::ptr;
    use std::time::Duration;

    static RELEASE: Event = Event::new(false, false);
    unsafe extern "win64" fn worker(_: *mut std::ffi::c_void) -> u32 {
        if RELEASE.wait(Some(Duration::from_secs(5))) { 42 } else { 1 }
    }
    let mut tid = 0;
    // SAFETY: no pointers to caller data escape, and the worker ignores its argument.
    let handle = unsafe {
        thread::CreateThread(ptr::null(), 0, Some(worker), ptr::null_mut(),
            thread::CREATE_SUSPENDED, &mut tid)
    };
    ensure!(!handle.is_null(), "CREATE_SUSPENDED failed");
    ensure!(thread::SuspendThread(handle) == 1, "nested suspend lost the initial count");
    ensure!(thread::ResumeThread(handle) == 2, "first resume returned the wrong count");
    ensure!(thread::startup_counts() == (0, 1) && sync::WaitForSingleObject(handle, 20) == sync::WAIT_TIMEOUT,
        "worker did not stay suspended");
    ensure!(thread::ResumeThread(handle) == 1, "final resume did not open the startup gate");
    let prefix = format!("tid {tid} ");
    let start = std::time::Instant::now();
    while !wait::standing(Duration::ZERO).iter().any(|w| w.starts_with(&prefix) && w.contains("auto-reset event")) {
        ensure!(start.elapsed() < Duration::from_secs(3), "worker did not reach its event");
        std::thread::sleep(Duration::from_millis(2));
    }
    RELEASE.set();
    ensure!(sync::WaitForSingleObject(handle, 3000) == sync::WAIT_OBJECT_0, "worker never finished");
    ensure!(!wait::standing(Duration::ZERO).iter().any(|w| w.starts_with(&prefix)), "stale wait");
    let mut code = 0;
    // SAFETY: writable local and a live handle to the completed thread.
    let ok = unsafe { thread::GetExitCodeThread(handle, &mut code) };
    sync::CloseHandle(handle);
    ensure!(ok != 0 && code == 42 && thread::startup_counts() == (1, 0), "worker exit status");

    // An address wait is invisible to the event/semaphore wait table.
    use std::sync::atomic::{AtomicU32, Ordering};
    static WORD: AtomicU32 = AtomicU32::new(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let expected = 0u32;
        tx.send(thread::GetCurrentThreadId()).unwrap();
        // SAFETY: the word and its expected value are live through the wait.
        unsafe { sync::WaitOnAddress(WORD.as_ptr().cast(), (&raw const expected).cast(), 4, 3000) }
    });
    let parked = rx.recv_timeout(Duration::from_secs(2))?;
    let start = std::time::Instant::now();
    while sync::waiting_address(parked) != Some(WORD.as_ptr() as usize) {
        ensure!(start.elapsed() < Duration::from_secs(2), "address wait not visible");
        std::thread::sleep(Duration::from_millis(1));
    }
    WORD.store(1, Ordering::Release);
    sync::WakeByAddressSingle(WORD.as_ptr().cast());
    ensure!(worker.join().ok() == Some(sync::TRUE) && sync::waiting_address(parked).is_none(),
        "address signal or waiter cleanup failed");

    // The first objects are consumable. When the last one isn't ready,
    // returning the earlier signals must not deadlock or lose either.
    let event = Event::new(false, true);
    let units = Semaphore::new(1, 1);
    let last = Event::new(true, false);
    let all = || wait::wait(&[&event, &units, &last], true, None, Some(Duration::from_millis(20)));
    ensure!(all() == Ended::TimedOut && event.is_set() && units.count() == 1, "partial wait-all");
    last.set();
    ensure!(all() == Ended::All { abandoned: false } && !event.is_set() && units.count() == 0,
        "wait-all did not take both signals");
    Ok(())
}

fn round_trip() -> Result<()> {
    let mut prepared = Spec {
        unit: None,
        exe: std::env::current_exe()?,
        command: "win-check-child",
        env: Default::default(),
        handoff: MESSAGE,
        channel: true,
        inherit: vec![],
        tail: vec![],
    }.prepare().map_err(|error| anyhow!("{error}"))?;
    let mut child = prepared.command.spawn()?;
    let (mut reader, writer) = prepared.channel.take().context("missing return pipe")?;
    drop(writer);
    drop(prepared);
    // The reply is five bytes, so waiting before reading cannot fill the pipe.
    let status = child.wait()?;
    ensure!(status.success(), "handoff child exited with {status}");
    let mut received = [0; ACK.len()];
    reader.read_exact(&mut received)?;
    ensure!(received == ACK, "return pipe contents did not match");
    eprintln!("Windows CREATE_SUSPENDED / nested resume / wait-all OK");
    eprintln!("Windows startup / thread CPU time / address wait OK");
    eprintln!("Windows SEH / thread name / vectored handler / resume / backtrace OK");
    eprintln!("Windows title callers / native stack walk OK");
    eprintln!("Windows host / title TLS slot zero / two threads OK");
    Ok(())
}

fn memory() -> Result<()> {
    use pengvin_linux::mem::{self, Access, Owner, Place};
    const SIZE: usize = 64 << 10;
    let base = mem::reserve(Place::Anywhere, SIZE, SIZE, Owner::Ours)
        .map_err(|e| anyhow!("reserve: {e}"))?;
    let test = (|| -> Result<()> {
        ensure!(mem::SPACE.contains(&base) && base % SIZE == 0, "invalid reservation {base:#x}");
        mem::commit(base, SIZE, Access::ReadWrite).map_err(|e| anyhow!("commit: {e}"))?;
        // SAFETY: the check process owns this private, committed, writable reservation.
        unsafe {
            let p = base as *mut u8;
            p.write_volatile(0x51);
            p.add(SIZE - 1).write_volatile(0xa3);
            ensure!(p.read_volatile() == 0x51 && p.add(SIZE - 1).read_volatile() == 0xa3,
                    "readback failed");
        }
        mem::decommit(base, SIZE).map_err(|e| anyhow!("decommit: {e}"))?;
        Ok(())
    })();
    let released = mem::release(base);
    test?;
    released.map_err(|e| anyhow!("release: {e}"))?;

    let stub = mem::near(0x140000000..0x140000040, 31).context("near image allocation")?;
    let sealed = mem::seal(stub, 31);
    let access = mem::query(stub.as_ptr() as usize).map(|row| row.access);
    mem::unmap_near(stub);
    sealed.context("near image page protection")?;
    ensure!(access == Some(Access::ReadExecute), "unexpected near image protection");
    Ok(())
}

// Reproduce the first image allocation's pool and 64 KiB alias with no
// Vulkan dependency. Also check the second view and the failure path.
fn section_views() -> Result<()> {
    use pengvin_linux::{mem::{self, Access, Owner, Place}, winapi};
    use std::os::windows::io::OwnedHandle;
    const K64: usize = 64 << 10;
    const GRAIN: usize = 2 << 20;
    const BYTES: usize = 2 * GRAIN;
    const MARK: u64 = 0x1234_5678_abcd_9876;
    // SAFETY: private, unnamed pagefile-backed section, no shared user data.
    let section = unsafe {
        winapi::CreateFileMappingW(winapi::INVALID_HANDLE_VALUE, std::ptr::null_mut(),
            winapi::PAGE_READWRITE, 0, BYTES as u32, std::ptr::null())
    };
    if section.is_null() {
        return Err(io::Error::last_os_error()).context("CreateFileMappingW");
    }
    // SAFETY: this check owns the section until all its views are closed.
    let _section = unsafe { OwnedHandle::from_raw_handle(section) };
    let pages = |second| mem::Pages {
        kind: mem::Kind::Ram, fd: section as isize, ours: false, bytes: BYTES,
        grain: GRAIN, offsets: vec![Some(0), Some(second)], whole: false, window: true, homed: false,
    };
    ensure!(mem::store(pages(BYTES as u64)).is_err(), "published a failed second section view");
    let store = mem::store(pages(GRAIN as u64)).map_err(|e| anyhow!("two-view store: {e}"))?;
    let window = mem::window(store).context("missing pool window")?;
    let alias = mem::reserve(Place::Anywhere, K64, K64, Owner::Ours)
        .map_err(|e| anyhow!("alias reservation: {e}"))?;
    let check = (|| -> Result<()> {
        mem::commit(alias, K64, Access::ReadWrite).map_err(|e| anyhow!("private commit: {e}"))?;
        for offset in [GRAIN - K64, GRAIN] {
            mem::map_unpublished(alias, K64, store, offset as u64, Access::ReadWrite)
                .map_err(|e| anyhow!("map alias at pool offset {offset:#x}: {e}"))?;
            let at = window + offset;
            ensure!(mem::readable(at, K64) && mem::readable(alias, K64), "inaccessible view at {offset:#x}");
            // SAFETY: both checked read/write views belong to this single-threaded probe.
            unsafe {
                (at as *mut u64).write_volatile(MARK ^ offset as u64);
                ensure!((alias as *const u64).read_volatile() == MARK ^ offset as u64, "pool to alias mismatch");
                (alias as *mut u64).write_volatile(!MARK);
                ensure!((at as *const u64).read_volatile() == !MARK, "alias to pool mismatch");
            }
            ensure!(mem::shown_bytes(store) == K64, "missing alias accounting");
            mem::unmap(alias, K64).map_err(|e| anyhow!("unmap alias: {e}"))?;
            ensure!(mem::shown_bytes(store) == 0, "alias still counted after unmap");
        }
        // Same reservation type as XMem and the renderer. Exercise both a
        // partial last grain (3 MiB in 4 MiB) and an exact two-grain remap.
        use pengvin_win32::winmem;
        let kind = winmem::pool_reservation_type(winmem::MEM_RESERVE | winmem::MEM_COMMIT);
        // SAFETY: a fresh title reservation, never exposed outside this probe.
        let span = unsafe { winmem::VirtualAlloc(std::ptr::null(), BYTES, kind, winmem::PAGE_READWRITE) };
        ensure!(!span.is_null(), "graphics reservation failed");
        let base = span as usize;
        let invalid = mem::store(mem::Pages { window: false, ..pages(BYTES as u64) })
            .map_err(|e| anyhow!("rollback setup: {e}"))?;
        let refused = mem::map(base, BYTES, invalid, 0, Access::ReadWrite).is_err();
        mem::close(invalid).map_err(|e| anyhow!("rollback close: {e}"))?;
        ensure!(refused && !mem::readable(base, K64), "partial mapping survived a failed second view");
        use pengvin_gpu::vk::feed::{Dirty, Watch, WatchRun, Written};
        use mem::dirty::{self, DrainItem, Faults};
        let mut feed = Dirty::new(Faults::Every);
        for n in [GRAIN + GRAIN / 2, BYTES] {
            mem::map_unpublished(base, n, store, 0, Access::ReadWrite)
                .map_err(|e| anyhow!("graphics mapping {n:#x}: {e}"))?;
            mem::publish(base, n).map_err(|e| anyhow!("graphics publication: {e}"))?;
            ensure!(mem::readable(base, n) && mem::shown_bytes(store) == n, "incomplete graphics mapping");
            ensure!(n == BYTES || !mem::readable(base, n + 1), "padding is accessible");
            // Use the same batched queries as a Vulkan submission. The first
            // one installs the watch. A remap must also publish existing data.
            let mut runs = [WatchRun::new(base as u64, (base + n) as u64)];
            let mut poll = || {
                let mut result = Written::Pages(Vec::new());
                feed.written_batch(&mut runs, &mut |_, pages| result = pages);
                result
            };
            // Reproduce a worker starting I/O before the first feed scan.
            // Overlapping writes must both finish before the page is re-armed.
            let first_io = dirty::open(base, 8);
            let initial = poll();
            ensure!(matches!(&initial, Written::Pages(p) if p.len() == n / mem::PAGE),
                "graphics feed missed the initial view");
            let still_writing = dirty::open(base + 8, 8);
            drop(first_io);
            dirty::reset(base, mem::PAGE).map_err(|e| anyhow!("reset during I/O: {e}"))?;
            let one = Written::Pages(vec![base as u64]);
            ensure!(poll() == one, "feed lost a pending kernel write");
            let protection = || -> Result<u32> {
                let mut mbi = winapi::MEMORY_BASIC_INFORMATION::default();
                // SAFETY: the query only inspects our live view.
                let got = unsafe { winapi::VirtualQuery(span.cast(), &mut mbi, std::mem::size_of::<winapi::MEMORY_BASIC_INFORMATION>()) };
                ensure!(got != 0, "query graphics page");
                Ok(mbi.Protect)
            };
            ensure!(protection()? == winapi::PAGE_READWRITE, "feed re-armed a live I/O buffer");
            // SAFETY: these bytes belong to this test and remain writable through the read.
            let dst = unsafe { std::slice::from_raw_parts_mut((base + 8) as *mut u8, 2) };
            File::open(std::env::current_exe()?)?.read_exact(dst)?;
            ensure!(dst == b"MZ", "kernel read into graphics page failed");
            drop(still_writing);
            ensure!(poll() == one && protection()? == winapi::PAGE_READONLY,
                "feed failed to re-arm after the last writer");
            // SAFETY: the independent pool view is still mapped to the same file offset.
            ensure!(unsafe { ((window + 8) as *const u16).read_volatile() } == u16::from_le_bytes(*b"MZ"),
                "kernel write did not reach the pool");
            ensure!(poll() == Written::Pages(Vec::new()), "graphics feed repeated a clean view");
            for off in [GRAIN - 8, GRAIN, n - 8] {
                // SAFETY: both views are live, writable, and owned by this single-threaded test.
                unsafe {
                    ((base + off) as *mut u64).write_volatile(MARK ^ off as u64);
                    ensure!(((window + off) as *const u64).read_volatile() == MARK ^ off as u64,
                        "graphics alias mismatch at {off:#x}");
                }
            }
            let rejected = dirty::drain_many(&[(base, base + n, mem::Table::store_generation())], |_, _| false);
            ensure!(matches!(&rejected[..], [DrainItem::Fallback]), "drained an unaccepted view");
            let pages = [GRAIN - mem::PAGE, GRAIN, n - mem::PAGE].map(|off| (base + off) as u64);
            ensure!(poll() == Written::Pages(pages.to_vec()), "missed writes across graphics views");
            ensure!(poll() == Written::Pages(Vec::new()), "graphics feed failed to reset");
            // SAFETY: same live view. Leave one more page open across unmap.
            unsafe { (base as *mut u64).write_volatile(MARK) };
            ensure!(poll() == Written::Pages(vec![base as u64]), "graphics watch did not re-arm");
            // Resetting a subrange must preserve other bits in the same word.
            let third = base + 2 * mem::PAGE;
            // SAFETY: both pages are inside the same live graphics view.
            unsafe {
                (base as *mut u64).write_volatile(!MARK);
                (third as *mut u64).write_volatile(MARK);
            }
            let first = dirty::written(base, mem::PAGE, true, 0)
                .map_err(|e| anyhow!("partial graphics reset: {e}"))?;
            ensure!(first.pages == [base] && !dirty::maybe_written(base, mem::PAGE)
                && dirty::maybe_written(third, mem::PAGE), "partial reset lost a page");
            ensure!(poll() == Written::Pages(vec![third as u64]), "partial reset changed the feed");
            unsafe { (base as *mut u64).write_volatile(!MARK) };
            mem::unmap(base, n).map_err(|e| anyhow!("graphics unmap: {e}"))?;
            ensure!(mem::shown_bytes(store) == 0 && !mem::readable(base, K64), "stale graphics alias");
        }
        mem::commit(base, BYTES, Access::ReadWrite).map_err(|e| anyhow!("graphics fallback: {e}"))?;
        ensure!(mem::readable(base, BYTES), "graphics fallback is inaccessible");
        // SAFETY: all views above have been removed and the reservation is ours.
        ensure!(unsafe { winmem::VirtualFree(span, 0, winmem::MEM_RELEASE) } != 0, "graphics release failed");
        // Register adjacent regions backwards. The first spans a complete
        // 16 MiB summary word and part of a second, with only its tail dirty.
        const LEFT: usize = (16 << 20) + K64;
        const TOTAL: usize = LEFT + K64;
        let low = mem::reserve(Place::Anywhere, TOTAL, K64, Owner::Ours)
            .map_err(|e| anyhow!("sparse reservation: {e}"))?;
        let high = low + LEFT;
        mem::transact(|t| t.split(low..high)).map_err(|e| anyhow!("split watches: {e}"))?;
        for (at, len) in [(high, K64), (low, LEFT)] {
            mem::commit(at, len, Access::ReadWrite).map_err(|e| anyhow!("watch commit: {e}"))?;
            dirty::watch(at, Faults::Every).map_err(|e| anyhow!("sparse watch: {e}"))?;
        }
        let initial = dirty::written(low, TOTAL, true, 0).map_err(|e| anyhow!("initial drain: {e}"))?;
        ensure!(initial.pages.len() == TOTAL / mem::PAGE && !dirty::maybe_written(low, TOTAL),
            "initial drain of adjacent watches failed");
        let tail = high - mem::PAGE;
        // SAFETY: the probe owns both committed regions until release.
        unsafe {
            (high as *mut u64).write_volatile(MARK);
            (tail as *mut u64).write_volatile(!MARK);
        }
        ensure!(!dirty::maybe_written(low, tail - low) && dirty::maybe_written(low, LEFT),
            "sparse scan missed the last page");
        let limited = dirty::written(low, TOTAL, true, 1).map_err(|e| anyhow!("limited drain: {e}"))?;
        ensure!(limited.pages == [tail] && limited.stopped == high, "out-of-order page drain");
        let rest = dirty::written(low, TOTAL, true, 0).map_err(|e| anyhow!("remaining drain: {e}"))?;
        ensure!(rest.pages == [high] && !dirty::maybe_written(low, TOTAL), "lost remaining page");
        for at in [high, low] {
            mem::release(at).map_err(|e| anyhow!("release sparse watch: {e}"))?;
        }
        eprintln!("Windows graphics feed / overlapping I/O / ReadFile / re-arm OK");
        eprintln!("Windows graphics feed / sparse scan / partial reset OK");
        eprintln!("Windows graphics reservations / 3 + 4 MiB / rollback OK");
        eprintln!("Windows graphics feed / first upload / write / re-arm / remap OK");
        mem::page_gone(store, 1).map_err(|e| anyhow!("unmap pool grain: {e}"))?;
        ensure!(!mem::readable(window + GRAIN, K64), "unmapped pool grain still readable");
        mem::page_back(store, 1, GRAIN as u64).map_err(|e| anyhow!("remap pool grain: {e}"))?;
        ensure!(mem::readable(window + GRAIN, K64), "remapped pool grain inaccessible");
        // SAFETY: the second view has been restored over the same live section.
        ensure!(unsafe { ((window + GRAIN) as *const u64).read_volatile() } == MARK ^ GRAIN as u64, "remap lost data");
        Ok(())
    })();
    if mem::shown_bytes(store) != 0 {
        let _ = mem::unmap(alias, K64);
    }
    let release = mem::release(alias);
    let close = mem::close(store);
    check?;
    release.map_err(|e| anyhow!("release alias: {e}"))?;
    close.map_err(|e| anyhow!("close pool: {e}"))?;
    eprintln!("Windows section views / 2 x 2 MiB / 64 KiB alias / remap OK");
    Ok(())
}

fn check_paths() -> Result<()> {
    use pengvin_core::paths;
    let root = paths::home();
    let temp = root.join("temp");
    ensure!(std::env::current_dir()?.canonicalize()? == root.canonicalize()?, "wrong working directory");
    ensure!(std::env::temp_dir().canonicalize()? == temp.canonicalize()?, "wrong temporary directory");
    ensure!(paths::config_file() == root.join("config.toml") && paths::data_home() == root,
            "configuration or data directory is not portable");
    ensure!(paths::state_home() == root.join("state") && paths::mods() == root.join("mods"),
            "state or mods directory is not portable");
    let mut settings = crate::settings::Settings::default();
    let defaults = crate::settings::Paths::default();
    ensure!(defaults.logs == paths::Place::new(root.join("logs"))
            && defaults.saves == paths::Place::new(root.join("saves"))
            && defaults.cache == paths::Place::new(root.join("cache"))
            && defaults.deps == paths::Place::new(root.join("deps")), "unexpected data directories");
    if let Some(parent) = root.parent() {
        settings.paths.cache = paths::Place::new(parent.join("old-cache"));
        settings.paths.logs = paths::Place::new("logs/custom");
        settings.keep_portable_paths();
        ensure!(settings.paths.cache == defaults.cache && settings.paths.logs == paths::Place::new(root.join("logs/custom")),
                "configuration did not stay local");
    }
    let probe = tempfile::NamedTempFile::new()?;
    ensure!(probe.path().parent().context("temp file directory")?.canonicalize()? == temp.canonicalize()?,
            "temporary file created outside portable root");
    eprintln!("Portable root  {}", root.display());
    Ok(())
}

/// Whether the driver maps card memory where the title wants it, several blocks at once and again after they are gone.
fn check_card_pool() -> Result<bool> {
    use pengvin_gpu::um;
    use pengvin_linux::mem::{self, Owner, Place};
    const LEN: usize = 64 << 20;
    const BLOCKS: usize = 3;
    let window = Place::Within { lowest: 0x10_0000_0000, highest: 0x13_ffff_ffff };
    let base = mem::reserve(window, BLOCKS * LEN, 2 << 20, Owner::Title).map_err(|e| anyhow!("reserving: {e}"))?;
    let mut placed = true;
    for round in 0..2u64 {
        let mut pools = Vec::new();
        for at in (0..BLOCKS).map(|i| base + i * LEN) {
            let id = um::pool_whole(LEN as u64, at, um::Origin::TitleCommitted).context("no pool")?;
            if !um::alias(id, 0, LEN, at) {
                um::pool_gone(id);
                placed = false;
                continue;
            }
            pools.push((id, at));
        }
        for &(_, at) in &pools {
            let words = [at as *mut u64, (at + LEN - 8) as *mut u64];
            for (i, word) in words.into_iter().enumerate() {
                // SAFETY: the first and last word of memory just shown there.
                unsafe {
                    ensure!(word.read_volatile() == 0, "not zeroed at {at:#x}");
                    word.write_volatile(at as u64 + round + i as u64);
                }
            }
        }
        for (id, at) in pools {
            // SAFETY: as above.
            ensure!(unsafe { (at as *const u64).read_volatile() } == at as u64 + round, "other bytes at {at:#x}");
            um::unalias(at, LEN);
            um::pool_gone(id);
        }
    }
    if placed {
        // RAM where card memory was, as when the title turns a freed chunk to another use; then the rest is released
        // with card memory still kept in it.
        let start = std::time::Instant::now();
        mem::commit(base, LEN, mem::Access::ReadWrite).map_err(|e| anyhow!("RAM where card memory was: {e}"))?;
        // SAFETY: committed just now.
        unsafe { (base as *mut u64).write_volatile(1) };
        eprintln!("  Card memory gave its address back in {} ms", start.elapsed().as_millis());
    }
    mem::release(base).map_err(|e| anyhow!("releasing: {e}"))?;
    Ok(placed)
}

pub fn check(cpu_only: bool) -> Result<()> {
    check_paths().context("Windows portable folders")?;
    eprintln!("[1/5] Windows child process / inherited handles");
    round_trip().context("process handoff")?;
    eprintln!("[2/5] Windows title address range / 64 KiB");
    memory().context("title memory")?;
    eprintln!("  Checking Windows section views");
    section_views().context("Windows pool mapping")?;
    pengvin_loader::check_windows_image().context("PE image, Winsock and BCrypt")?;
    {
        use pengvin_gpu::vk::segments::{Segments, width};
        let span = 128u64 << 30;
        let step = width(span, 2u64 << 30).context("2 GiB segments")?;
        let mut buffers: Vec<_> = (1..=64).rev().map(|i| (i * step, i)).collect();
        let layout = Segments::linear(step, &mut buffers).context("segment order")?;
        let mut pieces = Vec::new();
        layout.pieces(step - 4, 12, |b, off, done, n| pieces.push((b, off, done, n)))
            .context("segment boundary")?;
        ensure!(pieces == [(1, step - 4, 0, 4), (2, 0, 4, 8)], "invalid copy offsets");
        buffers[37].0 += 65536;
        ensure!(Segments::linear(step, &mut buffers).is_none(), "address gap went undetected");
        for (i, pair) in buffers.iter_mut().enumerate() {
            pair.0 = step + i as u64 * (step + 0x40000);
        }
        let table = Segments::from_buffers(step, &mut buffers).context("padded segment table")?;
        ensure!(!table.is_linear() && table.offset(2 * step).is_none(), "padding treated as title memory");
        for i in 1..64 {
            let off = i * step;
            let addr = table.gpu_address(off).context("segment start")?;
            ensure!(table.offset(addr) == Some(off) && table.offset(addr - 1).is_none(),
                "invalid reverse mapping for segment {i}");
        }
        eprintln!("Synthetic 64-buffer linear / segmented / boundary checks OK");
    }
    if cpu_only {
        eprintln!("OK (graphics skipped)");
        return Ok(());
    }
    card()
}

/// The parts of the check that ask the card and its driver.
pub fn card() -> Result<()> {
    eprintln!("[3/5] Windows Vulkan device");
    let adapters = pengvin_gpu::vk::context::adapters();
    ensure!(!adapters.is_empty(), "no Vulkan 1.3 adapter found");
    for card in adapters {
        eprintln!("  {:04x}:{:04x}  {}  {} MiB", card.vendor, card.device, card.name, card.local_vram_mib);
    }
    pengvin_win32::settings::install(pengvin_win32::settings::Settings {
        fixed_output: Some((640, 360)),
        ..Default::default()
    });
    let ctx = pengvin_gpu::vk::VkContext::global().context("Vulkan device creation")?;
    eprintln!("  Selected {}", ctx.device_name);
    eprintln!("  Address commands = {}, AMD buffer marker = {}",
        ctx.extensions.device_address_commands, ctx.extensions.buffer_marker);
    if let Some(facts) = ctx.arena_facts() {
        eprintln!("  maxBufferSize = {:#x}, sparseAddressSpaceSize = {:#x}",
            facts.max_buffer_size, facts.sparse_address_space);
    }
    let provider = ctx.title_provider().map_err(|reason| anyhow!("Title memory unavailable: {reason}"))?;
    if let Some(arena) = provider.arena() {
        let buffers = arena.buffers();
        eprintln!("  Title memory = {} buffer(s), span = {:#x}, mode = {:?}",
            buffers.buffers().count(), arena.span(), provider.title_memory());
        // Every part's first and last byte must be found again by its card address.
        let mut offset = arena.origin();
        while offset < arena.span() {
            let Some((buffer, at, left)) = buffers.at(offset) else { break };
            let last = offset + (left - 1).min(arena.span() - 1 - offset);
            for (offset, at) in [(offset, at), (last, at + (last - offset))] {
                let address = match arena.table() {
                    Some(table) => table.gpu_address(offset).context("no address in the table")?,
                    None => arena.base() + offset,
                };
                ensure!(ctx.buffer_at(address, 0).is_some_and(|(found, place, _)| (found, place) == (buffer, at)),
                    "title address {offset:#x} is not found again at {address:#x}");
            }
            offset = last + 1;
        }
    }
    for line in pengvin_gpu::vk::placed::probe(ctx, 0x20_0000_0000) {
        eprintln!("  Card memory: {line}");
    }
    match check_card_pool() {
        Ok(true) => eprintln!("  Card memory at a title address = yes"),
        Ok(false) => eprintln!("  Card memory at a title address = no: write-combined pools are copied to the card"),
        Err(why) => eprintln!("  Card memory at a title address = FAILED: {why:#}"),
    }
    eprintln!("[4/5] Win32 surface / SDR swapchain / RGB test frame");
    eprintln!("  [4a] Creating Win32 window");
    let window = pengvin_win32::window::title_window().context("creating a Win32 window")?;
    eprintln!("  [4a] Win32 window ready");
    pengvin_gpu::splash::check_windows_present(ctx, window).context("Windows presentation")?;
    eprintln!("[5/5] D3D12X backend / GPU transfer and readback");
    pengvin_gpu::check_windows_backend().map_err(anyhow::Error::msg).context("graphics initialization")?;
    eprintln!("OK (no title loaded)");
    Ok(())
}
