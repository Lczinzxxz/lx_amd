use std::cell::RefCell;
use std::fs;

use windows::Win32::Foundation::{E_ABORT, E_INVALIDARG};

use super::*;

#[test]
fn writer_priority_uses_hysteresis_and_drains_at_normal_priority() {
    assert!(!writer_wants_normal(1023, false, false));
    assert!(writer_wants_normal(1024, false, false));
    assert!(writer_wants_normal(65, true, false));
    assert!(!writer_wants_normal(64, true, false));
    assert!(writer_wants_normal(1, false, true));
}

#[test]
fn writer_flush_timeout_is_bounded() {
    assert_eq!(flush_seconds(None), 90);
    assert_eq!(flush_seconds(Some("invalid")), 90);
    assert_eq!(flush_seconds(Some("1")), 2);
    assert_eq!(flush_seconds(Some(" 20 ")), 20);
    assert_eq!(flush_seconds(Some("1000")), 600);
}

#[test]
fn prunes_only_staging_files_that_belong_to_inactive_processes() {
    let scratch = Scratch::new();
    let valid = path_of(&scratch.0, PSO);
    let stale = valid.with_extension("4294967295.tmp");
    let live = valid.with_extension(format!("{}.tmp", std::process::id()));
    let invalid = valid.with_file_name("notes.4294967295.tmp");
    let outside = scratch.0.join(stale.file_name().unwrap());
    fs::create_dir_all(valid.parent().unwrap()).unwrap();
    for path in [&valid, &stale, &live, &invalid, &outside] {
        fs::write(path, BLOB_A).unwrap();
    }
    assert_eq!(prune_staging(&scratch.0, |pid| pid == u32::MAX), 1);
    assert!(!stale.exists());
    for path in [&valid, &live, &invalid, &outside] {
        assert_eq!(fs::read(path).unwrap(), BLOB_A);
    }
    assert!(!process_has_exited(std::process::id()));
}

#[test]
fn guarded_exception_loading_blob_does_not_compile_again() {
    let scratch = Scratch::new();
    let store = Store::new(&scratch.0, Scope::NativeWindows(None));
    store.pending.lock().unwrap().insert(PSO, Arc::from(BLOB_A), usize::MAX);
    let result = pipeline_in(
        Some(&store),
        PSO,
        "graphics",
        |cached| {
            assert_eq!(cached, Some(BLOB_A));
            Err::<(), _>(windows::core::Error::from(crate::pipeline::compiler_guard::DRIVER_FAULT))
        },
        |_| unreachable!(),
    );
    assert_eq!(result.unwrap_err().code(), crate::pipeline::compiler_guard::DRIVER_FAULT);
}

const PSO: &str = "0123456789abcdef0123456789abcdef";
const A: WindowsIdentity = WindowsIdentity {
    adapter: [0xA1; 32],
    driver: 10,
    pix: false,
};
const BLOB_A: &[u8] = b"driver blob made by A";
const BLOB_B: &[u8] = b"driver blob made by B";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("larp-pso-test-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Call<T> {
    Accepted(T),
    Rejected(T),
    Compiled,
}

#[derive(Default)]
struct Driver(RefCell<Vec<Call<Vec<u8>>>>);

impl Driver {
    fn request(&self, store: &Store, own: &[u8], warmup: bool) -> bool {
        let (result, skipped) = unless_on_disk(warmup, || {
            pipeline_in(
                Some(store),
                PSO,
                "graphics",
                |cached| {
                    let mut calls = self.0.borrow_mut();
                    match cached {
                        Some(cached) if cached == own => {
                            calls.push(Call::Accepted(cached.to_vec()))
                        }
                        Some(cached) => {
                            calls.push(Call::Rejected(cached.to_vec()));
                            return Err(E_INVALIDARG.into());
                        }
                        None => calls.push(Call::Compiled),
                    }
                    Ok(Arc::<[u8]>::from(own))
                },
                |pso| Ok(pso.clone()),
            )
        });
        if skipped {
            assert_eq!(result.unwrap_err().code(), E_ABORT);
        } else {
            assert_eq!(&*result.unwrap(), own);
        }
        skipped
    }

