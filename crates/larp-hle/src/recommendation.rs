//! Report a starting point for a desktop without loading title files or settings.

use std::fmt;
use std::io::{self, Write};

use larp_gpu::hwinfo::{Adapter, AdapterSource, Desktop, Selection};

const GIB: u64 = 1 << 30;
const LAUNCHER_SOURCE: &str = "docs/setup-and-quickstart.md (step 4)";
const STREAM_SOURCE: &str = "crates/larp-gpu/src/pager.rs (LX default sized policy)";
const OUTPUT_SOURCE: &str = "docs/faq.md (Series X resolution) and the Windows primary display mode";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    GeForceRtx(u32),
    RadeonRx(u32),
    IntelArc(u8),
}

impl fmt::Display for Family {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GeForceRtx(series) => write!(out, "GeForce RTX {series} series"),
            Self::RadeonRx(series) => write!(out, "Radeon RX {series} series"),
            Self::IntelArc(series) => write!(out, "Intel Arc {} series", char::from(*series)),
        }
    }
}

fn family(adapter: &Adapter) -> Option<Family> {
    if adapter.device_id == 0 {
        return None;
    }
    let name = adapter.name.to_ascii_uppercase();
    let words: Vec<_> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !matches!(*w, "" | "TM" | "R"))
        .collect();
    let model = |brand, product| -> Option<u32> {
        let token = words.windows(3).find(|w| w[0] == brand && w[1] == product)?[2];
        let digits = token.strip_suffix(['M', 'S']).unwrap_or(token);
        (digits.len() == 4 && digits.bytes().all(|c| c.is_ascii_digit())).then_some(digits)?.parse().ok()
    };

    match adapter.vendor_id {
        0x10de => match model("GEFORCE", "RTX")? / 1000 {
            series @ 2..=5 => Some(Family::GeForceRtx(series * 10)),
            _ => None,
        },
        0x1002 => match model("RADEON", "RX")? / 1000 {
            series @ (6 | 7 | 9) => Some(Family::RadeonRx(series * 1000)),
            _ => None,
        },
        0x8086 => match words.windows(2).find(|w| w[0] == "ARC")?[1].as_bytes() {
            [series @ (b'A' | b'B'), a, b, c] if a.is_ascii_digit() && b.is_ascii_digit() && c.is_ascii_digit() => {
                Some(Family::IntelArc(*series))
            }
            _ => None,
        },
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Launcher {
    SeriesS,
    SeriesX,
}

impl Launcher {
    fn vram_band(self) -> [u64; 2] {
        match self {
            Self::SeriesS => [6, 12],
            Self::SeriesX => [16, 32],
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::SeriesS => "series-s.cmd",
            Self::SeriesX => "series-x.cmd",
        }
    }
}

fn launcher(family: Option<Family>, dedicated_bytes: u64) -> Option<Launcher> {
    if !matches!(family, Some(Family::GeForceRtx(_) | Family::RadeonRx(_))) {
        return None;
    }
    [Launcher::SeriesS, Launcher::SeriesX].into_iter().find(|profile| {
        let [low, high] = profile.vram_band();
        (low * GIB..=high * GIB).contains(&dedicated_bytes)
    })
}

fn series_x_output(size: Option<[u32; 2]>) -> Option<&'static str> {
    match size {
        Some([1920, 1080]) => Some("1080p"),
        Some([2560, 1440]) => Some("1440p"),
        _ => None,
    }
}

struct Plan {
    launcher: Launcher,
    request_mib: Option<u64>,
    output: Option<&'static str>,
}

/// A snapshot and its calculated recommendations, shared by the CLI and both F10 layouts.
pub struct Report {
    desktop: Desktop,
    family: Option<Family>,
    plan: Option<Plan>,
}

impl Report {
    pub fn new(desktop: Desktop) -> Self {
        let (family, plan) = match &desktop.adapter {
            Selection::Found(adapter) => {
                let family = family(adapter);
                let plan = launcher(family, adapter.dedicated_bytes).map(|launcher| Plan {
                    launcher,
                    request_mib: larp_gpu::pager::default_sized_stream_request_mib(adapter.dedicated_bytes),
                    output: if launcher == Launcher::SeriesX { series_x_output(desktop.primary_size) } else { None },
                });
                (family, plan)
            }
            _ => (None, None),
        };
        Self { desktop, family, plan }
    }

    pub fn write_cli(&self, out: &mut impl Write) -> io::Result<()> {
        let adapter = match &self.desktop.adapter {
            Selection::Found(adapter) => adapter,
            Selection::LauncherUnverified => {
                return writeln!(out, "Recommendation unavailable. DXGI could not verify LX_DXR_ADAPTER.");
            }
            Selection::Unavailable => {
                return writeln!(out, "Recommendation unavailable. DXGI yielded no verified hardware candidate.");
            }
        };
        let source = match adapter.source {
            AdapterSource::Launcher => "LX_DXR_ADAPTER match in DXGI",
            AdapterSource::DxgiHighPerformance => "DXGI high-performance candidate",
        };
        writeln!(out, "Adapter  {} (PCI {:04x}:{:04x})", adapter.name, adapter.vendor_id, adapter.device_id)?;
        writeln!(out, "Adapter source  {source}")?;
        match self.family {
            Some(family) => writeln!(out, "Family  {family} (DXGI vendor and model name)")?,
            None => writeln!(out, "Family  unclassified")?,
        }
        writeln!(out, "Dedicated VRAM  {} MiB (DXGI)", adapter.dedicated_bytes >> 20)?;
        if let Some([width, height]) = self.desktop.primary_size {
            writeln!(out, "Primary desktop mode  {width}x{height}")?;
        }

        let Some(plan) = &self.plan else {
            return writeln!(out, "Launcher recommendation unavailable for this family or dedicated VRAM.");
        };
        writeln!(out, "Launcher starting point  {} [{LAUNCHER_SOURCE}]", plan.launcher.name())?;
        match plan.request_mib {
            Some(mib) => writeln!(
                out,
                "Stream budget  default ({mib} MiB automatic request, capped by the title) [{STREAM_SOURCE}]",
            )?,
            None => writeln!(out, "Stream budget  default (the title's budget governs) [{STREAM_SOURCE}]")?,
        }
        if let Some(mode) = plan.output {
            writeln!(out, "Optional Series X output  {mode}, if playing on the primary display [{OUTPUT_SOURCE}]")?;
        }
        Ok(())
    }

