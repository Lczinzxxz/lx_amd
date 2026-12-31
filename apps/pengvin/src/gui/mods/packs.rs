//! The optional downloads the catalog has for a mod in the folder, on that mod's row.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use pengvin_gui::slint::ModelRc;
use pengvin_gui::{ModEntry, ModPack};

use super::{App, Shelf, en, post, s, view, worded};
use crate::mod_browser::packs::{OptionalPack, PackState};
use crate::mod_browser::{self, CatalogMod, ModStatus};

/// The download `at` its place in the catalog entry on the mod's row, by what the mod's data folder
/// has of it. One that would only give files the player has their own of is not offered.
fn row(at: usize, pack: &OptionalPack, state: PackState) -> Option<ModPack> {
    let action = match state {
        PackState::Missing => en("Download"),
        PackState::Installed => en("Reinstall"),
        PackState::Outdated => en("Update"),
        PackState::Replaced => return None,
    };
    Some(ModPack { at: i32::try_from(at).ok()?, name: s(&pack.name), action: s(action), size: s(pack.files.archive.format_size()) })
}

impl Shelf {
    /// The catalog's entry for the package `row`: the one it was installed from, or the one that
    /// updates PengVIn's build of it.
    fn catalog_entry(&self, row: &ModEntry) -> Option<&CatalogMod> {
        let (id, _) = row.file.split_once('/')?;
        let of_row = |(key, status): &(&String, &ModStatus)| status.managed() && mod_browser::key_id(key) == id;
        let (key, _) = self.browser.statuses.iter().find(of_row)?;
        self.browser.snapshot.as_ref()?.catalog.entry(key)
    }

    /// Puts the optional downloads on the rows that have some.
    pub(super) fn mark_packs(&mut self) {
        let found: Vec<ModelRc<ModPack>> = self
            .all
            .iter()
            .map(|entry| {
                let Some((item, root)) = self.catalog_entry(entry).zip(self.root.as_ref()) else { return ModelRc::default() };
                let packs = item.optional_assets.iter().enumerate();
                view::model(packs.filter_map(|(at, pack)| row(at, pack, pack.state(&item.id, root))).collect())
            })
            .collect();
        for (entry, packs) in self.all.iter_mut().zip(found) {
            entry.packs = packs;
        }
    }
}

impl App {
    /// Downloads the optional download `at` of the row `file` into the mod's data folder.
    pub(super) fn download_pack(&self, file: &str, at: i32) {
        if !self.app().get_free() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let found = {
            let mut shelf = self.mods.borrow_mut();
            let found = shelf.all.iter().find(|entry| entry.file == file).and_then(|entry| {
                let item = shelf.catalog_entry(entry)?.clone();
                let pack = item.optional_assets.get(usize::try_from(at).ok()?)?.clone();
                Some((item, pack, shelf.root.clone()?))
            });
            if found.is_some() {
                shelf.browser.cancel_install.store(true, Ordering::Relaxed);
                shelf.browser.cancel_install = cancel.clone();
            }
            found
        };
        let Some((item, pack, root)) = found else { return };
        let ui = self.mods_ui();
        ui.set_build_busy(true);
        ui.set_working(s(en("Downloading {mod}…")));
        ui.set_working_mod(s(&pack.name));
        ui.set_pack_file(s(file));
        ui.set_pack_at(at);
        self.app().set_message(s(""));
        self.app().set_success(s(""));
        let (name, file) = (pack.name.clone(), file.to_owned());
        let shown = name.clone();
        self.off_thread(
            false,
            move || {
                let mut progress = |detail: String, fraction: Option<f32>| {
                    let percent = fraction.map(|done| format!("{:.0}%", done * 100.0));
                    let says = percent.into_iter().chain([detail]).filter(|text| !text.is_empty()).collect::<Vec<_>>().join(", ");
                    let says = if says.is_empty() { shown.clone() } else { format!("{shown} ({says})") };
                    post(move |app| app.mods_ui().set_working_mod(s(says)));
                };
                pack.install(&item, &root, &cancel, &mut progress)
                    .map_err(|why| (mod_browser::is_cancelled(&why), format!("{why:#}")))
            },
            move |app, result| {
                let ui = app.mods_ui();
                ui.set_build_busy(false);
                ui.set_browser_cancelling(false);
                ui.set_working(s(""));
                ui.set_pack_file(s(""));
                match result {
                    Ok(()) => app.app().set_success(s(worded(&app.ui, en("Installed {mods}."), &[("mods", &name)]))),
                    Err((true, _)) => app.app().set_message(s(worded(&app.ui, en("Cancelled installing {mod}."), &[("mod", &name)]))),
                    Err((false, why)) => app.app().set_message(s(format!("{name}: {why}"))),
                }
                app.fill_mods(Some(file));
            },
        );
    }
}
