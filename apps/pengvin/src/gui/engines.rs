//! Open launchers registered on this PC and install the ones maintained in the portable folder.

mod install;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use super::{App, en, post, s, view, worded};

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
    managed: bool,
}

impl App {
    fn engine_entries(&self) -> Vec<Entry> {
        let root = pengvin_core::paths::home();
        let mut entries: Vec<_> = install::engines(&root)
            .into_iter()
            .filter(|(_, installed)| *installed)
            .map(|(file, available)| Entry {
                file,
                available,
                managed: true,
            })
            .collect();
        let state = self.state.borrow();
        for file in state.preferences.lx_launchers() {
            if !entries.iter().any(|entry| {
                entry
                    .file
                    .as_os_str()
                    .eq_ignore_ascii_case(file.as_os_str())
            }) {
                entries.push(Entry {
                    file: file.clone(),
                    available: ready(file),
                    managed: false,
                });
            }
        }
        entries
    }

    fn fill_engines(&self) {
        let root = pengvin_core::paths::home();
        let app = self.app();
        let [(_, dxr), (_, direto)] = install::engines(&root);
        app.set_lx_dxr_installed(dxr);
        app.set_lx_direto_installed(direto);
        let entries = self
            .engine_entries()
            .into_iter()
            .map(|engine| {
                let file = &engine.file;
                let label = if legacy(file) {
                    if !engine.managed && dxr {
                        en("LX DXR (registered)")
                    } else {
                        "LX DXR"
                    }
                } else if is_lx_direto(file) {
                    if !engine.managed && direto {
                        en("LX Direto (registered)")
                    } else {
                        "LX Direto"
                    }
                } else {
                    file.file_stem()
                        .unwrap_or_default()
                        .to_str()
                        .unwrap_or("Launcher")
                };
                pengvin_gui::LxEngine {
                    label: s(label),
                    location: s(&file.to_string_lossy()),
                    available: engine.available,
                    removable: !engine.managed,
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

    fn install_engines(&self) {
        let app = self.app();
        if !app.get_free() || crate::run::session::run_locked(&pengvin_core::paths::state_home()) {
            return;
        }
        app.set_lx_engines_installing(true);
        app.set_lx_engines_error(s(""));
        app.set_lx_engines_progress(s(en("Preparing game engines…")));
        std::thread::spawn(|| {
            let result = install::install_all(&pengvin_core::paths::home(), |progress| {
                post(move |me| {
                    let detail = match progress {
                        install::Progress::Download(name, received, size) => worded(
                            &me.ui,
                            en("Downloading {engine} · {percent}%"),
                            &[
                                ("engine", name),
                                ("percent", &(received * 100 / size).to_string()),
                            ],
                        ),
                        install::Progress::Extract(name) => {
                            worded(&me.ui, en("Installing {engine}…"), &[("engine", name)])
                        }
                    };
                    me.app().set_lx_engines_progress(s(detail));
                });
            });
            post(move |me| {
                let app = me.app();
                app.set_lx_engines_installing(false);
                app.set_lx_engines_progress(s(""));
                if let Err(error) = result {
                    app.set_lx_engines_error(s(error));
                }
                me.fill_engines();
            });
        });
    }

    pub(super) fn wire_engines(self: &Rc<Self>) {
        self.fill_engines();
        let app = self.app();
        let me = self.clone();
        app.on_install_lx_engines(move || me.install_engines());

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
            let Some(engine) = me.engine_at(index).filter(|entry| !entry.managed) else {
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
                let shell = install::shell(&pengvin_core::paths::home())
                    .or_else(|| {
                        std::env::var_os("ProgramFiles")
                            .map(|root| PathBuf::from(root).join("PowerShell/7/pwsh.exe"))
                            .filter(|shell| shell.is_file())
                    })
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
