//! One file to send when something is wrong: what the PC is, the settings and the last starts' logs, in a ZIP on the
//! desktop. Nothing is sent, and the player's Windows name is taken out of every line.

use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::{Compression, Crc, write::DeflateEncoder};

use super::{App, logs, reports, s};
use pengvin_gui::locale::en;

/// Starts whose files go in.
const STARTS: usize = 5;
/// Of a longer log only this much of its start and its end.
const HEAD: usize = 2 << 20;
const TAIL: usize = 8 << 20;

/// What names the player in a text: their folder, in every way a path is written.
struct Names(Vec<String>);

impl Names {
    fn of(home: &str) -> Self {
        let mut ways = vec![home.replace('\\', "\\\\"), home.to_owned(), home.replace('\\', "/")];
        ways.retain(|way| way.len() > 3);
        ways.dedup();
        Self(ways)
    }

    fn out_of(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for line in text.split_inclusive('\n') {
            let mut line = line.to_owned();
            for way in &self.0 {
                // Windows does not mind the case of a path, so a log may have either.
                let (lower, way) = (line.to_ascii_lowercase(), way.to_ascii_lowercase());
                if let Some(first) = lower.find(&way) {
                    let mut clean = line[..first].to_owned();
                    let mut from = first;
                    while let Some(at) = lower[from..].find(&way) {
                        clean += &line[from..from + at];
                        clean.push('~');
                        from += at + way.len();
                    }
                    clean += &line[from..];
                    line = clean;
                }
            }
            out += &reports::scrub(&line, "");
        }
        out
    }
}

#[derive(Default)]
struct Zip {
    bytes: Vec<u8>,
    listed: Vec<u8>,
    count: u16,
}

impl Zip {
    fn add(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        const MADE_BY: u16 = 20;
        const UTF8: u16 = 1 << 11;
        const DEFLATED: u16 = 8;
        const FIRST_OF_1980: u16 = (1 << 5) | 1;
        let mut packed = DeflateEncoder::new(Vec::new(), Compression::default());
        packed.write_all(data)?;
        let packed = packed.finish()?;
        let mut crc = Crc::new();
        crc.update(data);
        let mut facts = Vec::new();
        for short in [MADE_BY, UTF8, DEFLATED, 0, FIRST_OF_1980] {
            facts.extend(short.to_le_bytes());
        }
        for long in [crc.sum(), packed.len() as u32, data.len() as u32] {
            facts.extend(long.to_le_bytes());
        }
        facts.extend((name.len() as u16).to_le_bytes());
        facts.extend(0u16.to_le_bytes());
        let at = self.bytes.len() as u32;
        self.bytes.extend(b"PK\x03\x04");
        self.bytes.extend(&facts);
        self.bytes.extend(name.as_bytes());
        self.bytes.extend(&packed);
        self.listed.extend(b"PK\x01\x02");
        self.listed.extend(MADE_BY.to_le_bytes());
        self.listed.extend(&facts);
        // No comment, the first disk, no attributes.
        self.listed.extend([0; 10]);
        self.listed.extend(at.to_le_bytes());
        self.listed.extend(name.as_bytes());
        self.count += 1;
        Ok(())
    }

    fn finish(mut self) -> Vec<u8> {
        let at = self.bytes.len() as u32;
        self.bytes.extend(&self.listed);
        self.bytes.extend(b"PK\x05\x06\0\0\0\0");
        self.bytes.extend(self.count.to_le_bytes());
        self.bytes.extend(self.count.to_le_bytes());
        self.bytes.extend((self.listed.len() as u32).to_le_bytes());
        self.bytes.extend(at.to_le_bytes());
        self.bytes.extend(0u16.to_le_bytes());
        self.bytes
    }
}

fn text_of(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    if bytes.len() <= HEAD + TAIL {
        return Ok(String::from_utf8_lossy(&bytes).into_owned());
    }
    let (head, tail) = (&bytes[..HEAD], &bytes[bytes.len() - TAIL..]);
    Ok(format!(
        "{}\n\n[{} MB left out here]\n\n{}",
        String::from_utf8_lossy(head),
        (bytes.len() - HEAD - TAIL) >> 20,
        String::from_utf8_lossy(tail)
    ))
}

/// The logs of the last starts with the records beside them, newest first.
fn chosen(files: &[logs::File]) -> Vec<&Path> {
    let starts: Vec<_> = files.iter().filter(|file| file.path.extension().is_some_and(|kind| kind == "log")).take(STARTS).collect();
    files
        .iter()
        .map(|file| file.path.as_path())
        .filter(|path| starts.iter().any(|start| start.path.file_stem() == path.file_stem()))
        .collect()
}

struct Asked {
    logs: PathBuf,
    config: PathBuf,
    capture: Option<PathBuf>,
    about: String,
    to: PathBuf,
}

