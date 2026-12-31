use std::time::{Duration, Instant};

use pengvin_gui::locale::en;
use pengvin_gui::slint::{ComponentHandle, TimerMode};
use pengvin_gui::{App as Ui, UpdateProgress, UpdateStage};

use super::App;
use super::logs::Output;
use super::view::s;
use crate::run::failure::Failure;

impl App {
    pub(super) fn start_update(&self, restore: Option<&str>) {
        let app = self.app();
        app.set_update_progress(UpdateProgress {
            detail: s(en("Checking the signed release")),
            target: s(restore.map_or("", crate::install::short)),
            ..Default::default()
        });
        app.set_update_message(s(""));
        app.set_update_error(s(""));
        app.set_update_elapsed(s("0:00"));
        let start = Instant::now();
        let window = self.ui.as_weak();
        self.update_timer
            .start(TimerMode::Repeated, Duration::from_secs(1), move || {
                if let Some(window) = window.upgrade() {
                    let seconds = start.elapsed().as_secs();
                    window.global::<Ui>().set_update_elapsed(s(format!("{}:{:02}", seconds / 60, seconds % 60)));
                }
            });
    }
}

fn build_tasks(line: &str) -> Option<(u32, u32, &str)> {
    let (_, progress) = line.strip_prefix("Building [")?.split_once(']')?;
    let (counts, tasks) = progress.trim().split_once(':')?;
    let (done, total) = counts.split_once('/')?;
    let (done, total) = (done.parse().ok()?, total.parse().ok()?);
    (total > 0 && done <= total).then_some((done, total, tasks.trim()))
}

pub(super) fn keep_line(app: &Ui<'_>, line: &str) -> bool {
    let line = line.trim();
    let mut progress = app.get_update_progress();
    if let Some(event) = line.strip_prefix("::pengvin::") {
        let (event, value) = event.split_once(' ').unwrap_or((event, ""));
        #[cfg(windows)]
        if event == "download" {
            if let Some((done, all)) = value.split_once(' ').and_then(|(done, all)| Some((done.parse::<u64>().ok()?, all.parse::<u64>().ok()?))) {
                let mb = |bytes: u64| bytes as f64 / 1_048_576.0;
                app.set_job(s("Downloading the update"));
                app.set_job_progress(done as f32 / all.max(1) as f32);
                progress.stage = UpdateStage::Build;
                progress.count = s(format!("{:.0} of {:.0} MB", mb(done), mb(all)));
                progress.detail = s("Downloading the changed files");
                app.set_update_progress(progress);
            }
            return false;
        }
        let (stage, job, detail) = match event {
            "sync" => (
                UpdateStage::Sync,
                if cfg!(windows) { en("Checking for the update") } else { en("Syncing with Radicle") },
                en("Fetching the latest signed release"),
            ),
            "verify" => {
                progress.target = s(value);
                (
                    UpdateStage::Verify,
                    en("Verifying the release"),
                    en("Checking the signed source and local changes"),
                )
            }
            "build" => (
                UpdateStage::Build,
                en("Building WingVIn"),
                en("Preparing the local build"),
            ),
            "install" => (
                UpdateStage::Install,
                en("Installing WingVIn"),
                en("Switching to the new build"),
            ),
            "confirm" => (
                UpdateStage::Install,
                en("Checking the installation"),
                en("Matching the installed build to the signed release"),
            ),
            _ => return false,
        };
        app.set_job(s(job));
        app.set_job_progress(0.0);
        progress.stage = stage;
        progress.detail = s(detail);
        progress.detail_value = s("");
        progress.count = s("");
        app.set_update_progress(progress);
        return false;
    }
    if progress.stage != UpdateStage::Build {
        return true;
    }
    if let Some((done, total, tasks)) = build_tasks(line) {
        app.set_job_progress(done as f32 / total as f32);
        progress.count = s(en("{done} of {total} tasks"));
        progress.done = s(done.to_string());
        progress.total = s(total.to_string());
        (progress.detail, progress.detail_value) = match tasks {
            "pengvin(bin)" => (s(en("Compiling the launcher")), s("")),
            "" => (s(en("Finishing the build")), s("")),
            _ => (s(en("Compiling {crates}")), s(tasks)),
        };
        app.set_update_progress(progress);
        return false;
    }
    if let Some(task) = line
        .strip_prefix("Compiling ")
        .and_then(|rest| rest.split_whitespace().next())
    {
        progress.detail = s(en("Compiling {crates}"));
        progress.detail_value = s(task);
    } else if line.starts_with("Downloading ")
        || line.starts_with("Updating ")
        || line.starts_with("Blocking ")
    {
        // Cargo's own words, as it prints them.
        progress.detail = s(line);
        progress.detail_value = s("");
    } else {
        return !line.is_empty();
    }
    app.set_update_progress(progress);
    true
}

/// The Radicle command an error asks the player to run, as install.sh quotes it: "Start Radicle with
/// '~/.radicle/bin/rad node start'." Other quoted text, such as an address git names, is no command.
pub(super) fn advised_command(text: &str) -> &str {
    let (_, rest) = text.split_once('\'').unwrap_or_default();
    let (quoted, _) = rest.split_once('\'').unwrap_or_default();
    let mut words = quoted.split_whitespace();
    let rad = words.next().is_some_and(|program| program == "rad" || program.ends_with("/rad"));
    let more = words.next().is_some();
    if rad && more { quoted } else { "" }
}

pub(super) fn failure(app: &Ui<'_>, output: &Output, failure: &Failure) {
    let (title, detail) = match failure {
        Failure::Requirement(_) => (en("Missing update requirements"), None),
        Failure::Fetch(_) => (en("Couldn’t fetch the release"), None),
        Failure::Source(_) => (en("Couldn’t update the source"), None),
        Failure::Build(_) if app.get_update_progress().stage == UpdateStage::Build => {
            let error = output
                .lines()
                .map(|line| line.text.trim())
                .find(|line| line.starts_with("error:") || line.starts_with("error["));
            (en("Build failed"), error)
        }
        Failure::Build(_) => (en("Installation failed"), None),
        _ => (en("Update failed"), Some(failure.message())),
    };
    let detail = detail
        .or_else(|| output.lines().next_back().map(|line| line.text.trim()))
        .unwrap_or(failure.message());
    app.set_update_message(s(title));
    app.set_update_error(s(detail.strip_prefix("error: ").unwrap_or(detail)));
}
