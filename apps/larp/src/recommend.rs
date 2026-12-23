//! Print the same recommendation used by the F10 report.

use std::io;

pub fn run() -> io::Result<()> {
    let report = larp_hle::recommendation::Report::new(larp_gpu::hwinfo::detect());
    report.write_cli(&mut io::stdout().lock())
}