fn save(asked: &Asked, home: &str) -> std::io::Result<()> {
    let names = Names::of(home);
    let mut zip = Zip::default();
    zip.add("about.txt", names.out_of(&asked.about).as_bytes())?;
    if let Ok(settings) = text_of(&asked.config) {
        zip.add("config.toml", names.out_of(&settings).as_bytes())?;
    }
    for path in chosen(&logs::list(&asked.logs)) {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
        // A log the title still writes to, or one just removed: the others still go in.
        if let Ok(text) = text_of(path) {
            zip.add(&format!("logs/{name}"), names.out_of(&text).as_bytes())?;
        }
    }
    if let Some(capture) = &asked.capture
        && let Ok(bytes) = std::fs::read(capture)
    {
        zip.add("performance.pvlight", &bytes)?;
    }
    std::fs::write(&asked.to, zip.finish())
}

impl App {
    /// "Save report" on the Diagnostics page.
    pub(super) fn save_report(&self) {
        let app = self.app();
        let asked = {
            let state = self.state.borrow();
            let Some(loaded) = state.snapshot.as_ref().and_then(|snapshot| snapshot.loaded.as_ref().ok()) else { return };
            let settings = &loaded.resolved.settings;
            let mut about = format!("WingVIn {} ({})\n", pengvin_core::WINGVIN_VERSION.trim(), crate::revision::SHORT);
            #[cfg(windows)]
            {
                for line in crate::run::pc_windows::summary(settings, &crate::run::driver::gpus()) {
                    about += &format!("{line}\n");
                }
                for (title, _) in &loaded.warnings {
                    about += &format!("warning        {title}\n");
                }
            }
            match &loaded.plan {
                Ok(notes) => notes.iter().for_each(|note| about += &format!("note           {}\n", note.message())),
                Err(problems) => problems.iter().for_each(|problem| about += &format!("problem        {}\n", problem.message())),
            }
            let (year, month, day) = super::local_date();
            let folder = desktop();
            let to = (1..100)
                .map(|n| if n == 1 { String::new() } else { format!("-{n}") })
                .map(|more| folder.join(format!("WingVIn-report-{year}-{month:02}-{day:02}{more}.zip")))
                .find(|path| !path.exists());
            let Some(to) = to else { return };
            Asked {
                logs: settings.paths.logs.to_path_buf(),
                config: loaded.resolved.file.clone(),
                capture: crate::light::list().into_iter().next(),
                about,
                to,
            }
        };
        app.set_report_saving(true);
        app.set_log_status(s(""));
        std::thread::spawn(move || {
            let done = save(&asked, &pengvin_core::paths::home().to_string_lossy());
            super::post(move |me| {
                let app = me.app();
                app.set_report_saving(false);
                match done {
                    Ok(()) => {
                        app.set_log_status(s(en("Report saved. Send the selected file.")));
                        show(&asked.to);
                    }
                    Err(error) => app.set_log_status(s(super::worded(&me.ui, en("Couldn’t save report: {error}"), &[("error", &error.to_string())]))),
                }
            });
        });
    }
}

#[cfg(windows)]
use super::platform_windows::{desktop, show};

#[cfg(not(windows))]
fn desktop() -> PathBuf {
    let home = pengvin_core::paths::home();
    Some(home.join("Desktop")).filter(|desktop| desktop.is_dir()).unwrap_or(home)
}

#[cfg(not(windows))]
fn show(file: &Path) {
    if let Some(folder) = file.parent() {
        super::open(&folder.to_string_lossy());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_players_name_is_in_no_line() {
        let names = Names::of(r"C:\Users\Jo Ann");
        let text = "at C:\\Users\\Jo Ann\\Desktop\\a\n\"c:\\\\users\\\\jo ann\\\\b\" C:/Users/Jo Ann/c ü C:\\Users\\Jo Ann\nplain";
        assert_eq!(names.out_of(text), "at ~\\Desktop\\a\n\"~\\\\b\" ~/c ü ~\nplain");
    }

    #[test]
    fn a_report_holds_what_went_in() {
        let folder = tempfile::tempdir().unwrap();
        let logs = folder.path().join("logs");
        std::fs::create_dir(&logs).unwrap();
        for n in 0..7 {
            std::fs::write(logs.join(format!("run{n}.log")), "x".repeat(1000)).unwrap();
            std::fs::write(logs.join(format!("run{n}.json")), "{}").unwrap();
        }
        let config = folder.path().join("config.toml");
        std::fs::write(&config, "a = 1").unwrap();
        let to = folder.path().join("report.zip");
        save(&Asked { logs, config, capture: None, about: "WingVIn".into(), to: to.clone() }, "").unwrap();
        let bytes = std::fs::read(&to).unwrap();
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let count = u16::from_le_bytes([bytes[bytes.len() - 12], bytes[bytes.len() - 11]]);
        assert_eq!(usize::from(count), 2 + 2 * STARTS);
    }
}
