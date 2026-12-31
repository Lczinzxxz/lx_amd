//! What taking input focus means to the features, whichever input backend takes it.

/// The studio or the animation wheel takes focus: body shape, and face sculpt read the live character
/// again (so a Just exit leaves nothing behind), then the input backend grabs the pointer and blocks the title.
pub(crate) fn open() {
    revert_unworn();
    crate::input::hooks::on_open();
}

/// Body and face (with skin tone and bounce) go back to what the last Wear saved: menu open, and the Reset
/// button (owner 12-19: Reset left the body and face sliders moved since).
pub(crate) fn revert_unworn() {
    crate::body_shape::reload_on_open();
    crate::face_sculpt::reload_on_open();
    crate::walk_style::reload_on_open();
    crate::body_presets::reload_on_open();
}
