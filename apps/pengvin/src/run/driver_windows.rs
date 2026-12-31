//! Windows: PengVIn's own driver (`deps/mesa-inst`) for AMD cards, the card's own Windows driver for
//! others. It stands on AMD's kernel part, so another card or another AMD release may refuse it: it is tried in a process
//! of its own until that pair has been seen to run, and the title does not start without it.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pengvin_core::gpu::{AMD, Gpu, NVIDIA, gpus};
use pengvin_gpu::settings::Card;
use pengvin_gpu::vk::host::{MenuFacts, Rdna};
use serde::{Deserialize, Serialize};

use super::driver::Driver;
use crate::settings::{GameEngine, Settings, Vulkan};

#[derive(Serialize, Deserialize)]
struct Tried {
    /// The driver's file, the cards and AMD's release it was tried with.
    with: String,
    /// Why it cannot be used, `None` if it runs.
    refused: Option<String>,
    /// Which of several entries of the same card runs (`pengvin_core::gpu::entry`).
    #[serde(default)]
    entry: usize,
}

fn record(settings: &Settings) -> PathBuf {
    settings.paths.cache.join("driver-check.json")
}

fn with(icd: &Path, cards: &[Gpu]) -> Option<String> {
    // By content: an update that brings the same driver unpacks it with another date.
    let mut library = blake3::Hasher::new();
    library.update_reader(std::fs::File::open(super::driver::library_of(icd)?).ok()?).ok()?;
    let library = library.finalize().to_hex();
    let cards: Vec<_> = cards.iter().map(|gpu| format!("{:04x}:{}:{}", gpu.vendor, gpu.device, gpu.revision)).collect();
    let release = pengvin_core::gpu::driver_release().unwrap_or_default();
    Some(format!("{library} {} {release:x}", cards.join(",")))
}

/// The entry of the card the last check saw running.
pub(super) fn entry(settings: &Settings) -> usize {
    let kept = std::fs::read_to_string(record(settings)).ok();
    kept.and_then(|text| serde_json::from_str::<Tried>(&text).ok()).map_or(0, |tried| tried.entry)
}

/// How often Windows lists the card the title would run on.
fn entries(settings: &Settings, cards: &[Gpu]) -> usize {
    let maker = maker(settings, cards);
    let same = |card: &Gpu| cards.iter().filter(|other| (other.vendor, &other.device) == (card.vendor, &card.device)).count();
    cards.iter().filter(|card| Some(card.vendor) == maker).map(same).max().unwrap_or(1)
}

fn tried(settings: &Settings, cards: &[Gpu]) -> Option<Tried> {
    let now = with(&settings.paths.radv_icd(), cards)?;
    let text = std::fs::read_to_string(record(settings)).ok()?;
    serde_json::from_str::<Tried>(&text).ok().filter(|tried| tried.with == now)
}

/// The maker of the card the title would run on.
fn maker(settings: &Settings, cards: &[Gpu]) -> Option<u32> {
    match settings.driver.gpu {
        Some(card) => Some(card.vendor),
        None if preview_allowed(settings) && cards.iter().any(|card| rtx_device(card).is_some()) => Some(NVIDIA),
        None if cards.iter().any(supported_amd) => Some(AMD),
        None => cards.iter().max_by_key(|gpu| gpu.memory).map(|gpu| gpu.vendor),
    }
}

fn supported_amd(card: &Gpu) -> bool {
    card.vendor == AMD && card.device_id().is_some_and(|id| {
        matches!(MenuFacts::resolve(AMD, id, "").rdna, Rdna::Rdna2 | Rdna::Rdna3 | Rdna::Rdna4)
    })
}

fn rtx_device(card: &Gpu) -> Option<u32> {
    card.device_id().filter(|&id| card.vendor == NVIDIA && MenuFacts::resolve(NVIDIA, id, "").tensor_cores)
}

fn amd(settings: &Settings, cards: &[Gpu]) -> bool {
    maker(settings, cards) == Some(AMD)
}

/// Native NVIDIA Vulkan uses the Windows driver and requires an explicit opt-in.
fn preview_allowed(settings: &Settings) -> bool {
    (settings.driver.nvidia_vulkan_preview || settings.driver.game_engine == GameEngine::Vulkan)
        && !settings.driver.overrides_icd()
        && matches!(settings.driver.vulkan, Vulkan::Auto | Vulkan::Host)
}

