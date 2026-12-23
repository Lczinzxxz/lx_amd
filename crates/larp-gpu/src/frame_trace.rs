//! Opt-in native frame trace for repeatable local comparisons.
use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

struct Trace {
    start: Instant,
    sequence: AtomicU64,
    rows: SyncSender<Row>,
}

struct Row {
    frame: u64,
    elapsed_us: u64,
    displayed: [u64; 2],
}

impl Trace {
    fn open() -> io::Result<Option<Self>> {
        let Some(path) = std::env::var_os("LX_DXR_FRAME_CSV").map(PathBuf::from) else { return Ok(None) };
        if !path.is_absolute() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "LX_DXR_FRAME_CSV needs an absolute path"));
        }
        let file = OpenOptions::new().write(true).create_new(true).open(&path)?;
        let (rows, read) = sync_channel(512);
        std::thread::Builder::new().name("lx-frame-csv".into()).spawn(move || {
            if let Err(error) = drain(BufWriter::new(file), read) {
                tracing::warn!(%error, file = %path.display(), "could not write the frame trace");
            }
        })?;
        Ok(Some(Self { start: Instant::now(), sequence: AtomicU64::new(0), rows }))
    }
}

pub(super) fn sample(presents: impl FnOnce() -> [u64; 2]) {
    static TRACE: OnceLock<Option<Trace>> = OnceLock::new();
    let Some(trace) = TRACE.get_or_init(|| match Trace::open() {
        Ok(trace) => trace,
        Err(error) => {
            tracing::warn!(%error, "could not start LX_DXR_FRAME_CSV");
            None
        }
    }) else { return };
    // Never block the render thread on disk. The writer reports any gaps in
    // frame indices, and flushes even when the title is stalled.
    let _ = trace.rows.try_send(Row {
        frame: trace.sequence.fetch_add(1, Ordering::Relaxed),
        elapsed_us: trace.start.elapsed().as_micros().min(u64::MAX as u128) as u64,
        displayed: presents(),
    });
}

fn drain(mut out: impl Write, input: Receiver<Row>) -> io::Result<()> {
    writeln!(out, "native_frame,elapsed_us,interval_us,native_presents,generated_presents,skipped_samples")?;
    let mut last = None;
    let mut rows = 0usize;
    loop {
        match input.recv_timeout(Duration::from_millis(500)) {
            Ok(row) => {
                write_row(&mut out, &row, last.as_ref())?;
                last = Some(row);
                rows += 1;
                if rows.is_multiple_of(64) {
                    out.flush()?;
                }
            }
            Err(RecvTimeoutError::Timeout) => out.flush()?,
            Err(RecvTimeoutError::Disconnected) => return out.flush(),
        }
    }
}

fn write_row(out: &mut impl Write, row: &Row, last: Option<&Row>) -> io::Result<()> {
    let skipped = last.map_or(row.frame, |r| row.frame.saturating_sub(r.frame).saturating_sub(1));
    let interval = last.filter(|_| skipped == 0).map(|r| row.elapsed_us.saturating_sub(r.elapsed_us));
    let [native, generated] = row.displayed;
    if let Some(interval) = interval {
        writeln!(out, "{},{},{interval},{native},{generated},{skipped}", row.frame, row.elapsed_us)
    } else {
        writeln!(out, "{},{},,{native},{generated},{skipped}", row.frame, row.elapsed_us)
    }
}

#[test]
fn frame_trace_does_not_treat_a_dropped_sample_as_a_stall() {
    let rows = [
        Row { frame: 0, elapsed_us: 10, displayed: [7, 2] },
        Row { frame: 1, elapsed_us: 14, displayed: [8, 3] },
        Row { frame: 4, elapsed_us: 40, displayed: [11, 6] },
    ];
    let (send, read) = sync_channel(3);
    for row in rows { send.send(row).unwrap(); }
    drop(send);
    let mut csv = Vec::new();
    drain(&mut csv, read).unwrap();
    let text = String::from_utf8(csv).unwrap();
    assert!(text.ends_with("0,10,,7,2,0\n1,14,4,8,3,0\n4,40,,11,6,2\n"));
}
