//! Runs the published LX DirectX 12 engine through the same Play action.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use pengvin_core::config::Source;
use pengvin_core::gpu::{AMD, Gpu, NVIDIA};
use pengvin_core::hud::Level;
use pengvin_core::paths;
use pengvin_game::frame_rate::Interval;
use pengvin_game::resolution::{Fsr4Preset, Upscaler};
use pengvin_gpu::console::Console;
use pengvin_gpu::settings::Card;
use pengvin_gpu::vk::{cuda::Architecture, host::{MenuFacts, Rdna}};
use pengvin_hle::settings::SkipBink;
use serde::Deserialize;

use super::failure::{At, Failure};
use super::{Asked, Event, Reporter, child, clock, driver, record, session};
#[cfg(feature = "launcher")]
use crate::gui::preferences::Preferences;
use crate::settings::{Flag, FrameGeneration, GameEngine, Resolved, Settings, SettingsLayer, Vulkan};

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
        GameEngine::DirectX12 if settings.driver.gpu.is_none() => cards.iter()
            .filter(|card| driver::runnable(card) && supported(card))
            .max_by_key(|card| driver::gpu_rank(card)),
        GameEngine::DirectX12 => gpu(settings, cards).filter(|card| supported(card)),
    }
}

pub(crate) fn requested(settings: &Settings, cards: &[Gpu]) -> bool {
    settings.driver.game_engine == GameEngine::DirectX12 || selected(settings, cards).is_some()
}

fn dlss_frame_limit(card: &Gpu) -> u8 {
    if card.vendor != NVIDIA {
        return 0;
    }
    match card.device_id().and_then(Architecture::of_device) {
        Some(Architecture::Ada) => 2,
        Some(Architecture::Blackwell) => 4,
        _ => 0,
    }
}

#[cfg(feature = "launcher")]
pub(crate) fn graphics_features(settings: &Settings, cards: &[Gpu]) -> (bool, bool, u8) {
    let card = selected(settings, cards);
    (requested(settings, cards), card.is_some_and(|gpu| gpu.vendor == NVIDIA), card.map_or(0, dlss_frame_limit))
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

fn presentation(resolved: &Resolved, card: &Gpu, warm: bool) -> serde_json::Value {
    let settings = &resolved.settings;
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
        Level::Off => "off",
        Level::Mini => "mini",
        Level::Fps => "fps",
        Level::Frame => "frame",
        Level::Full => "full",
        Level::Ultra => "ultra",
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
        "perf_corner": settings.display.perf_hud_corner,
        "perf_scale": settings.display.perf_hud_scale,
        "perf_alpha": settings.display.perf_hud_alpha,
        "perf_background": settings.display.perf_hud_background,
        "texture_drop": settings.display.texture_detail.drop(),
        "skip_intro": settings.title.skip_bink != SkipBink::Off,
        "skip_start": settings.title.skip_press_play,
        "fsr3": settings.display.upscaler == Upscaler::Fsr3,
        "fsr4_lite": settings.display.fsr4_model.short() == "lite",
        "generator": generator,
        "dlss_frames": dlss_frame_limit(card),
        "fg_frames": settings.display.frame_generation_frames.get(),
        "dlss_preset": (!matches!(resolved.origins.of("display.dlss_preset"), Source::Default))
            .then_some(settings.display.dlss_preset),
    })
}