    /// Format the saved facts and reasons in the current menu language.
    pub(crate) fn menu_lines(&self) -> Vec<String> {
        use larp_core::i18n::{format, text};

        let adapter = match &self.desktop.adapter {
            Selection::Found(adapter) => adapter,
            Selection::LauncherUnverified => return vec![text("look.recommend.launcher_unknown").to_owned()],
            Selection::Unavailable => return vec![text("look.recommend.no_adapter").to_owned()],
        };
        let family = self.family.map_or_else(|| text("look.recommend.family_unknown").to_owned(), |family| family.to_string());
        let source = text(match adapter.source {
            AdapterSource::Launcher => "look.recommend.dxgi_launcher",
            AdapterSource::DxgiHighPerformance => "look.recommend.dxgi_candidate",
        });
        let mut lines = vec![format("look.recommend.hardware", &[&family, &(adapter.dedicated_bytes >> 20), &source])];
        let Some(plan) = &self.plan else {
            lines.push(text("look.recommend.no_launcher").to_owned());
            return lines;
        };

        let [low, high] = plan.launcher.vram_band();
        lines.push(format("look.recommend.launcher", &[&plan.launcher.name(), &low, &high]));
        lines.push(match plan.request_mib {
            Some(mib) => format("look.recommend.stream_sized", &[&mib]),
            None => text("look.recommend.stream_title").to_owned(),
        });
        if let Some(mode) = plan.output {
            lines.push(format("look.recommend.output", &[&mode]));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop(name: &str, vendor_id: u32, gib: u64, size: Option<[u32; 2]>) -> Desktop {
        Desktop {
            adapter: Selection::Found(Adapter {
                name: name.to_owned(),
                vendor_id,
                device_id: 1,
                dedicated_bytes: gib * GIB,
                source: AdapterSource::DxgiHighPerformance,
            }),
            primary_size: size,
        }
    }

    fn output(desktop: Desktop) -> String {
        let mut bytes = Vec::new();
        Report::new(desktop).write_cli(&mut bytes).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn recommend_mock_desktops_use_the_lx_automatic_budget() {
        let rtx = output(desktop("NVIDIA GeForce RTX 2060", 0x10de, 6, Some([1920, 1080])));
        assert!(rtx.contains("GeForce RTX 20 series"));
        assert!(rtx.contains("series-s.cmd"));
        assert!(rtx.contains("2300 MiB automatic request"));
        assert!(rtx.contains(STREAM_SOURCE));

        let rx = output(desktop("AMD Radeon RX 7600", 0x1002, 8, Some([3840, 2160])));
        assert!(rx.contains("Radeon RX 7000 series"));
        assert!(rx.contains("series-s.cmd"));
        assert!(rx.contains("2400 MiB automatic request"));
        assert!(rx.contains(LAUNCHER_SOURCE));
        assert!(!rx.contains("Optional Series X output"));

        let rx = output(desktop("AMD Radeon RX 9060 XT", 0x1002, 16, Some([2560, 1440])));
        assert!(rx.contains("Radeon RX 9000 series"));
        assert!(rx.contains("series-x.cmd"));
        assert!(rx.contains("the title's budget governs"));
        assert!(rx.contains("Optional Series X output  1440p"));
        assert!(rx.contains(OUTPUT_SOURCE));
    }

    #[test]
    fn recommend_mock_desktops_do_not_guess_a_resolution_or_launcher() {
        for size in [None, Some([3440, 1440]), Some([1440, 2560])] {
            let text = output(desktop("NVIDIA GeForce RTX 5070 Ti", 0x10de, 16, size));
            assert!(text.contains("GeForce RTX 50 series"));
            assert!(text.contains("series-x.cmd"));
            assert!(!text.contains("Optional Series X output"));
        }
        for (name, vendor, gib) in [
            ("NVIDIA RTX 5000 Ada Generation", 0x10de, 16),
            ("GeForce RTX 4060", 0x1002, 8),
            ("Intel(R) Arc(TM) A770 Graphics", 0x8086, 16),
            ("AMD Radeon 780M Graphics", 0x1002, 0),
            ("AMD Radeon RX 7600", 0x1002, 0),
            ("NVIDIA GeForce RTX 4070", 0x10de, 13),
        ] {
            let text = output(desktop(name, vendor, gib, None));
            assert!(text.contains("Launcher recommendation unavailable"), "{text}");
            assert!(!text.contains("Stream budget"));
        }
    }

    #[test]
    fn recommend_mock_desktop_marks_the_unverified_launcher_without_fallback() {
        let desktop = Desktop { adapter: Selection::LauncherUnverified, primary_size: Some([2560, 1440]) };
        let text = output(desktop);
        assert_eq!(text, "Recommendation unavailable. DXGI could not verify LX_DXR_ADAPTER.\n");
    }
}
