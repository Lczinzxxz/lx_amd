//! The key bindings as a player knows them: one row for each thing to do ("Reload"), whatever number
//! of the title's actions stand for it, and changing a row's key in the text of a key bindings file.

use rico::keyboard_events::{DEFAULT_KEY_BINDS, MOVEMENT, PARTIAL_PRESS, bindings, door_on, part_hit_from_door, readable_bindings};

pub struct KeyRow {
    pub label: &'static str,
    pub help: &'static str,
    actions: &'static [&'static str],
}

pub struct KeyGroup {
    pub title: &'static str,
    pub rows: &'static [KeyRow],
}

const fn row(label: &'static str, help: &'static str, actions: &'static [&'static str]) -> KeyRow {
    KeyRow { label, help, actions }
}

pub static GROUPS: [KeyGroup; 5] = [
    KeyGroup {
        title: "Moving",
        rows: &[
            row("Move forward", "Walks forward and accelerates.", &["MOVE_FORWARD"]),
            row("Move back", "Walks back, brakes and reverses.", &["MOVE_BACK"]),
            row("Move left", "Walks and steers left.", &["MOVE_LEFT"]),
            row("Move right", "Walks and steers right.", &["MOVE_RIGHT"]),
            row("Sprint", "Runs. Tap to run faster.", &["INPUT_SPRINT"]),
            row("Jump or climb", "Jumps, climbs, swims up and opens the parachute.", &["INPUT_JUMP", "INPUT_DIVE_ASCEND", "INPUT_PARACHUTE_DEPLOY"]),
            row("Crouch", "Crouches and dives.", &["INPUT_DUCK", "INPUT_DIVE"]),
            row("Take cover", "Takes cover and leaves it.", &["INPUT_COVER", "INPUT_COVER_AIM"]),
            row("Gentle movement on or off", "Keys count as a light push of the stick or trigger while this is on: walk slowly and drive gently.", &["PARTIAL_PRESS"]),
        ],
    },
    KeyGroup {
        title: "Fighting",
        rows: &[
            row("Fire", "Fires the weapon in hand, on foot and in vehicles.", &[
                "INPUT_ATTACK", "INPUT_VEH_ATTACK", "INPUT_VEH_CAR_ATTACK", "INPUT_VEH_BOAT_ATTACK", "INPUT_VEH_PASSENGER_ATTACK",
                "INPUT_VEH_PLANE_ATTACK", "INPUT_VEH_FLY_ATTACK", "INPUT_PARACHUTE_ATTACK",
            ]),
            row("Reload", "Reloads the weapon in hand.", &["INPUT_RELOAD", "INPUT_VEH_RELOAD"]),
            row("Hit", "Hits with the hands or the weapon in them.", &[
                "INPUT_MELEE_ATTACK", "INPUT_MELEE_ATTACK_LIGHT", "INPUT_MELEE_ATTACK_HEAVY", "INPUT_MELEE_GRAPPLE_ATTACK",
                "INPUT_MELEE_GRAPPLE_ATTACK_LIGHT", "INPUT_MELEE_GRAPPLE_ATTACK_HEAVY", "INPUT_VEHICLE_MELEE",
            ]),
            row("Block", "Blocks and dodges in a fight.", &["INPUT_MELEE_BLOCK", "INPUT_MELEE_COUNTER"]),
            row("Weapon wheel", "Hold to choose a weapon.", &["INPUT_OPEN_WHEEL_MENU", "0xc294bf44", "0x16b3b441", "INPUT_QUICK_EQUIP_ITEM"]),
            row("Draw or put away weapon", "Tap to draw the weapon or put it away.", &["INPUT_TOGGLE_HOLSTER", "INPUT_VEH_TOGGLE_HOLSTER", "INPUT_PARACHUTE_TOGGLE_HOLSTER"]),
            row("Next weapon", "Takes the next weapon.", &["INPUT_NEXT_WEAPON", "INPUT_SELECT_NEXT_WEAPON", "INPUT_VEH_SELECT_NEXT_WEAPON", "INPUT_VEH_FLY_SELECT_NEXT_WEAPON"]),
            row("Previous weapon", "Takes the previous weapon.", &["INPUT_PREV_WEAPON", "INPUT_SELECT_PREV_WEAPON", "INPUT_VEH_SELECT_PREV_WEAPON", "INPUT_VEH_FLY_SELECT_PREV_WEAPON"]),
            row("Special ability", "Turns the character's special ability on and off.", &["INPUT_SPECIAL_ABILITY", "INPUT_SPECIAL_ABILITY_ACTION", "INPUT_SPECIAL_ABILITY_EXIT"]),
            row("Switch shoulder", "Aims over the other shoulder.", &["INPUT_SWITCH_SHOULDER"]),
            row("Scope or firing mode", "Changes the weapon's scope or firing mode.", &["INPUT_SWITCH_FIRING_MODE", "INPUT_TOGGLE_WEAPON_SCOPE"]),
            row("Drop weapon", "Drops the weapon in hand.", &["INPUT_DROP_WEAPON"]),
            row("Drop ammo", "Drops ammunition.", &["INPUT_DROP_AMMO"]),
        ],
    },
    KeyGroup {
        title: "People and things",
        rows: &[
            row("Pick up or loot", "Picks up, loots and puts down.", &["INPUT_PICKUP", "INPUT_PICKUP_CARRIABLE", "INPUT_PICKUP_CARRIABLE2", "INPUT_LOOT", "INPUT_LOOT2", "INPUT_LOOT3", "INPUT_DROP"]),
            row("Greet", "The friendly choice while looking at someone.", &["INPUT_INTERACT_LOCKON_POS", "INPUT_INTERACT_POS", "INPUT_EMOTE_GREET"]),
            row("Antagonize", "The unfriendly choice while looking at someone.", &["INPUT_INTERACT_LOCKON_NEG", "INPUT_INTERACT_NEG"]),
            row("Interact or rob", "Uses what is in front of you, and robs while looking at someone.", &["INPUT_CONTEXT_Y", "INPUT_INTERACT_LOCKON_ROB", "INPUT_INTERACT_LOCKON_Y"]),
            row("Phone", "Takes out the phone.", &["INPUT_PHONE"]),
            row("Switch character", "Changes between Jason and Lucia.", &["INPUT_SWITCH_CHARACTER"]),
            row("Quick use item", "Uses the chosen item.", &["INPUT_QUICK_USE_ITEM", "INPUT_QUICK_USE_ITEM_ALT"]),
        ],
    },
    KeyGroup {
        title: "Vehicles",
        rows: &[
            row("Enter vehicle", "Gets into a vehicle.", &["INPUT_ENTER"]),
            row("Leave vehicle", "Gets out of a vehicle.", &["INPUT_VEH_EXIT"]),
            row("Handbrake", "Pulls the handbrake; hops on a bicycle.", &["INPUT_VEH_HANDBRAKE", "INPUT_VEH_HANDBRAKE_ALT", "INPUT_VEH_JUMP", "INPUT_VEH_PUSHBIKE_JUMP"]),
            row("Boost or pedal fast", "Uses a car's boost and pedals faster on a bicycle.", &["INPUT_VEH_CAR_BOOST", "INPUT_VEH_PUSHBIKE_SPRINT", "INPUT_VEH_PUSHBIKE_SPRINT_ALT"]),
            row("Horn", "Sounds the horn or siren.", &["INPUT_VEH_HORN"]),
            row("Headlights", "Changes the headlights.", &["INPUT_VEH_HEADLIGHT_NEXT"]),
            row("Left indicator", "Turns the left indicator on and off.", &["INPUT_VEH_INDICATOR_LEFT"]),
            row("Right indicator", "Turns the right indicator on and off.", &["INPUT_VEH_INDICATOR_RIGHT"]),
            row("Roof", "Opens and closes the roof.", &["INPUT_VEH_ROOF"]),
            row("Duck", "Ducks in a vehicle.", &["INPUT_VEH_DUCK"]),
            row("Change seat", "Moves to another seat.", &["INPUT_VEH_SHUFFLE"]),
            row("Radio wheel or next station", "Hold to choose a station, tap for the next one.", &["INPUT_VEH_RADIO_WHEEL", "INPUT_VEH_NEXT_RADIO"]),
            row("Previous station", "Changes to the previous station.", &["INPUT_VEH_PREV_RADIO"]),
            row("Next track", "Skips to the next track.", &["INPUT_VEH_NEXT_RADIO_TRACK"]),
            row("Previous track", "Goes back a track.", &["INPUT_VEH_PREV_RADIO_TRACK"]),
        ],
    },
    KeyGroup {
        title: "Camera and map",
        rows: &[
            row("Music on foot", "Hold for the earbuds' or a house radio's stations; scroll to change.", &["INPUT_PLAYER_MENU"]),
            row("Map", "Opens the map.", &["INPUT_MAP"]),
            row("Change camera", "Changes how far behind the camera is.", &["INPUT_NEXT_CAMERA", "INPUT_SWITCH_CAMERA", "0x7e29e406"]),
            row("Focus on a point of interest", "Turns the view to what is worth seeing.", &["INPUT_FOCUS_CAM", "INPUT_FOCUS_CAM_HOLD"]),
            row("Look behind or cinematic camera", "Looks behind; hold in a vehicle for the cinematic camera.", &["INPUT_LOOK_BEHIND", "INPUT_CINEMATIC_CAM", "INPUT_CINEMATIC_CAM_HOLD", "INPUT_CINEMATIC_CAM_CHANGE_SHOT"]),
            row("Photo mode", "Opens photo mode.", &["INPUT_OPEN_PHOTO_MODE", "INPUT_PHOTO_MODE"]),
            row("Show HUD and radar", "Shows the HUD for a moment; hold to change the radar.", &["INPUT_REVEAL_HUD", "INPUT_SELECT_RADAR_MODE", "INPUT_MULTIPLAYER_INFO"]),
        ],
    },
];

