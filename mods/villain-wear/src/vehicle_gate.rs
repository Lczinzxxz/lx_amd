//! Vehicle gate, live part (owner 12-11: no Villain Wear menu in a vehicle). Rules and tests: vehicle_gate_logic.rs.
//! Script thread (VISE tick, every SCAN_MS): IS_PED_IN_ANY_VEHICLE for the real player (driver or passenger) is
//! published as an atomic fact; the overlay thread checks it (overlay.rs, the single open path SINK.take_toggle, which
//! F3 and the RB + D-pad Left chord both feed). No native for "entering/exiting" is used: none is verified in our
//! docs, so the fact flips when the game reports the ped in the vehicle.
//! Native: hash, layout and citation are fur_hostility.rs's (nat::IS_PED_IN_ANY_VEHICLE, natives-verified-1.0.2.1.md:279).

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering::Relaxed};

use crate::vehicle_gate_logic as vg;
use crate::vise_link::invoke;

/// Scan period in a vehicle (and while the fact is unknown).
const SCAN_MS: u64 = 100;
/// Scan period on foot; well inside `vg::STALE_MS`.
const SCAN_ON_FOOT_MS: u64 = 500;

static CODE: AtomicU8 = AtomicU8::new(vg::UNKNOWN);
static STAMP: AtomicU64 = AtomicU64::new(0);
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Overlay thread: the fact now (unknown when stale).
pub fn effective() -> u8 {
    vg::effective(CODE.load(Relaxed), STAMP.load(Relaxed), crate::preview_copy::now_ms())
}

fn publish(code: u8, now: u64) {
    let prev = CODE.swap(code, Relaxed);
    STAMP.store(now.max(1), Relaxed);
    if prev != code {
        crate::log(&format!("vehicle_gate: state {prev} -> {code} (0 unknown, 1 on foot, 2 in vehicle)"));
    }
}

/// Script thread (VISE tick).
pub fn tick() {
    let now = crate::preview_copy::now_ms();
    if now < NEXT.load(Relaxed) {
        return;
    }
    let period = if CODE.load(Relaxed) == vg::ON_FOOT { SCAN_ON_FOOT_MS } else { SCAN_MS };
    NEXT.store(now + period, Relaxed);
    if crate::preview_copy::base() == 0 || !crate::vise_link::attached() || crate::gate_feed::SHUTDOWN.load(Relaxed) {
        return;
    }
    if crate::model_swap::BUSY.load(Relaxed) {
        return; // keep the last fact; it goes stale into unknown
    }
    let me = match crate::guard::guarded(|| invoke(crate::fur_hostility::PLAYER_PED_ID, &[])) {
        Ok(Some(r)) if (r[0] | r[1]) != 0 => (r[0], r[1]),
        _ => return publish(vg::UNKNOWN, now),
    };
    let code = match crate::guard::guarded(|| invoke(crate::fur_hostility::IS_PED_IN_ANY_VEHICLE, &[me.0, me.1, 0, 0, 0])) {
        Ok(Some(r)) => if r[0] as u32 != 0 { vg::IN_VEHICLE } else { vg::ON_FOOT },
        _ => vg::UNKNOWN,
    };
    publish(code, now);
}
