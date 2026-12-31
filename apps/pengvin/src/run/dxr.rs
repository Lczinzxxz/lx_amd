//! Runs the published LX DirectX 12 engine through the same Play action.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use pengvin_core::gpu::{AMD, Gpu, NVIDIA};
use pengvin_core::hud::Level;
use pengvin_core::paths;
use pengvin_game::frame_rate::Interval;
use pengvin_game::resolution::{Fsr4Preset, Upscaler};
use pengvin_gpu::console::Console;
use pengvin_gpu::vk::host::{MenuFacts, Rdna};
use pengvin_hle::settings::SkipBink;
use serde::Deserialize;

use super::failure::{At, Failure};
use super::{Asked, Event, Reporter, child, clock, driver, record, session};
#[cfg(feature = "launcher")]
use crate::gui::preferences::Preferences;
use crate::settings::{FrameGeneration, GameEngine, Settings};

const ENGINE_FOLDER: &str = "motores/lx-dxr";
const PLAN_SCRIPT: &str = "built-in/lx-dxr/Preparar-DXR.ps1";
const LX_VERSION: &str = include_str!("../../../../packaging/lx-amd-version.txt");

fn gpu<'a>(settings: &Settings, cards: &'a [Gpu]) -> Option<&'a Gpu> {
    if let Some(picked) = settings.driver.gpu {
        return cards.iter().find(|card| {
            card.vendor == picked.vendor && card.device_id() == Some(picked.device)
        });
    }
    cards.iter().filter(|card| driver::runnable(card)).max_by_key(|card| driver::gpu_rank(card))
}

fn supported(card: &Gpu) -> bool {
    let Some(id) = card.device_id() else { return false };
    let facts = MenuFacts::resolve(card.vendor, id, "");
    match card.vendor {
        NVIDIA => facts.tensor_cores,
        AMD => matches!(facts.rdna, Rdna::Rdna2 | Rdna::Rdna3 | Rdna::Rdna4),
        _ => false,
    }
}

fn selected<'a>(settings: &Settings, cards: &'a [Gpu]) -> Option<&'a Gpu> {
    match settings.driver.game_engine {
        GameEngine::Vulkan => None,
        GameEngine::Auto => gpu(settings, cards).filter(|card| card.vendor == NVIDIA && supported(card)),
        GameEngine::DirectX12 => gpu(settings, cards).filter(|card| supported(card)),
    }
}

pub(crate) fn requested(settings: &Settings, cards: &[Gpu]) -> bool {
    settings.driver.game_engine == GameEngine::DirectX12 || selected(settings, cards).is_some()
}

pub(crate) fn offers_dlss(settings: &Settings, cards: &[Gpu]) -> bool {
    selected(settings, cards).is_some_and(|card| card.vendor == NVIDIA)
}

fn title(settings: &Settings) -> Result<&Path, Failure> {
    settings.game.as_ref().map(|path| &**path).filter(|game| {
        game.join("game_scarlett_master.exe").is_file() && game.join("shaders.rpf").is_file()
    }).ok_or_else(|| Failure::Game("Escolha a pasta do jogo que contém game_scarlett_master.exe e shaders.rpf.".into()))
}

pub(crate) fn check(settings: &Settings, cards: &[Gpu]) -> Result<(), Failure> {
    title(settings)?;
    if selected(settings, cards).is_none() {
        return Err(Failure::Driver("LX DXR requer uma Radeon RX 6000, 7000 ou 9000 ou uma GeForce RTX compatível.".into()));
    }
    Ok(())
}

