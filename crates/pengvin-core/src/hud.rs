/// Session preference supplied by the launcher before starting the title.
/// Library users and builds without the launcher keep the English UI.
static MENU_LANGUAGE: std::sync::OnceLock<&str> = std::sync::OnceLock::new();

pub fn set_menu_language(code: &'static str) {
    let _ = MENU_LANGUAGE.set(code);
}

pub fn menu_zh_cn() -> bool {
    MENU_LANGUAGE.get().copied() == Some("zh_CN")
}

pub fn menu_pt_br() -> bool {
    MENU_LANGUAGE.get().copied() == Some("pt_BR")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Off,
    /// One line of small figures with no panel behind them: the frame rate, the frames shown with
    /// frame generation and the frame time.
    Mini,
    Fps,
    Frame,
    Full,
    Ultra,
}

crate::choices!(rows Level {
    Level::Off => "Off",
    Level::Mini => "Mini",
    Level::Fps => "FPS",
    Level::Frame => "Frame Timing",
    Level::Full => "Full",
    Level::Ultra => "Ultra",
});

/// Where the performance HUD sits: a corner of the picture, or the middle of its top or bottom edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    #[default]
    TopLeft,
    TopMiddle,
    TopRight,
    BottomLeft,
    BottomMiddle,
    BottomRight,
}

/// Where the performance HUD sits from left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Across {
    Left,
    Middle,
    Right,
}

impl Corner {
    pub fn across(self) -> Across {
        match self {
            Corner::TopLeft | Corner::BottomLeft => Across::Left,
            Corner::TopMiddle | Corner::BottomMiddle => Across::Middle,
            Corner::TopRight | Corner::BottomRight => Across::Right,
        }
    }

    pub fn bottom(self) -> bool {
        matches!(
            self,
            Corner::BottomLeft | Corner::BottomMiddle | Corner::BottomRight
        )
    }
}

crate::choices!(rows Corner {
    Corner::TopLeft => "Top Left",
    Corner::TopMiddle => "Top Middle",
    Corner::TopRight => "Top Right",
    Corner::BottomLeft => "Bottom Left",
    Corner::BottomMiddle => "Bottom Middle",
    Corner::BottomRight => "Bottom Right",
});

#[derive(Clone)]
pub struct LayeredFrame {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypingView {
    pub word: &'static str,
    pub typed: usize,
    pub lowering: bool,
    pub waiting: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Labels {
    Keyboard,
    Xbox,
    PlayStation,
    Nintendo,
}

impl Labels {
    pub fn run_benchmark(self) -> &'static str {
        match self {
            Self::Keyboard => "F6  Run benchmark",
            Self::Xbox => "View  Run benchmark",
            Self::PlayStation => "Create  Run benchmark",
            Self::Nintendo => "Minus  Run benchmark",
        }
    }

    pub fn choose(self) -> &'static str {
        match self {
            Self::Keyboard => "Arrow keys to choose   Enter to confirm",
            Self::Xbox => "D-pad to choose   A to confirm",
            Self::PlayStation => "D-pad to choose   Cross to confirm",
            Self::Nintendo => "D-pad to choose   B to confirm",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub id: String,
    pub name: String,
    pub description: String,
    pub gamerscore: u32,
    pub icon: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToastView {
    pub content: std::sync::Arc<Toast>,
    /// Visual opacity `0.0..=1.0`.
    pub alpha: f32,
    /// Vertical slide offset factor `0.0` (in place) .. `1.0` (off-screen).
    pub slide: f32,
    /// Remaining bar fraction `1.0` -> `0.0` shrinking toward the center during hold.
    pub progress: f32,
}
