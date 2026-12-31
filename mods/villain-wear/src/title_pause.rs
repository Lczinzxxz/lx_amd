//! Whether the title's pause menu or front end is up (owner 12-17: Villain Wear must not open then; a click of ours
//! fell through to the title's Settings and Photo Studio). One reader for the open path (overlay.rs) and the animation
//! wheel (anim_wheel.rs). The four flags are bytes at the title base + offset, read from the title's own image.
//! UNVERIFIED in game: the addresses come from the RE notes the animation wheel already used; the refusal logs which flag
//! was set so the owner can check them.

/// (name, offset from the title base) of each flag: a non-zero byte means the title is paused or in its front end.
pub const FLAGS: [(&str, usize); 4] = [
    ("ui_frontend_active", 0x0984_8c01),
    ("user_pause", 0x0abb_e2e0),
    ("menu_pause", 0x0abb_e2e1),
    ("sys_pause", 0x0744_6278),
];

#[derive(Debug, PartialEq, Eq)]
pub enum PauseState {
    /// The named flag is set.
    Up(&'static str),
    /// Every flag was read and none is set.
    Clear,
    /// A flag could not be read and none of the others is set.
    Unread,
}

/// The state from `read(offset)` (the byte at the title base + offset, None when unreadable). A set flag wins over an
/// unreadable one.
pub fn state_with(read: impl Fn(usize) -> Option<u8>) -> PauseState {
    let mut unread = false;
    for (name, off) in FLAGS {
        match read(off) {
            Some(0) => {}
            Some(_) => return PauseState::Up(name),
            None => unread = true,
        }
    }
    if unread {
        PauseState::Unread
    } else {
        PauseState::Clear
    }
}

/// The state read from the running title (Unread before the title's base is known).
pub fn state() -> PauseState {
    let base = crate::preview_copy::base();
    if base == 0 {
        return PauseState::Unread;
    }
    state_with(|off| crate::mem::u8(base + off))
}

/// The name of the flag that says the title is paused or in its front end; None when none is set or a read failed
/// (a failed read counts as not paused, so a wrong address can never lock the menu out).
pub fn title_paused() -> Option<&'static str> {
    match state() {
        PauseState::Up(name) => Some(name),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(set: &[usize]) -> impl Fn(usize) -> Option<u8> + '_ {
        move |off| Some(u8::from(set.contains(&off)))
    }

    #[test]
    fn nothing_set_is_clear() {
        assert_eq!(state_with(bytes(&[])), PauseState::Clear);
    }

    #[test]
    fn each_flag_names_itself() {
        for (name, off) in FLAGS {
            assert_eq!(state_with(bytes(&[off])), PauseState::Up(name));
        }
    }

    #[test]
    fn the_first_set_flag_in_table_order_is_named() {
        assert_eq!(state_with(bytes(&[FLAGS[2].1, FLAGS[1].1])), PauseState::Up("user_pause"));
    }

    #[test]
    fn an_unreadable_flag_alone_is_unread_and_not_paused() {
        let r = |off: usize| (off != FLAGS[1].1).then_some(0u8);
        assert_eq!(state_with(r), PauseState::Unread);
    }

    #[test]
    fn a_set_flag_wins_over_an_unreadable_one() {
        let r = |off: usize| if off == FLAGS[0].1 { None } else { Some(u8::from(off == FLAGS[3].1)) };
        assert_eq!(state_with(r), PauseState::Up("sys_pause"));
    }

    #[test]
    fn all_unreadable_is_unread() {
        assert_eq!(state_with(|_| None), PauseState::Unread);
    }
}