/// Every row, in the groups' order.
pub fn rows() -> impl Iterator<Item = &'static KeyRow> {
    GROUPS.iter().flat_map(|group| group.rows)
}

/// The key of an action of one key only in `text`, or the one it has without a line there.
fn single_default(action: &str) -> Option<&'static str> {
    MOVEMENT.iter().chain([&PARTIAL_PRESS]).find(|(name, _)| *name == action).map(|(_, key)| *key)
}

fn single(action: &str) -> bool {
    single_default(action).is_some()
}

/// `row`'s keys in `text`, the first one first.
pub fn keys(text: &str, row: &KeyRow) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let all = readable_bindings(text);
    for action in row.actions {
        let mut own = all.iter().filter(|b| b.action == *action).map(|b| b.key).peekable();
        if own.peek().is_none() && let Some(key) = single_default(action) {
            found.push(key.to_owned());
        }
        // The first of the row's actions that has a key speaks for it.
        for key in own {
            if !found.iter().any(|known| known.eq_ignore_ascii_case(key)) {
                found.push(key.to_owned());
            }
        }
        if !found.is_empty() {
            break;
        }
    }
    found
}

/// The other rows one of whose keys is `key`.
pub fn others(text: &str, row: &KeyRow, key: &str) -> Vec<&'static str> {
    rows()
        .filter(|other| !std::ptr::eq(*other, row))
        .filter(|other| keys(text, other).iter().any(|k| k.eq_ignore_ascii_case(key)))
        .map(|other| other.label)
        .collect()
}

