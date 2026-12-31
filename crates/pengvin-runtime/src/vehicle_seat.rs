//! The player's seat and vehicle for keyboard and mouse. The title keeps the driver's and the
//! passengers' actions on in every seat, and every vehicle's actions in every vehicle, so RICO
//! cannot tell a passenger from the driver, or a helicopter from a car, by its actions; this reads
//! both from the title a few times a second.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::script_hook::{Cells, Native, Natives};

/// The title's "weapon" of bare hands.
const UNARMED: u32 = 0x5595_784f;
/// Frames between reads (a seat change takes the title far longer).
const READ_EVERY: u32 = 6;
/// The driver's seat index of GET_PED_IN_VEHICLE_SEAT.
const DRIVER_SEAT: i32 = -1;

static LAST_READ: AtomicU32 = AtomicU32::new(0);

static WASHER: AtomicBool = AtomicBool::new(false);

pub(crate) fn holding_pressure_washer() -> bool {
    WASHER.load(Ordering::Relaxed)
}

pub(crate) fn wanted() -> bool {
    rico::enabled() || rico::pad::layout::stick_drives()
}

pub(crate) fn due(frame: u32) -> bool {
    wanted() && rico::keyboard_events::weapon_steps_wanted() || wanted() && frame.wrapping_sub(LAST_READ.load(Ordering::Relaxed)) >= READ_EVERY
}

/// Reads the player on a script the title can identify.
pub(crate) fn tick(frame: u32, ped_exists: bool, n: &Natives<'_>) {
    LAST_READ.store(frame, Ordering::Relaxed);
    let ped = if ped_exists { call(n, Native::PlayerPedId, &[], 2) } else { [0; 16] };
    let (in_vehicle, driver, aircraft, nitrous) = read(n, &ped[..2]);
    let on_foot = ped[0] != 0 && !in_vehicle;
    let weapon = on_foot.then(|| call(n, Native::GetSelectedPedWeapon, &ped[..2], 1)[0] as u32);
    rico::keyboard_events::set_selected_weapon(weapon);
    drivers_gun(n, &ped[..2], driver && !aircraft);
    next_weapon(n, [ped[0], ped[1]], weapon);
    rico::keyboard_events::set_vehicle(in_vehicle, driver, aircraft, nitrous);
    WASHER.store(on_foot && has_pressure_washer(n, &ped[..2]), Ordering::Relaxed);
}

/// Remembers the gun last in the player's hand, and gives it to the driver who presses the aim key without one. A short
/// press with one puts it away.
/// Only guns fired with one hand: the title lets a driver hold no others.
fn drivers_gun(n: &Natives<'_>, ped: &[u64], drives: bool) {
    /// The player and the gun, as the two protagonists carry their own.
    static LAST: std::sync::Mutex<([u64; 2], u64)> = std::sync::Mutex::new(([0; 2], 0));
    static SHOWN: AtomicU32 = AtomicU32::new(0);
    let wanted = rico::keyboard_events::take_gun_wanted();
    let unwanted = rico::keyboard_events::take_gun_unwanted();
    if ped[0] == 0 {
        rico::keyboard_events::set_drivers_gun(false, false);
        return;
    }
    let mut cell = Cells([0; 16]);
    call(n, Native::CurrentWeapon, &[ped[0], ped[1], cell.0.as_mut_ptr() as u64, 0, 0], 1);
    let weapon = cell.0[0] & 0xffff_ffff;
    let group = |weapon: u64| if weapon == 0 { 0 } else { call(n, Native::WeaponGroup, &[weapon], 1)[0] as u32 };
    static SIDEARMS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let sidearms = *SIDEARMS.get_or_init(|| group(crate::route::rush_hour::PISTOL));
    let one_handed = |weapon: u64| weapon != 0 && [sidearms, rico::keyboard_events::GROUP_SMG].contains(&group(weapon));
    if SHOWN.swap(weapon as u32, Ordering::Relaxed) != weapon as u32 {
        tracing::info!(drives, weapon = format_args!("{weapon:#x}"), group = format_args!("{:#x}", group(weapon)), one_handed = one_handed(weapon), "player's weapon");
    }
    let gun = one_handed(weapon);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if gun {
        *last = ([ped[0], ped[1]], weapon);
    }
    rico::keyboard_events::set_drivers_gun(drives && !gun, drives && gun);
    if unwanted && drives && gun {
        tracing::info!("the driver's gun is put away, by the aim key");
        call(n, Native::SelectWeapon, &[ped[0], ped[1], u64::from(UNARMED), 1, 0, 0, 0, 0], 0);
        return;
    }
    if !(wanted && drives && !gun) {
        return;
    }
    let carried = |weapon: u64| call(n, Native::CarryingWeapon, &[ped[0], ped[1], weapon], 1)[0] & 0xff != 0;
    let mine = last.0[..] == *ped && last.1 != 0 && carried(last.1);
    let gun = if mine { Some(last.1) } else {
        crate::route::rush_hour::WEAPONS.iter().map(|&weapon| u64::from(weapon)).find(|&weapon| one_handed(weapon) && carried(weapon))
    };
    tracing::info!(gun = ?gun.map(|gun| format!("{gun:#x}")), mine, "the driver's gun, by the aim key");
    if let Some(gun) = gun {
        call(n, Native::SelectWeapon, &[ped[0], ped[1], gun, 1, 0, 0, 0, 0], 0);
    }
}

