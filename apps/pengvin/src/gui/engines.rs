//! Optional launchers registered explicitly by the player.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use super::{App, en, s, view, worded};
use crate::settings::GameEngine;

fn legacy(file: &Path) -> bool {
    file.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("Abrir-lx_amd.cmd"))
}

fn is_lx_direto(file: &Path) -> bool {
    file.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("Clancy Launcher.exe"))
}

fn ready(file: &Path) -> bool {
    file.is_absolute()
        && file.is_file()
        && (file
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            || legacy(file) && file.with_file_name("launcher").join("lx_amd.ps1").is_file())
}

struct Entry {
    file: PathBuf,
    available: bool,
}

impl App {
    fn engine_entries(&self) -> Vec<Entry> {
        self.state.borrow().preferences.lx_launchers().iter()
            .map(|file| Entry { file: file.clone(), available: ready(file) })
            .collect()
    }

    fn fill_engines(&self) {
        let app = self.app();
        let entries = self
            .engine_entries()
            .into_iter()
            .map(|engine| {
                let file = &engine.file;
                let label = if legacy(file) {
                    "LX DXR"
                } else if is_lx_direto(file) {
                    "LX Direto"
                } else {
                    file.file_stem()
                        .unwrap_or_default()
                        .to_str()
                        .unwrap_or("Launcher")
                };
                let help = if legacy(file) || is_lx_direto(file) {
                    s(en("DirectX 12 · Radeon and GeForce RTX with DLSS on RTX"))
                } else {
                    s(&file.to_string_lossy())
                };
                pengvin_gui::LxEngine {
                    label: s(label),
                    help,
                    available: engine.available,
                }
            })
            .collect();
        app.set_lx_engines(view::model(entries));
    }

    fn engine_at(&self, index: i32) -> Option<Entry> {
        self.engine_entries()
            .into_iter()
            .nth(usize::try_from(index).ok()?)
    }

    pub(super) fn wire_engines(self: &Rc<Self>) {
        self.fill_engines();
        let app = self.app();
        let me = self.clone();
        app.on_select_lx_engine_mode(move |index| {
            if !me.app().get_free() {
                return;
            }
            let engine = match index {
                0 => GameEngine::Auto,
                1 => GameEngine::Vulkan,
                2 => GameEngine::DirectX12,
                _ => return,
            };
            if let Ok(value) = toml::Value::try_from(engine) {
                me.write("driver.game_engine", Some(&value));
            }
        });
        let me = self.clone();
        app.on_add_lx_engine(move || {
            let title = worded(&me.ui, en("Choose an installed launcher"), &[]);
            let Some(file) = pengvin_gui::pick_file(&title) else {
                return;
            };
            if !ready(&file)
                || std::env::current_exe()
                    .is_ok_and(|current| current.as_os_str().eq_ignore_ascii_case(file.as_os_str()))
            {
                me.app()
                    .set_message(s(en("Choose an executable or the LX DXR launcher.")));
                return;
            }
            let saved = me
                .state
                .borrow_mut()
                .preferences
                .set_lx_launcher(file, true);
            me.preference_saved(saved);
            me.fill_engines();
        });
        let me = self.clone();
        app.on_remove_lx_engine(move |index| {
            let Some(engine) = me.engine_at(index) else {
                return;
            };
            let saved = me
                .state
                .borrow_mut()
                .preferences
                .set_lx_launcher(engine.file, false);
            me.preference_saved(saved);
            me.fill_engines();
        });
        let me = self.clone();
        app.on_open_lx_engine(move |index| {
            if !me.app().get_free()
                || crate::run::session::run_locked(&pengvin_core::paths::state_home())
            {
                me.app()
                    .set_message(s(en("Close the game before opening another engine.")));
                return;
            }
            let Some(engine) = me
                .engine_at(index)
                .filter(|entry| entry.available && ready(&entry.file))
            else {
                me.app()
                    .set_message(s(en("This launcher's file is missing.")));
                me.fill_engines();
                return;
            };
            let file = engine.file;
            let folder = file.parent().expect("an absolute executable has a parent");
            let mut command = if legacy(&file) {
                let portable = pengvin_core::paths::home().join("motores/powershell-7.6.11/pwsh.exe");
                let shell = portable.is_file().then_some(portable)
                    .or_else(|| {
                        std::env::var_os("ProgramFiles")
                            .map(|root| PathBuf::from(root).join("PowerShell/7/pwsh.exe"))
                            .filter(|shell| shell.is_file())
                    })
                    .unwrap_or_else(|| PathBuf::from("powershell.exe"));
                let mut command = Command::new(shell);
                command
                    .args([
                        "-NoLogo",
                        "-NoProfile",
                        "-STA",
                        "-WindowStyle",
                        "Hidden",
                        "-File",
                    ])
                    .arg(folder.join("launcher/lx_amd.ps1"));
                command
            } else {
                Command::new(&file)
            };
            if let Err(error) = command.current_dir(folder).spawn() {
                me.app().set_message(s(&error.to_string()));
            }
        });
    }
}