fn unsupported(maker: Option<u32>, cards: &[Gpu]) -> Option<&'static str> {
    (maker == Some(NVIDIA)).then(|| if !cards.iter().any(|card| rtx_device(card).is_some()) {
        pengvin_gui::locale::en("The NVIDIA Vulkan preview requires a GeForce RTX.")
    } else {
        pengvin_gui::locale::en("For GeForce RTX, enable the NVIDIA Vulkan preview under Hardware and use Automatic or the Windows driver.")
    })
}

pub(super) fn refusal(settings: &Settings, cards: &[Gpu]) -> Option<&'static str> {
    if preview_card(settings, cards).is_some() { return None; }
    unsupported(maker(settings, cards), cards)
}

pub(crate) fn preview_card(settings: &Settings, cards: &[Gpu]) -> Option<Card> {
    if !preview_allowed(settings) || maker(settings, cards) != Some(NVIDIA) {
        return None;
    }
    let selected = settings.driver.gpu;
    cards.iter().filter_map(|card| rtx_device(card).map(|device| (card, device)))
        .filter(|(_, device)| selected.is_none_or(|card| card.device == *device))
        .max_by_key(|(card, _)| (card.memory, card.boot))
        .map(|(_, device)| Card { vendor: NVIDIA, device })
}

/// `Ok`: PengVIn's driver; `Err`: why it is the card's own. An AMD card never gets AMD's own: the title is slow and broken
/// on it, so without ours it does not start (`Driver::problem`, `make_sure`).
pub(super) fn ours(settings: &Settings, cards: &[Gpu]) -> Result<(), String> {
    if amd(settings, cards) { Ok(()) } else { Err("the card's own Windows driver".to_owned()) }
}

/// Before a launch: tries the driver if this pair has not been seen to run yet. `Err` is what the player is told.
pub(crate) fn make_sure(settings: &Settings) -> Result<(), String> {
    let cards = gpus();
    if let Some(card) = preview_card(settings, &cards) {
        let driver = Driver::preferred(settings, &cards);
        return attempt(settings, 0, &driver, Some(card)).map_err(|why| {
            let log = settings.paths.logs.join("driver-check-nvidia.txt");
            let _ = std::fs::create_dir_all(&settings.paths.logs);
            let _ = std::fs::write(log, &why);
            tracing::error!(%why, "the NVIDIA Vulkan device check did not pass");
            pengvin_gui::locale::en("The NVIDIA Vulkan check failed. See driver-check-nvidia.txt in Logs.").to_owned()
        });
    }
    if let Some(why) = refusal(settings, &cards) {
        tracing::error!("the chosen card is an NVIDIA one: the title is not started");
        return Err(why.to_owned());
    }
    // Asked for by name it is used without a try.
    if !amd(settings, &cards) || matches!(settings.driver.vulkan, Vulkan::Radv | Vulkan::Manifest { .. })
        || !settings.paths.radv_icd().is_file() || tried(settings, &cards).is_some_and(|tried| tried.refused.is_none())
    {
        return Ok(());
    }
    let Some(with) = with(&settings.paths.radv_icd(), &cards) else { return Ok(()) };
    let start = Instant::now();
    let entries = entries(settings, &cards);
    let driver = Driver::radv(settings);
    let found = first_that_runs(entries, |entry| attempt(settings, entry, &driver, None), || std::thread::sleep(AGAIN));
    if let Err(why) = &found {
        tracing::error!(%why, "PengVIn's driver does not run here: the title is not started");
        // No session has begun, so there is no log yet: this one is what a report needs.
        let file = settings.paths.logs.join("driver-check.txt");
        let _ = std::fs::create_dir_all(&settings.paths.logs);
        let release = pengvin_core::gpu::driver_release().map_or_else(String::new, |release| format!("driver {release:x}"));
        let _ = std::fs::write(&file, format!("{}\n{release}\n{with}\n{why}\n", super::pc_windows::windows()));
        return Err(pengvin_gpu::vk::own_driver::not_started().to_owned());
    }
    let entry = found.unwrap_or(0);
    tracing::info!(ms = start.elapsed().as_millis() as u64, entry, entries, "PengVIn's driver runs on this card");
    let text = serde_json::to_string(&Tried { with, refused: None, entry }).expect("plain strings");
    let file = record(settings);
    if let Err(why) = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&file, text)) {
        tracing::warn!(%why, "could not keep the result of the driver check");
    }
    Ok(())
}

const AGAIN: Duration = Duration::from_secs(4);