/// `text` with `row`'s first key changed to `key`. A key of movement and the one it takes the place
/// of change places; any other key may do several things, as a controller's button does.
pub fn rebound(text: &str, row: &KeyRow, key: &str) -> Result<String, String> {
    let was = keys(text, row).into_iter().next().ok_or_else(|| format!("{} has no key to change.", row.label))?;
    if was.eq_ignore_ascii_case(key) {
        return Ok(text.to_owned());
    }
    let mut text = text.to_owned();
    // Movement's lines may be missing from a file; they then have their usual keys.
    let has = |text: &str, action: &str| bindings(text).unwrap_or_default().iter().any(|b| b.action == action);
    for (action, usual) in MOVEMENT.iter().chain([&PARTIAL_PRESS]) {
        if !has(&text, action) {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("{action} = {usual}\n"));
        }
    }
    let all = bindings(&text)?;
    let one = row.actions.iter().any(|action| single(action));
    if !one && let Some(taken) = all.iter().find(|b| single(b.action) && b.key.eq_ignore_ascii_case(key)) {
        let label = rows().find(|other| other.actions.contains(&taken.action)).map_or(taken.action, |other| other.label);
        return Err(format!("{} is the key for \"{label}\". Change that one first.", shown(key)));
    }
    if let Some(door) = row.actions.iter().find_map(|action| door_on(&text, action, key)) {
        let label = rows().find(|other| other.actions.contains(&door)).map_or(door, |other| other.label);
        return Err(format!("{} is the key for \"{label}\". Change that one first.", shown(key)));
    }
    let mut edits: Vec<(std::ops::Range<usize>, &str)> = Vec::new();
    for b in &all {
        let mine = row.actions.contains(&b.action);
        if mine && b.key.eq_ignore_ascii_case(&was) {
            edits.push((b.range.clone(), key));
        } else if one && !mine && b.key.eq_ignore_ascii_case(key) {
            edits.push((b.range.clone(), &was));
        }
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut changed = text.clone();
    for (range, key) in edits {
        changed.replace_range(range, key);
    }
    bindings(&changed)?;
    Ok(part_hit_from_door(&changed).into_owned())
}