fn prepare(resolved: &Resolved, card: &Gpu, log: &File, warm: bool) -> Result<Plan, Failure> {
    let settings = &resolved.settings;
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
        .env("LX_DXR_LAUNCH_OPTIONS", presentation(resolved, card, warm).to_string());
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

fn engine_command(plan: &Plan, log: &File) -> Result<Command, Failure> {
    let mut command = Command::new(&plan.binary);
    command.current_dir(plan.binary.parent().expect("validated executable"))
        .stdin(Stdio::null())
        .stdout(log.try_clone().at("DXR log")?)
        .stderr(log.try_clone().at("DXR log")?)
        .creation_flags(0x08000000);
    for (key, _) in std::env::vars_os() {
        let text = key.to_string_lossy().to_ascii_uppercase();
        if ["LARP_", "DARNER_", "VICTORY_", "JAXE_", "LX_DXR_", "LX_MENU_", "VK_"].iter().any(|prefix| text.starts_with(prefix)) {
            command.env_remove(key);
        }
    }
    command.envs(&plan.profile);
    Ok(command)
}

fn pipeline_note(line: &str) -> Option<String> {
    let (_, progress) = line.split_once("LX pipelines: ")?;
    let count = |name| -> Option<u64> {
        progress.split_whitespace().find_map(|field| {
            let (key, value) = field.split_once('=')?;
            (key == name).then_some(value)?.parse().ok()
        })
    };
    if progress.starts_with("offline preparation progress ") {
        let (completed, waiting) = (count("completed")?, count("waiting")?);
        return Some(format!("Preparando shaders · {completed} pipelines prontos, {waiting} na fila."));
    }
    if progress.starts_with("progress ") && count("waiting")? > 0 {
        let (made, reused) = (count("made")?, count("reused")?);
        return Some(format!("Carregando DirectX 12 · {made} pipelines prontos, {reused} do cache."));
    }
    None
}

fn run_game(plan: &Plan, log: &File, path: &Path, reporter: &Reporter) -> Result<ExitStatus, Failure> {
    let mut progress = File::open(path).ok().and_then(|mut file| {
        file.seek(SeekFrom::End(0)).ok()?;
        Some(BufReader::new(file))
    });
    let mut game = engine_command(plan, log)?.args(&plan.arguments).spawn().at(plan.binary.display())?;
    let _tracked = child::track(game.id() as i32);
    let mut held = child::HeldByWindows::default();
    let mut line = Vec::new();
    loop {
        if let Some(status) = game.try_wait().at(plan.binary.display())?.or_else(|| held.ended(&game)) {
            return Ok(status);
        }
        if let Some(reader) = &mut progress {
            for _ in 0..256 {
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) => break,
                    Ok(_) if line.last() != Some(&b'\n') => break,
                    Ok(_) => {}
                    Err(_) => { progress = None; break; }
                }
                let plain = crate::logging::without_codes(&line);
                let text = String::from_utf8_lossy(&plain);
                if text.contains("the world: the first frame") {
                    reporter.note("DirectX 12 · jogo aberto.");
                    progress = None;
                    break;
                }
                if let Some(note) = pipeline_note(&text) {
                    reporter.note(&note);
                }
                line.clear();
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Restart only for a device failure before the title presents its first frame.
fn startup_device_failure(lines: impl IntoIterator<Item = impl AsRef<str>>) -> bool {
    let mut failed = false;
    for line in lines {
        let line = line.as_ref();
        if line.contains("resolution     title presented a ") || line.contains("the world: the first frame")
            || line.contains("LX: story save loaded")
        {
            return false;
        }
        failed |= line.contains("DXGI_ERROR_DEVICE_REMOVED") || line.contains("DXGI_ERROR_DEVICE_HUNG")
            || line.contains("DXGI_ERROR_DEVICE_RESET") || line.contains("host GPU failure: host GPU device removed");
    }
    failed
}

#[test]
fn only_retries_device_failure_before_the_first_title_frame() {
    let failure = "larp: host GPU failure: host GPU device removed after 12 submissions";
    let presented = "resolution     title presented a 1280x720 primary plane";
    assert!(startup_device_failure(["DXGI_ERROR_DEVICE_HUNG"]));
    assert!(startup_device_failure([failure]));
    assert!(!startup_device_failure([presented, failure]));
    assert!(!startup_device_failure(["LX: story save loaded slot=\"SARC0002\"", failure]));
    assert!(!startup_device_failure(["pipelines: driver declined cached blob"]));
}

#[test]
fn reports_the_real_pipeline_counters_from_the_3080_log() {
    assert_eq!(pipeline_note("LX pipelines: progress made=1266 waiting=1 compiled=115 reused=1151").as_deref(),
        Some("Carregando DirectX 12 · 1266 pipelines prontos, 1151 do cache."));
    assert_eq!(pipeline_note("LX pipelines: offline preparation progress catalog_queued=true completed=1116 waiting=3916").as_deref(),
        Some("Preparando shaders · 1116 pipelines prontos, 3916 na fila."));
    assert!(pipeline_note("LX pipelines: progress made=1266 waiting=0 reused=1151").is_none());
}

fn vulkan_fallback(settings: &Settings, vendor: u32, device: u32) -> Option<Flag> {
    // Use the same card on hybrid PCs. Leave an explicitly configured Vulkan
    // manifest alone instead of reporting a fallback that cannot use the RTX.
    if settings.driver.game_engine != GameEngine::Auto || vendor != NVIDIA || settings.driver.overrides_icd() {
        return None;
    }
    let mut layer = SettingsLayer::default();
    layer.driver.game_engine = Some(GameEngine::Vulkan);
    layer.driver.gpu = Some(Some(Card { vendor, device }));
    layer.driver.vulkan = Some(Vulkan::Host);
    layer.display.frame_generation = Some(FrameGeneration::Off);
    layer.display.upscaler = Some(Upscaler::Off);
    Some(Flag::new("Compatibilidade GeForce", layer))
}

#[test]
fn automatic_fallback_keeps_the_selected_geforce() {
    let mut settings = Settings::default();
    let flag = vulkan_fallback(&settings, NVIDIA, 0x2206).expect("RTX 3080 in Automatic");
    let loaded = crate::settings::resolve(None, None, &[flag]).expect("session settings");
    assert_eq!(loaded.settings.driver.game_engine, GameEngine::Vulkan);
    assert_eq!(loaded.settings.driver.gpu, Some(Card { vendor: NVIDIA, device: 0x2206 }));
    assert_eq!(loaded.settings.driver.vulkan, Vulkan::Host);
    assert_eq!(loaded.settings.display.frame_generation, FrameGeneration::Off);
    assert!(vulkan_fallback(&settings, AMD, 0x7480).is_none());
    settings.driver.game_engine = GameEngine::DirectX12;
    assert!(vulkan_fallback(&settings, NVIDIA, 0x2206).is_none());
}

enum Outcome {
    Finished(ExitCode),
    UseVulkan(Flag),
}

/// Probe before the title is loaded, so Auto can change engines safely.
fn probe_driver(plan: &Plan, log: &File, path: &Path) -> Result<(), Failure> {
    let mut probe = engine_command(plan, log)?.arg("adapter").spawn().at(plan.binary.display())?;
    let _tracked = child::track(probe.id() as i32);
    let began = Instant::now();
    loop {
        if let Some(status) = probe.try_wait().at("Diagnóstico DirectX 12")? {
            return if status.success() { Ok(()) } else {
                Err(Failure::Driver(format!("O driver não conseguiu iniciar o DirectX 12 ({status}). Veja {}.", path.display())))
            };
        }
        if began.elapsed() >= Duration::from_secs(20) || child::stopped() {
            let _ = probe.kill();
            let _ = probe.wait();
            return Err(Failure::Driver(format!("O diagnóstico DirectX 12 foi interrompido. Veja {}.", path.display())));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Vulkan is the first choice on Radeon. If its driver setup refuses the
/// device, Auto gets one chance to use a compatible DX12 adapter instead.
pub(super) fn after_vulkan_failure(asked: &Asked, reporter: &Reporter) -> Result<Option<ExitCode>, Failure> {
    if child::stopped() {
        return Ok(None);
    }
    let mut resolved = asked.resolve()?;
    let settings = &resolved.settings;
    if settings.driver.game_engine != GameEngine::Auto {
        return Ok(None);
    }
    let cards = driver::gpus();
    let Some(card) = gpu(settings, &cards).filter(|card| card.vendor == AMD && supported(card)) else {
        return Ok(None);
    };
    resolved.settings.driver.game_engine = GameEngine::DirectX12;
    reporter.note("O driver Vulkan recusou a abertura. Tentando DirectX 12 nesta sessão.");
    match run_selected(&resolved, card, reporter, false)? {
        Outcome::Finished(code) => Ok(Some(code)),
        Outcome::UseVulkan(_) => Ok(None),
    }
}

pub(super) fn run_if_selected(asked: &mut Asked, reporter: &Reporter, warm: bool) -> Result<Option<ExitCode>, Failure> {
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
    match run_selected(&resolved, card, reporter, warm)? {
        Outcome::Finished(code) => Ok(Some(code)),
        Outcome::UseVulkan(flag) => {
            asked.flags.push(flag);
            reporter.note("DirectX 12 indisponível nesta sessão. Abrindo em Vulkan com a mesma GeForce.");
            Ok(None)
        }
    }
}

fn run_selected(resolved: &Resolved, card: &Gpu, reporter: &Reporter, warm: bool) -> Result<Outcome, Failure> {
    let settings = &resolved.settings;
    #[cfg(target_arch = "x86_64")]
    if !std::arch::is_x86_feature_detected!("avx2") {
        return Err(Failure::Requirement("Este jogo precisa de um processador com AVX2.".into()));
    }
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
    let prepared = prepare(resolved, card, &log, warm).and_then(|plan| {
        if !child::stopped() {
            probe_driver(&plan, &log, &path)?;
        }
        Ok(plan)
    });
    if child::stopped() { return Ok(Outcome::Finished(ExitCode::FAILURE)); }
    let fallback = if warm { None } else {
        card.device_id().and_then(|device| vulkan_fallback(settings, card.vendor, device))
    };
    let mut plan = match prepared {
        Ok(plan) => plan,
        Err(failure) => {
            if let Some(flag) = fallback {
                writeln!(log, "{failure}").at(path.display())?;
                return Ok(Outcome::UseVulkan(flag));
            }
            return Err(failure);
        }
    };
    reporter.note(if warm { "LX DXR · preparando os pipelines registrados." } else { "LX DXR · abrindo o jogo." });
    let startup_failed = || !warm && !child::stopped()
        && File::open(&path).is_ok_and(|file| startup_device_failure(BufReader::new(file).lines().map_while(Result::ok)));
    let mut status = run_game(&plan, &log, &path, reporter)?;
    if !status.success() && startup_failed()
        && plan.profile.get("LARP_FRAME_GENERATION").is_some_and(|mode| mode != "off")
    {
        reporter.note("O driver falhou na abertura. Tentando uma vez sem geração de quadros nesta sessão.");
        writeln!(log, "LX DXR · nova tentativa sem geração de quadros ({status}).").at(path.display())?;
        plan.profile.insert("LARP_FRAME_GENERATION".into(), "off".into());
        plan.profile.insert("LARP_XESS_FG".into(), "0".into());
        plan.profile.insert("LARP_REFLEX".into(), "off".into());
        for key in ["LARP_STREAMLINE_DIR", "LARP_FG_BACKEND", "LARP_FG_PACE_MADE"] {
            plan.profile.remove(key);
        }
        if !child::stopped() {
            status = run_game(&plan, &log, &path, reporter)?;
        }
    }
    if !status.success() && !child::stopped() {
        if startup_failed() && let Some(flag) = fallback {
            writeln!(log, "LX DXR · recuperação Vulkan da GeForce após falha do dispositivo ({status}).").at(path.display())?;
            return Ok(Outcome::UseVulkan(flag));
        }
        return Err(Failure::Game(format!("O LX DXR encerrou com {}. Confira o log em {}.", status, path.display())));
    }
    Ok(Outcome::Finished(ExitCode::SUCCESS))
}