/// The slot of the title's weapon wheel a weapon group is in, k·45° counter-clockwise from the right.
fn wheel_slot(group: u32) -> Option<usize> {
    const fn is(name: &str) -> u32 {
        crate::route::downtown::joaat(name.as_bytes())
    }
    const SLOTS: [(u32, usize); 5] = [
        (is("GROUP_UNARMED"), 0),
        (is("GROUP_MELEE"), 0),
        (is("GROUP_PISTOL"), 2),
        (is("GROUP_THROWN"), 3),
        (is("GROUP_HELD"), 7),
    ];
    SLOTS.iter().find(|slot| slot.0 == group).map(|slot| slot.1)
}

/// The next weapon by the scroll wheel, on foot with the weapon wheel closed: from slot to slot of that wheel, clockwise for a
/// step up, over the slots that hold something. In a slot, the weapon last in hand.
fn next_weapon(n: &Natives<'_>, ped: [u64; 2], weapon: Option<u32>) {
    /// Shown first in the slot of things to hold, before a fishing rod.
    const BINOCULARS: u32 = 0xa120_af7b;
    /// The player, the weapon last held of each slot, the one chosen last and when.
    type Seen = ([u64; 2], [u32; 8], Option<(u32, std::time::Instant)>);
    static SEEN: std::sync::Mutex<Seen> = std::sync::Mutex::new(([0; 2], [0; 8], None));
    let steps = rico::keyboard_events::take_weapon_steps();
    let Some(weapon) = weapon else { return };
    let slot = |weapon: u32| wheel_slot(call(n, Native::WeaponGroup, &[u64::from(weapon)], 1)[0] as u32);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.0 != ped {
        *seen = (ped, [0; 8], None);
    }
    if weapon != 0 && let Some(k) = slot(weapon) {
        seen.1[k] = weapon;
    }
    if steps == 0 {
        return;
    }
    let carried = |weapon: u32| call(n, Native::CarryingWeapon, &[ped[0], ped[1], u64::from(weapon)], 1)[0] & 0xff != 0;
    let mut slots = [0u32; 8];
    slots[0] = UNARMED;
    for &weapon in crate::route::rush_hour::WEAPONS {
        if carried(weapon) && let Some(k) = slot(weapon) && (slots[k] == 0 || seen.1[k] == weapon || (seen.1[k] != slots[k] && weapon == BINOCULARS)) {
            slots[k] = weapon;
        }
    }
    // While the last choice is on its way to the hand, the next step goes on from it.
    let from = seen.2.filter(|last| last.1.elapsed().as_millis() < 1500).map_or(weapon, |last| last.0);
    let mut k = slot(from).unwrap_or(0);
    for _ in 0..steps.unsigned_abs().min(8) {
        k = (1..=8).map(|i| if steps > 0 { (k + 8 - i) % 8 } else { (k + i) % 8 }).find(|&k| slots[k] != 0).unwrap_or(k);
    }
    tracing::info!(steps, from = format_args!("{from:#x}"), to = format_args!("{:#x}", slots[k]), slot = k, "next weapon");
    if slots[k] != from {
        seen.2 = Some((slots[k], std::time::Instant::now()));
        call(n, Native::SelectWeapon, &[ped[0], ped[1], u64::from(slots[k]), 1, 0, 0, 0, 0], 0);
    }
}

fn has_pressure_washer(n: &Natives<'_>, ped: &[u64]) -> bool {
    const PRESSURE_WASHER: u64 = 0x606e_d572_64fd_767c;
    const PRESSURE_WASHER_WAND: u64 = 0x5000_5b90_bc67_8d81;
    [Native::RightHandEntity, Native::LeftHandEntity].into_iter().any(|hand| {
        let object = call(n, hand, ped, 2);
        object[0] != 0 && matches!(call(n, Native::GetEntityModel, &object[..2], 1)[0], PRESSURE_WASHER | PRESSURE_WASHER_WAND)
    })
}

/// (in a vehicle, in its driver's seat, the vehicle is a helicopter or a plane, a car or boat fitted with nitrous).
fn read(n: &Natives<'_>, ped: &[u64]) -> (bool, bool, bool, bool) {
    if ped[0] == 0 {
        return (false, false, false, false);
    }
    let vehicle = call(n, Native::GetVehiclePedIsUsing, &[ped[0], ped[1], 0], 2);
    if vehicle[0] == 0 {
        return (false, false, false, false);
    }
    let driver = call(
        n,
        Native::SeatOccupant,
        &[vehicle[0], vehicle[1], u64::from(DRIVER_SEAT as u32)],
        2,
    );
    let model = call(n, Native::GetEntityModel, &[vehicle[0], vehicle[1]], 1)[0];
    let yes = |native| call(n, native, &[model], 1)[0] as u32 != 0;
    let aircraft = yes(Native::IsThisModelAHeli) || yes(Native::IsThisModelAPlane);
    // Distinct entities can share the first cell of the handle.
    let driving = driver[..2] == ped[..2];
    let nitrous = driving
        && !aircraft
        && !yes(Native::IsThisModelABike)
        && call(n, Native::HasNitrous, &vehicle[..2], 1)[0] as u32 != 0;
    (true, driving, aircraft, nitrous)
}

fn call(n: &Natives<'_>, native: Native, args: &[u64], returns: usize) -> [u64; 16] {
    let mut cells = Cells([0; 16]);
    cells.0[..args.len()].copy_from_slice(args);
    n.call(native, &mut cells, args.len(), returns).0
}