/// `text` with `row`'s first key as PengVIn sets it.
pub fn reset(text: &str, row: &KeyRow) -> Result<String, String> {
    let usual = keys(DEFAULT_KEY_BINDS, row).into_iter().next().ok_or("no usual key")?;
    rebound(text, row, &usual)
}

/// How a key bindings file is named in the config: from the program's own folder where it lies in it
/// (Windows), so that folder can move.
pub fn place(file: &std::path::Path) -> Result<String, String> {
    #[cfg(windows)]
    let file = file.strip_prefix(pengvin_core::paths::home()).unwrap_or(file);
    file.to_str().map(str::to_owned).ok_or_else(|| "Invalid key bindings path".to_owned())
}

/// A key's name as a player reads it.
pub fn shown(key: &str) -> String {
    let named = match key.to_ascii_lowercase().as_str() {
        "leftclick" => "Left mouse button",
        "rightclick" => "Right mouse button",
        "middleclick" => "Middle mouse button",
        "mouse4" => "Mouse button 4",
        "mouse5" => "Mouse button 5",
        "wheelup" => "Mouse wheel up",
        "wheeldown" => "Mouse wheel down",
        "shift" => "Left Shift",
        "ctrl" => "Left Ctrl",
        "alt" => "Left Alt",
        "rightshift" => "Right Shift",
        "rightctrl" => "Right Ctrl",
        "rightalt" => "Right Alt",
        "capslock" => "Caps Lock",
        "pageup" => "Page Up",
        "pagedown" => "Page Down",
        "arrowup" => "Up arrow",
        "arrowdown" => "Down arrow",
        "arrowleft" => "Left arrow",
        "arrowright" => "Right arrow",
        "comma" => ",",
        "period" => ".",
        "minus" => "-",
        "equals" => "=",
        "leftbracket" => "[",
        "rightbracket" => "]",
        "semicolon" => ";",
        "quote" => "'",
        "slash" => "/",
        "backslash" => "\\",
        "backquote" => "`",
        other => return other.strip_prefix("numpad").map_or_else(|| key.to_owned(), |digit| format!("Numpad {digit}")),
    };
    named.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(label: &str) -> &'static KeyRow {
        rows().find(|row| row.label == label).unwrap()
    }

    #[test]
    fn every_row_has_a_key_and_can_change_and_come_back() {
        for row in rows() {
            let first = keys(DEFAULT_KEY_BINDS, row).into_iter().next().unwrap_or_else(|| panic!("{} has no key", row.label));
            let changed = rebound(DEFAULT_KEY_BINDS, row, "Numpad3").unwrap();
            assert_eq!(keys(&changed, row)[0], "Numpad3", "{}", row.label);
            assert_eq!(keys(&reset(&changed, row).unwrap(), row)[0].to_lowercase(), first.to_lowercase(), "{}", row.label);
        }
    }

    #[test]
    fn a_wrong_line_takes_no_other_rows_key() {
        let text = format!("{DEFAULT_KEY_BINDS}\nINPUT_PHONE = NoSuchKey\n");
        assert!(bindings(&text).is_err());
        assert_eq!(keys(&text, named("Sprint")), keys(DEFAULT_KEY_BINDS, named("Sprint")));
    }

    #[test]
    fn a_condition_stays_and_other_actions_keep_their_key() {
        let text = rebound(DEFAULT_KEY_BINDS, named("Horn"), "T").unwrap();
        assert!(text.contains("INPUT_VEH_HORN = T unless RICO_NITROUS, Shift if RICO_NITROUS"));
        assert!(text.contains("INPUT_INTERACT_LOCKON_A = G"));
    }

    #[test]
    fn a_vehicle_key_never_hits_too() {
        let text = rebound(DEFAULT_KEY_BINDS, named("Enter vehicle"), "T").unwrap();
        assert_eq!(keys(&text, named("Enter vehicle")), ["T", "E"]);
        assert_eq!(keys(&text, named("Hit")), ["G"]);
        let refused = rebound(DEFAULT_KEY_BINDS, named("Hit"), "f").unwrap_err();
        assert!(refused.contains("vehicle"), "{refused}");
    }

    #[test]
    fn movement_changes_places_and_is_not_taken() {
        let text = rebound(DEFAULT_KEY_BINDS, named("Move left"), "Q").unwrap();
        assert_eq!(keys(&text, named("Move left")), ["Q"]);
        assert_eq!(keys(&text, named("Take cover")), ["A"]);
        let refused = rebound(DEFAULT_KEY_BINDS, named("Reload"), "w").unwrap_err();
        assert!(refused.contains("Move forward"), "{refused}");
    }
}
