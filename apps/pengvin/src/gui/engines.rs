//! Launch a game engine that the player has selected on this PC.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use super::{App, en, s, view, worded};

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

impl App {
    fn fill_engines(&self) {
        let state = self.state.borrow();
        let entries = state
            .preferences
            .lx_launchers()
            .iter()
            .map(|file| pengvin_gui::LxEngine {
                label: if legacy(file) {
                    s("LX DXR")
                } else if is_lx_direto(file) {
                    s("LX Direto")
                } else {
                    s(file
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .as_ref())
                },
                location: s(&file.to_string_lossy()),
                available: ready(file),
            })
            .collect();
        self.app().set_lx_engines(view::model(entries));
    }

    fn engine_at(&self, index: i32) -> Option<PathBuf> {
        let index = usize::try_from(index).ok()?;
        self.state
            .borrow()
            .preferences
            .lx_launchers()
            .get(index)
            .cloned()
    }

    pub(super) fn wire_engines(self: &Rc<Self>) {
        self.fill_engines();
        let app = self.app();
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
            let Some(file) = me.engine_at(index) else {
                return;
            };
            let saved = me
                .state
                .borrow_mut()
                .preferences
                .set_lx_launcher(file, false);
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
            let Some(file) = me.engine_at(index).filter(|file| ready(file)) else {
                me.app()
                    .set_message(s(en("This launcher's file is missing.")));
                me.fill_engines();
                return;
            };
            let folder = file.parent().expect("an absolute executable has a parent");
            let mut command = if legacy(&file) {
                let shell = std::env::var_os("ProgramFiles")
                    .map(|root| PathBuf::from(root).join("PowerShell/7/pwsh.exe"))
                    .filter(|shell| shell.is_file())
                    .unwrap_or_else(|| PathBuf::from("pwsh.exe"));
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
