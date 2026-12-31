//! Debug and capture tooling for the test suite. Compiled only with the `testkit` cargo feature; a player
//! build contains none of it. The modules are re-exported at the crate root so their `crate::<name>::` paths
//! keep working.

pub(crate) mod card_capture;
pub(crate) mod card_capture_logic;
#[cfg(not(windows))]
pub(crate) mod card_grab;
/// The Windows frame copy lives with the D3D12 overlay it records into.
#[cfg(windows)]
pub(crate) use crate::render::card_grab;
pub(crate) mod card_player;
pub(crate) mod card_player_logic;
pub(crate) mod fur_capture;
pub(crate) mod fur_probe;
#[allow(dead_code)]
pub(crate) mod fur_probe_logic;
#[allow(dead_code)]
pub(crate) mod native_trace;
pub(crate) mod native_trace_logic;
pub(crate) mod owner_input_logic;
pub(crate) mod photo_spot;
pub(crate) mod photo_spot_logic;
pub(crate) mod probe;
pub(crate) mod probe_exp;
pub(crate) mod probe_exp_logic;
pub(crate) mod recolor_logic;
pub(crate) mod recolor_test;
pub(crate) mod shop_cam_log;
pub(crate) mod shop_cam_logic;
pub(crate) mod test_suite;
pub(crate) mod test_suite_logic;
pub(crate) mod tint_test;