/// Windows may list the card more than once, and answers "device lost" for an entry that cannot be used now: each is tried, and all
/// of them once more after a moment.
fn first_that_runs(entries: usize, attempt: impl Fn(usize) -> Result<(), String>, wait: impl Fn()) -> Result<usize, String> {
    let mut said: Vec<String> = Vec::new();
    for round in 0..2 {
        for entry in 0..entries {
            match attempt(entry) {
                Ok(()) => return Ok(entry),
                Err(why) if said.contains(&why) => {}
                Err(why) => said.push(why),
            }
        }
        // Another refusal is for good.
        if round == 0 && !said.iter().any(|why| why.contains("VkResult(-4)")) {
            break;
        }
        if round == 0 {
            wait();
        }
    }
    Err(said.join("\n"))
}

fn attempt(settings: &Settings, entry: usize, driver: &Driver, card: Option<Card>) -> Result<(), String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const LONGEST: Duration = Duration::from_secs(60);
    let failed = |error: std::io::Error| error.to_string();
    let said = tempfile::NamedTempFile::new().map_err(failed)?;
    let mut command = Command::new(std::env::current_exe().map_err(failed)?);
    command.args(["win-check", "--card"]);
    if let Some(card) = card {
        command.arg("--gpu").arg(String::from(card));
    }
    let mut child = command
        .envs(driver.env(settings))
        .env(pengvin_core::gpu::ENTRY, entry.to_string())
        .env("PENGVIN_TEST_BACKGROUND", "1")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(said.reopen().map_err(failed)?)
        .spawn()
        .map_err(failed)?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(failed)? {
            break status;
        }
        if start.elapsed() > LONGEST {
            let _ = child.kill();
            return Err("no answer in a minute".to_owned());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if status.success() {
        return Ok(());
    }
    let said = std::fs::read(said.path()).unwrap_or_default();
    let said = String::from_utf8_lossy(&said);
    let last = said.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("nothing said").trim();
    // The driver tells what Windows refused before the last line, which only says that it did not start.
    let driver: Vec<_> = said.lines().map(str::trim).filter(|line| line.contains("radv") && *line != last).collect();
    let driver = driver[driver.len().saturating_sub(12)..].join("; ");
    Err(if driver.is_empty() { format!("{last} {status}") } else { format!("{last} {status} ({driver})") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_vulkan_uses_a_compatible_radeon_on_a_hybrid_pc() {
        let card = |vendor, device: &str, memory| Gpu {
            sysfs: PathBuf::new(), vendor, device: device.to_owned(),
            revision: String::new(), boot: false, memory,
        };
        let auto = Settings::default();
        let both = [card(AMD, "73bf", 8 << 30), card(NVIDIA, "2786", 12 << 30)];
        assert_eq!(maker(&auto, &both), Some(AMD));
        assert!(refusal(&auto, &both).is_none());
        assert!(refusal(&auto, &both[1..]).is_some_and(|why| why.contains("Hardware")));
        assert!(unsupported(Some(NVIDIA), &[card(NVIDIA, "1b80", 8 << 30)])
            .is_some_and(|why| why.contains("requires a GeForce RTX")));
        assert_eq!(unsupported(None, &[]), None);

        let mut preview = Settings::default();
        preview.driver.nvidia_vulkan_preview = true;
        assert_eq!(preview_card(&preview, &both), Some(Card { vendor: NVIDIA, device: 0x2786 }));
        assert_eq!(preview_card(&preview, &both[1..]), Some(Card { vendor: NVIDIA, device: 0x2786 }));
        preview.driver.gpu = Some(Card { vendor: NVIDIA, device: 0x2786 });
        assert!(refusal(&preview, &both).is_none());
        preview.driver.gpu = Some(Card { vendor: AMD, device: 0x73bf });
        assert_eq!(maker(&preview, &both), Some(AMD));
        assert!(preview_card(&preview, &both).is_none());
    }

    #[test]
    fn a_card_listed_twice_runs_by_the_entry_that_starts() {
        let lost = || Err("vkCreateDevice failed with VkResult(-4)".to_owned());
        let waits = std::cell::Cell::new(0);
        let wait = || waits.set(waits.get() + 1);
        assert_eq!(first_that_runs(2, |entry| if entry == 0 { lost() } else { Ok(()) }, wait), Ok(1));
        assert_eq!(waits.get(), 0);
        assert_eq!(first_that_runs(1, |_| if waits.get() == 0 { lost() } else { Ok(()) }, wait), Ok(0));
        assert!(first_that_runs(2, |_| lost(), wait).is_err_and(|why| why.lines().count() == 1));
        assert_eq!(waits.get(), 2);
        assert!(first_that_runs(1, |_| Err("no answer in a minute".to_owned()), wait).is_err());
        assert_eq!(waits.get(), 2);
    }
}
