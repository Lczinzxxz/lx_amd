//! `pengvin input` on Windows: there are no device nodes to tell of, only the pads.

use anyhow::Result;
use pengvin_linux::input::Controllers;

pub fn run() -> Result<()> {
    let names = Controllers::default().names();
    if names.is_empty() {
        println!("no controllers found");
    }
    for name in names {
        println!("{name}");
    }
    Ok(())
}