fn shell() -> PathBuf {
    let portable = paths::home().join("motores/powershell-7.6.11/pwsh.exe");
    if portable.is_file() {
        return portable;
    }
    if let Some(programs) = std::env::var_os("ProgramFiles") {
        let installed = PathBuf::from(programs).join("PowerShell/7/pwsh.exe");
        if installed.is_file() {
            return installed;
        }
    }
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
        .join("System32/WindowsPowerShell/v1.0/powershell.exe")
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Plan {
    binary: PathBuf,
    arguments: Vec<String>,
    profile: BTreeMap<String, String>,
}

fn presentation(settings: &Settings, warm: bool) -> serde_json::Value {
    #[cfg(feature = "launcher")]
    let (christmas, locale) = {
        let preferences = Preferences::load().ok();
        let language = preferences.as_ref().map_or("", Preferences::language);
        (
            preferences.as_ref().is_some_and(Preferences::christmas_splash),
            pengvin_gui::locale::chosen(language).code.replace('_', "-"),
        )
    };
    #[cfg(not(feature = "launcher"))]
    let (christmas, locale) = (false, String::from("pt-BR"));
    let splash = if warm || !settings.title.splash {
        "off"
    } else if christmas {
        "christmas"
    } else {
        "normal"
    };
    let fps = match settings.display.frame_interval {
        Interval::Ms(interval) if interval > 0.0 => {
            let requested = (1000.0 / interval).round() as u32;
            [240, 144, 120, 60, 40, 30].into_iter().find(|fps| *fps <= requested)
        }
        _ => None,
    };
    let perf = match settings.display.perf_hud {
        Level::Off => "0",
        Level::Mini | Level::Fps => "1",
        _ => "full",
    };
    let generator = match settings.display.frame_generation {
        FrameGeneration::Off => "off",
        FrameGeneration::Fsr => "fsr",
        FrameGeneration::Lite | FrameGeneration::Full => "dlss",
        FrameGeneration::Xefg => "xess",
        FrameGeneration::ApexNr => "apex",
    };
    serde_json::json!({
        "version": LX_VERSION.trim(),
        "splash": splash,
        "language": locale,
        "output": settings.display.output.map(|output| output.to_string()),
        "monitor": settings.display.monitor.as_ref().map(ToString::to_string),
        "fps": fps,
        "hdr": settings.display.hdr,
        "perf": perf,
        "texture_drop": settings.display.texture_detail.drop(),
        "skip_intro": settings.title.skip_bink != SkipBink::Off,
        "fsr3": settings.display.upscaler == Upscaler::Fsr3,
        "fsr4_lite": settings.display.fsr4_model.short() == "lite",
        "generator": generator,
    })
}

fn prepare(settings: &Settings, card: &Gpu, log: &File, warm: bool) -> Result<Plan, Failure> {
    let script = paths::home().join(PLAN_SCRIPT);
    let console = if settings.title.console == Console::SeriesX { "series-x" } else { "series-s" };
    let upscaler = match settings.display.upscaler {
        Upscaler::Dlss => "dlss",
        Upscaler::Fsr3 | Upscaler::Fsr4 => "fsr",
        Upscaler::Off => "off",
        Upscaler::Xess => "xess",
        Upscaler::Title => "auto",
    };
    let quality = match settings.display.upscaler_quality {
        Fsr4Preset::NativeAA => "native",
        Fsr4Preset::UltraQuality => "ultra quality",
        Fsr4Preset::Quality => "quality",
        Fsr4Preset::Balanced => "balanced",
        Fsr4Preset::Performance => "performance",
        Fsr4Preset::UltraPerformance => "ultra performance",
    };
    let engine = paths::home().join(ENGINE_FOLDER);
    let mut command = Command::new(shell());
    command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "RemoteSigned", "-File"])
        .arg(&script)
        .arg("-MotorRoot").arg(&engine)
        .arg("-Jogo").arg(title(settings)?)
        .arg("-Saves").arg(&*settings.paths.saves)
        .arg("-Cache").arg(&*settings.paths.cache)
        .arg("-Pci").arg(format!("{:04x}:{:04x}", card.vendor, card.device_id().unwrap_or_default()))
        .arg("-Console").arg(console)
        .arg("-Upscaler").arg(upscaler)
        .arg("-Qualidade").arg(quality)
        .env("LX_DXR_LAUNCH_OPTIONS", presentation(settings, warm).to_string());
    let menu_state = settings.title.mods.as_ref()
        .and_then(|folder| fs::read_to_string(folder.join(".pengvin/state.toml")).ok());
    if menu_state.as_deref().and_then(|text| text.parse::<toml::Value>().ok())
        .as_ref().and_then(|state| state.get("enabled")?.get("lx-menu")?.as_bool()) == Some(true)
    {
        command.arg("-Menu");
    }
    if settings.display.vsync { command.arg("-Vsync"); }
    if settings.display.fullscreen { command.arg("-TelaCheia"); }
    if settings.display.frame_generation != FrameGeneration::Off { command.arg("-GerarQuadros"); }
    if warm { command.arg("-Preparar"); }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(log.try_clone().at("DXR log")?)
        .creation_flags(0x08000000);
    let child = command.spawn().at(script.display())?;
    let _tracked = child::track(child.id() as i32);
    let output = child.wait_with_output().at("LX DXR")?;
    if !output.status.success() {
        return Err(Failure::Tool("Falha ao preparar o LX DXR. Veja o log desta partida na aba Logs.".into()));
    }
    let plan: Plan = serde_json::from_slice(&output.stdout)
        .map_err(|why| Failure::Tool(format!("Plano do LX DXR inválido: {why}")))?;
    let motor = engine.join("versoes/2.0.3.50/motores/dxr").canonicalize().at(engine.display())?;
    let binary = plan.binary.canonicalize().at(plan.binary.display())?;
    let published_name = binary.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
        let stem = if card.vendor == NVIDIA { "lx_dxr_nvidia-lx-" } else { "lx_dxr-lx-" };
        name.strip_prefix(stem)
            .and_then(|suffix| suffix.strip_suffix(".exe"))
            .is_some_and(|sum| sum.len() == 12 && sum.bytes().all(|byte| byte.is_ascii_hexdigit()))
    });
    if binary.parent() != Some(motor.as_path()) || !published_name {
        return Err(Failure::Tool("Executável do LX DXR fora da instalação.".into()));
    }
    Ok(plan)
}

