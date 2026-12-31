//! Noon while the studio is open (owner 2026-12-10: "lock time to noon for best lighting"): the clock is set to
//! 12:00 when the menu opens and read back every second: it is set again only once it has moved a minute, and the
//! time it had is put back when the menu closes.
//! SET_CLOCK_TIME only; PAUSE_CLOCK is not used (VISE's vise-menu notes a null-handler fault in it on 1.0.2.1).
//! Hashes from the Kerosene SDK natives.h (MIT): SET_CLOCK_TIME, GET_CLOCK_HOURS / MINUTES / SECONDS.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;

use crate::vise_link::invoke;

const SET_CLOCK_TIME: u64 = 0x04D21127C5AD3A60;
const GET_CLOCK_HOURS: u64 = 0x3D4E6E6637D30DF7;
const GET_CLOCK_MINUTES: u64 = 0x47DC2440B1E9DDCE;
const GET_CLOCK_SECONDS: u64 = 0x9D4A0F7F49EFE541;
const HOLD_MS: u64 = 1_000;

pub static ENABLED: AtomicBool = AtomicBool::new(false);
/// Hour held while on (`noon_hour = 0..23` in villain-wear-render.txt, default 12; owner 12-16: 11:00 for captures).
pub static HOUR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(12);

/// Reads `noon_hour` (worker thread, from probe_live::configure).
pub fn configure(cfg_text: &str) {
    let h = crate::probe_logic::config_value(cfg_text, "noon_hour").and_then(|v| v.trim().parse::<u32>().ok()).filter(|h| *h < 24);
    HOUR.store(h.unwrap_or(12), Relaxed);
}
/// The photo session (photo_spot.rs) holds noon while it stands at the photo spot, also with noon off in the config.
pub static SESSION: AtomicBool = AtomicBool::new(false);

struct St {
    saved: Option<(u32, u32, u32)>,
    last_ms: u64,
}
static ST: Mutex<St> = Mutex::new(St { saved: None, last_ms: 0 });

fn clock() -> Option<(u32, u32, u32)> {
    let g = |h| invoke(h, &[]).map(|r| r[0] as u32);
    let (h, m, s) = (g(GET_CLOCK_HOURS)?, g(GET_CLOCK_MINUTES)?, g(GET_CLOCK_SECONDS)?);
    (h < 24 && m < 60 && s < 60).then_some((h, m, s))
}

fn set(h: u32, m: u32, s: u32) {
    let _ = invoke(SET_CLOCK_TIME, &[h as u64, m as u64, s as u64, 1]);
}

/// On the script thread (VISE tick). `open`: the studio is showing.
pub fn tick(open: bool) {
    let Ok(mut st) = ST.try_lock() else { return };
    let want = open && (ENABLED.load(Relaxed) || SESSION.load(Relaxed));
    if !want {
        if let Some((h, m, s)) = st.saved.take() {
            set(h, m, s);
            crate::preview_copy::note("noon_off", &format!("clock_back_to_{h:02}:{m:02}:{s:02}"));
        }
        return;
    }
    let now = crate::preview_copy::now_ms();
    if st.saved.is_none() {
        let Some(c) = clock() else { return };
        st.saved = Some(c);
        st.last_ms = 0;
        crate::preview_copy::note("noon_on", &format!("was_{:02}:{:02}:{:02}", c.0, c.1, c.2));
    }
    if now.saturating_sub(st.last_ms) >= HOLD_MS {
        st.last_ms = now;
        // read the clock first and write only once it left the held minute (a clock that cannot be read is left alone);
        // the hour alone would let the light drift through the whole hour and then jump back
        let target = HOUR.load(Relaxed);
        if needs_write(clock(), target) {
            set(target, 0, 0);
        }
    }
}

/// The clock is set only when it was read and is no longer in the held hour's first minute.
fn needs_write(cur: Option<(u32, u32, u32)>, target_hour: u32) -> bool {
    cur.is_some_and(|(h, m, _)| h != target_hour || m != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_only_when_the_hour_differs() {
        assert!(!needs_write(Some((12, 0, 40)), 12));
        assert!(needs_write(Some((12, 1, 0)), 12), "a minute past: set again, the light does not drift");
        assert!(needs_write(Some((13, 0, 0)), 12));
        assert!(!needs_write(None, 12));
    }
}