    fn assert_calls(&self, expected: &[Call<&[u8]>]) {
        let calls = self.0.take();
        let actual: Vec<_> = calls
            .iter()
            .map(|call| match call {
                Call::Accepted(blob) => Call::Accepted(blob.as_slice()),
                Call::Rejected(blob) => Call::Rejected(blob.as_slice()),
                Call::Compiled => Call::Compiled,
            })
            .collect();
        assert_eq!(actual, expected);
    }
}

fn disk(root: &Path, identity: WindowsIdentity) -> Store {
    Store::new(root, Scope::NativeWindows(Some(identity)))
}

fn entry(store: &Store) -> PathBuf {
    path_of(store.entries.as_deref().unwrap(), PSO)
}

/// How long the writer may take to finish a store's entries before the
/// test calls it hung. Only a guard against a hang: the writer is one
/// thread below normal priority behind every test's entries, which a
/// loaded runner has taken more than 5 s to reach, so no test asserts how
/// soon an entry is written.
const HANG_GUARD: Duration = Duration::from_secs(120);

/// Waits until the writer has finished with every entry `store` gave it
/// (it takes each off `store.pending` once written, or once its write
/// failed), then asserts that the entry on disk is `blob`.
fn await_persistence(store: &Store, blob: &[u8]) {
    let path = entry(store);
    let began = Instant::now();
    while !store.pending.lock().unwrap().entries.is_empty() {
        assert!(
            began.elapsed() < HANG_GUARD,
            "the writer still had {path:?} after {HANG_GUARD:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let bytes = [header(blob).as_slice(), blob].concat();
    assert!(
        fs::read(&path).is_ok_and(|actual| actual == bytes),
        "entry did not reach disk: {path:?}"
    );
}

#[test]
fn resident_warmup_materializes_a_graphics_blob_that_default_warmup_skips() {
    use super::super::make::Pending;

    let scratch = Scratch::new();
    let driver = Driver::default();
    let first_run = disk(&scratch.0, A);
    assert!(!driver.request(&first_run, BLOB_A, true));
    driver.assert_calls(&[Call::Compiled]);
    await_persistence(&first_run, BLOB_A);
    drop(first_run);

    let store = disk(&scratch.0, A);
    let default = Pending::new(Vec::new(), None);
    assert!(driver.request(&store, BLOB_A, default.needs_blob_only(false)));
    driver.assert_calls(&[]);
    assert!(default.release_if_unasked(false));

    let resident = Pending::new(Vec::new(), None);
    assert!(!driver.request(&store, BLOB_A, resident.needs_blob_only(true)));
    driver.assert_calls(&[Call::Accepted(BLOB_A)]);
    assert!(!resident.release_if_unasked(true));
}

fn a_b_a(identity_b: WindowsIdentity) {
    let scratch = Scratch::new();
    let driver = Driver::default();

    let a = disk(&scratch.0, A);
    assert!(
        !driver.request(&a, BLOB_A, true),
        "A's initial warmup must miss"
    );
    driver.assert_calls(&[Call::Compiled]);
    await_persistence(&a, BLOB_A);
    drop(a);

    let b = disk(&scratch.0, identity_b);
    assert!(
        !b.on_disk(PSO),
        "A's on-disk blob must not be a warmup hit for B"
    );
    assert!(!driver.request(&b, BLOB_B, true));
    driver.assert_calls(&[Call::Compiled]);
    await_persistence(&b, BLOB_B);
    drop(b);

    // Reopen with empty in-memory queues. Both entries must survive on disk.
    let a = disk(&scratch.0, A);
    let b = disk(&scratch.0, identity_b);
    for (store, blob) in [(&a, BLOB_A), (&b, BLOB_B)] {
        assert!(
            driver.request(store, blob, true),
            "warmup must find this configuration's file"
        );
        driver.assert_calls(&[]);
        assert!(!driver.request(store, blob, false));
        driver.assert_calls(&[Call::Accepted(blob)]);
    }
}

#[test]
fn adapter_change_preserves_both_blob_sets() {
    a_b_a(WindowsIdentity {
        adapter: [0xB2; 32],
        ..A
    });
}

#[test]
fn driver_change_preserves_both_blob_sets() {
    a_b_a(WindowsIdentity { driver: 20, ..A });
}

#[test]
fn pix_change_preserves_both_blob_sets() {
    a_b_a(WindowsIdentity { pix: true, ..A });
}

#[test]
fn legacy_windows_blobs_are_ignored_and_incomplete_identity_reuses_only_memory() {
    let scratch = Scratch::new();
    let driver = Driver::default();
    let legacy_blobs = [
        ("blobs", b"legacy default blob".as_slice()),
        ("blobs-pix", b"legacy PIX blob".as_slice()),
    ];
    for (folder, blob) in legacy_blobs {
        write(&scratch.0.join(folder), PSO, blob, false);
    }

    let memory = Store::new(&scratch.0, Scope::NativeWindows(None));
    assert!(memory.entries.is_none());
    assert!(!driver.request(&memory, BLOB_A, true));
    driver.assert_calls(&[Call::Compiled]);
    assert!(driver.request(&memory, BLOB_A, true));
    assert!(!driver.request(&memory, BLOB_A, false));
    driver.assert_calls(&[Call::Accepted(BLOB_A)]);
    drop(memory);

    let next_process = Store::new(&scratch.0, Scope::NativeWindows(None));
    assert!(!next_process.on_disk(PSO));
    assert_eq!(
        fs::read_dir(&scratch.0).unwrap().count(),
        legacy_blobs.len()
    );
    assert!(!driver.request(&next_process, BLOB_B, false));
    driver.assert_calls(&[Call::Compiled]);

    for pix in [false, true] {
        let store = disk(&scratch.0, WindowsIdentity { pix, ..A });
        assert!(!driver.request(&store, BLOB_A, true));
        driver.assert_calls(&[Call::Compiled]);
        await_persistence(&store, BLOB_A);
    }
    for (folder, blob) in legacy_blobs {
        assert_eq!(
            fs::read(path_of(&scratch.0.join(folder), PSO)).unwrap(),
            [header(blob).as_slice(), blob].concat()
        );
    }
}

#[test]
fn corrupt_or_refused_blob_is_repaired_once_and_other_scope_stays_warm() {
    let scratch = Scratch::new();
    let driver = Driver::default();
    let identity_b = WindowsIdentity { driver: 20, ..A };
    for (identity, blob) in [(A, BLOB_A), (identity_b, BLOB_B)] {
        let store = disk(&scratch.0, identity);
        driver.request(&store, blob, false);
        driver.assert_calls(&[Call::Compiled]);
        await_persistence(&store, blob);
    }

    let a = disk(&scratch.0, A);
    let path = entry(&a);
    let mut broken = fs::read(&path).unwrap();
    broken[HEADER] ^= 1;
    fs::write(&path, broken).unwrap();
    assert!(
        a.on_disk(PSO),
        "prewarm stat still sees a file of the expected size"
    );
    driver.request(&a, BLOB_A, false);
    driver.assert_calls(&[Call::Compiled]); // The failed checksum stopped the driver call.
    await_persistence(&a, BLOB_A);
    drop(a);

    let a = disk(&scratch.0, A);
    driver.request(&a, BLOB_A, false);
    driver.assert_calls(&[Call::Accepted(BLOB_A)]);

    let incompatible = b"intact blob the test driver will reject";
    write(a.entries.as_deref().unwrap(), PSO, incompatible, true);
    driver.request(&a, BLOB_A, false);
    driver.assert_calls(&[Call::Rejected(incompatible), Call::Compiled]);
    await_persistence(&a, BLOB_A);
    drop(a);

    let a = disk(&scratch.0, A);
    let b = disk(&scratch.0, identity_b);
    driver.request(&a, BLOB_A, false);
    driver.request(&b, BLOB_B, false);
    driver.assert_calls(&[Call::Accepted(BLOB_A), Call::Accepted(BLOB_B)]);
}

#[test]
fn wine_preserves_existing_blob_paths_and_reads() {
    let scratch = Scratch::new();
    let driver = Driver::default();
    let build = "0123456789abcdef";
    for (pix, vkd3d, folder) in [
        (false, None, "blobs"),
        (false, Some(build), "blobs-0123456789abcdef"),
        (true, Some(build), "blobs-pix"),
    ] {
        let legacy = scratch.0.join(folder);
        write(&legacy, PSO, BLOB_A, false);
        let store = Store::new(&scratch.0, Scope::Wine { pix, vkd3d });
        assert_eq!(store.entries.as_deref(), Some(legacy.as_path()));
        assert!(driver.request(&store, BLOB_A, true));
        driver.assert_calls(&[]);
        driver.request(&store, BLOB_A, false);
        driver.assert_calls(&[Call::Accepted(BLOB_A)]);
    }
}

#[test]
fn memory_only_entries_respect_the_byte_limit_after_replacement() {
    let mut pending = PendingBlobs::default();
    assert!(pending.insert("a", Arc::from([1_u8; 4]), 6));
    assert!(pending.insert("b", Arc::from([2_u8; 2]), 6));
    assert!(!pending.insert("a", Arc::from([3_u8; 5]), 6));
    assert!(!pending.entries.contains_key("a"));
    assert_eq!(pending.bytes, 2);

    assert!(pending.insert("c", Arc::from([4_u8; 4]), 6));
    assert!(!pending.insert("d", Arc::from([5_u8]), 6));
    pending.remove("b");
    assert!(pending.insert("d", Arc::from([6_u8; 2]), 6));
    assert_eq!(pending.bytes, 6);
}

#[test]
fn pipeline_blobs_switch_turns_off_only_on_zero_or_off() {
    assert!(blobs_switch(None));
    assert!(blobs_switch(Some("1")));
    assert!(blobs_switch(Some("")));
    assert!(!blobs_switch(Some("0")));
    assert!(!blobs_switch(Some(" 0 ")));
    assert!(!blobs_switch(Some("OFF")));
}


#[test]
fn warm_probe_validates_payload_and_ignores_pending_writes() {
    use super::super::manifest::ProbeBudget;

    let scratch = Scratch::new();
    let store = Store::new(&scratch.0, Scope::NativeWindows(Some(A)));
    let check = || warm_blob_in(&store, PSO, &ProbeBudget::new());
    store.pending.lock().unwrap().insert(PSO, Arc::from(BLOB_A), usize::MAX);
    assert_eq!(check(), WarmBlob::Missing);
    let path = path_of(store.entries.as_ref().unwrap(), PSO);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, header(BLOB_A)).unwrap();
    assert_eq!(check(), WarmBlob::Damaged, "there is no payload");
    store.pending.lock().unwrap().remove(PSO);
    assert!(write(store.entries.as_ref().unwrap(), PSO, BLOB_A, true));
    assert_eq!(check(), WarmBlob::Valid);

    let mut damaged = fs::read(&path).unwrap();
    damaged[HEADER] ^= 1;
    fs::write(&path, &damaged).unwrap();
    assert!(store.on_disk(PSO), "the pre-P75 warm check sees the original size");
    assert_eq!(check(), WarmBlob::Damaged);
    assert!(!write(store.entries.as_ref().unwrap(), PSO, BLOB_A, false));
    assert_eq!(check(), WarmBlob::Damaged, "an existing file does not count as a write");

    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len((HEADER + STARTUP_BLOB_BYTES) as u64 + 1).unwrap();
    drop(file);
    assert_eq!(check(), WarmBlob::Unchecked);
}

#[test]
fn warm_hint_miss_repairs_same_length_corruption_without_loading_it() {
    let scratch = Scratch::new();
    let store = Store::new(&scratch.0, Scope::NativeWindows(Some(A)));
    let path = path_of(store.entries.as_ref().unwrap(), PSO);
    assert!(write(store.entries.as_ref().unwrap(), PSO, BLOB_A, false));
    let mut damaged = fs::read(&path).unwrap();
    damaged[HEADER] ^= 1;
    fs::write(&path, damaged).unwrap();
    let driver = Driver::default();
    let key = [15; 16];
    let baseline = || pipeline_in::<()>(Some(&store), PSO, "graphics", |_| panic!("metadata skip"), |_| unreachable!());
    assert_eq!(
        with_build_options(true, false, baseline).1,
        Some(BuildSkip::BlobOnDisk),
    );
    let make = || pipeline_in_tracked(
        Some(&store),
        PSO,
        "graphics",
        |cached| {
            assert!(cached.is_none(), "corrupt data cannot reach the driver");
            driver.0.borrow_mut().push(Call::Compiled);
            Ok(())
        },
        |_| Ok(Arc::from(BLOB_B)),
        || None,
        Some(key),
    );
    let (built, skipped, _) = with_manifest_build(true, false, key, Some((PSO, WarmBlob::Damaged)), make);
    assert!(built.is_ok());
    assert_eq!(skipped, None);
    assert_eq!(&*driver.0.borrow(), &[Call::Compiled]);
    await_persistence(&store, BLOB_B);
    assert_eq!(warm_blob_in(&store, PSO, &super::super::manifest::ProbeBudget::new()), WarmBlob::Valid);
}


#[test]
fn warm_probe_missing_blob_and_first_use_follow_native_cache_policy() {
    let scratch = Scratch::new();
    let store = Store::new(&scratch.0, Scope::NativeWindows(Some(A)));
    let key = [1; 16];
    let required = || pipeline_in_tracked(
        Some(&store), PSO, "graphics",
        |cached| {
            assert!(cached.is_none());
            Ok(())
        },
        |_| Ok(Arc::from(BLOB_A)),
        || panic!("required work does not ask for a speculative permit"),
        Some(key),
    );
    let (made, skipped, _) = with_manifest_build(false, false, key, Some((PSO, WarmBlob::Missing)), required);
    assert!(made.is_ok());
    assert_eq!(skipped, None);
    await_persistence(&store, BLOB_A);
    let loaded = pipeline_in(
        Some(&store), PSO, "graphics",
        |cached| {
            assert_eq!(cached, Some(BLOB_A));
            Ok(())
        },
        |_| panic!("required use keeps successful native cache reuse"),
    );
    assert!(loaded.is_ok());
}

#[test]
fn warm_probe_synthetic_description_counts_by_mode() {
    use super::super::manifest::ProbeBudget;

    let scratch = Scratch::new();
    let store = Store::new(&scratch.0, Scope::NativeWindows(Some(A)));
    let dir = store.entries.as_ref().unwrap();
    const COUNT: usize = 256;
    let mut names = Vec::with_capacity(COUNT);
    for i in 0..COUNT {
        let name = format!("{i:032x}");
        if i < 240 {
            assert!(write(dir, &name, &[99; 1024], false));
        }
        if (224..240).contains(&i) {
            let path = path_of(dir, &name);
            let mut damaged = fs::read(&path).unwrap();
            damaged[HEADER] ^= 1;
            fs::write(path, damaged).unwrap();
        }
        names.push(name);
    }
    let run = |mode: super::super::manifest::Mode| {
        use super::super::manifest::Mode;
        let began = Instant::now();
        let budget = ProbeBudget::new();
        let mut skipped = 0;
        let mut mismatched = 0;
        let mut descriptions = 0;
        for (i, name) in names.iter().enumerate() {
            // Model a stale association to a different valid entry.
            let hinted = if i == 0 && mode == Mode::Verify { &names[1] } else { name };
            let status = if mode == Mode::Off {
                WarmBlob::Unchecked
            } else {
                warm_blob_in(&store, hinted, &budget)
            };
            if mode == Mode::On && status == WarmBlob::Valid {
                skipped += 1;
                continue;
            }
            descriptions += 1;
            if mode == Mode::Verify && status == WarmBlob::Valid && hinted != name {
                mismatched += 1;
            }
        }
        (descriptions, skipped, mismatched, began.elapsed())
    };
    use super::super::manifest::Mode;
    let (off, 0, 0, without_io) = run(Mode::Off) else { panic!("off outcomes") };
    let (verify, 0, 1, verify_io) = run(Mode::Verify) else { panic!("verification outcomes") };
    let (on, skipped, 0, with_io) = run(Mode::On) else { panic!("on outcomes") };
    assert_eq!((off, verify, on, skipped), (COUNT, COUNT, 32, 224));
    eprintln!(
        "synthetic warm hints: descriptions off={off}, verify={verify}, on={on}, valid skips={skipped}; probe wall time off={without_io:?}, verify={verify_io:?}, on={with_io:?}",
    );
}