pub(super) fn run_if_selected(asked: &Asked, reporter: &Reporter, warm: bool) -> Result<Option<ExitCode>, Failure> {
    let resolved = asked.resolve()?;
    let settings = &resolved.settings;
    if settings.driver.game_engine == GameEngine::Vulkan {
        return Ok(None);
    }
    let cards = driver::gpus();
    let Some(card) = selected(settings, &cards) else {
        return if settings.driver.game_engine == GameEngine::Auto { Ok(None) }
        else { check(settings, &cards).map(|()| None) };
    };
    let _lock = session::take_run_lock(&paths::state_home(), "LX AMD DirectX 12", resolved.profile.as_deref())?;
    let _watch = child::watch();
    let run = format!("{}-{}-dxr", clock::compact(clock::now()), std::process::id());
    let logs = &settings.paths.logs;
    fs::create_dir_all(&**logs).at(logs.display())?;
    let path = logs.join(format!("{run}.log"));
    let mut log = File::create(&path).at(path.display())?;
    record::link(&path, "last.log");
    reporter.event(Event::Started { run, profile: resolved.profile.clone(), log: path.clone() });
    reporter.note("LX AMD DirectX 12 · preparando o motor para a placa selecionada.");
    writeln!(log, "LX AMD {} · DirectX 12 · GPU {:04x}:{}", LX_VERSION.trim(), card.vendor, card.device)
        .at(path.display())?;
    let plan = prepare(settings, card, &log, warm)?;
    if child::stopped() {
        return Ok(Some(ExitCode::FAILURE));
    }
    reporter.note(if warm { "LX DXR · preparando os pipelines registrados." } else { "LX DXR · abrindo o jogo." });
    let mut game = Command::new(&plan.binary);
    game.current_dir(plan.binary.parent().expect("validated executable"))
        .args(&plan.arguments)
        .stdin(Stdio::null())
        .stdout(log.try_clone().at(path.display())?)
        .stderr(log.try_clone().at(path.display())?)
        .creation_flags(0x08000000);
    for (key, _) in std::env::vars_os() {
        let text = key.to_string_lossy().to_ascii_uppercase();
        if ["LARP_", "DARNER_", "VICTORY_", "JAXE_", "LX_DXR_", "LX_MENU_", "VK_"].iter().any(|prefix| text.starts_with(prefix)) {
            game.env_remove(key);
        }
    }
    game.envs(plan.profile);
    let mut game = game.spawn().at(plan.binary.display())?;
    let _tracked = child::track(game.id() as i32);
    let status = game.wait().at(plan.binary.display())?;
    if !status.success() && !child::stopped() {
        return Err(Failure::Game(format!("O LX DXR encerrou com {}. Confira o log em {}.", status, path.display())));
    }
    Ok(Some(ExitCode::SUCCESS))
}
