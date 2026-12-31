//! Minimal type/API stubs for Linux-only Wayland/X11/Steam helper modules on Windows.

pub mod wayland {
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Luminance {
        pub min: Option<f32>,
        pub max: Option<f32>,
        pub reference: Option<f32>,
        pub target_min: Option<f32>,
        pub target_max: Option<f32>,
        pub max_cll: Option<f32>,
        pub max_fall: Option<f32>,
        pub transfer: Option<u32>,
    }

    pub struct Display;

    impl Display {
        pub fn open() -> Result<Self, String> {
            Err("Wayland is not used on Windows".to_owned())
        }
    }

    /// Whether the compositor still answers: only Wayland's is asked.
    pub struct Question;

    impl Question {
        pub fn alive(_window: crate::window::NativeWindow) -> Option<Self> {
            None
        }

        pub fn shown(_window: crate::window::NativeWindow) -> Option<Self> {
            None
        }

        pub fn ask(&mut self) {}

        pub fn answered(&mut self, _wait: std::time::Duration) -> bool {
            true
        }
    }
}

pub mod x11 {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Pointer {
        pub x: i32,
        pub y: i32,
        pub width: i32,
        pub height: i32,
        pub buttons: [bool; 3],
        pub side: [bool; 2],
        pub same_screen: bool,
    }
}

pub mod steam_focus {}

pub mod steam_input {}

pub mod steam_overlay {
    pub const HELPER: &str = "steam-overlay-helper";

    pub fn keep_sockets_on_host() {}

    pub fn serve() -> ! {
        std::process::exit(0);
    }

    pub fn answer_recording() {}
}
