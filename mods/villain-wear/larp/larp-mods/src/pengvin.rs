//! LARP as a PengVIn mod: the files beside its library `LARP.so` in PengVIn's mods folder, read
//! by one set of rules for the loader, the window and the command. `LARP.ini` holds the settings;
//! the mods are in the folder it names with `mods =`, else in the `LARP` folder beside the library.
//! A missing or odd `LARP.ini` never stops anything: what is not understood is said in one
//! sentence per line and the setting keeps its default.

use std::io;
use std::path::{Path, PathBuf};

/// The library's file name in PengVIn's mods folder.
pub const LIBRARY: &str = "LARP.so";
/// The settings file beside the library; the host names it after the library.
pub const SETTINGS: &str = "LARP.ini";
/// The mods folder beside the library, when `LARP.ini` names none.
pub const FOLDER: &str = "LARP";

/// The home folder that `~` stands for in `LARP.ini`: `HOME`, when it names an absolute folder.
pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
}

/// The settings. `None` means the key was not given (or not usable), so the default applies.
#[derive(Debug, PartialEq, Eq)]
pub struct Ini {
    /// The folder of `.larp` files.
    pub mods: Option<PathBuf>,
    /// The game's folder; one written here wins over the one LARP finds.
    pub game: Option<PathBuf>,
    /// Whether notices are shown in the game.
    pub notices: bool,
}

impl Default for Ini {
    fn default() -> Self {
        Ini {
            mods: None,
            game: None,
            notices: true,
        }
    }
}

/// What reading `LARP.ini` found that the player is told of, in the log, at the top of
/// `report.txt` and in a notice: one sentence for each line not understood, or the one sentence
/// that says the file cannot be read.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Heard {
    /// The sentences, in the order of the file's lines.
    pub sentences: Vec<String>,
    /// Whether the file is there but cannot be read.
    pub unreadable: bool,
}

/// Reads the settings file `path` ([`parse`]). No file is the defaults, with nothing to say; a
/// file that cannot be read (or is not UTF-8 text) is the defaults, said in one sentence.
pub fn read(path: &Path, home: Option<&Path>) -> (Ini, Heard) {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let (ini, sentences) = parse(&text, home);
            let heard = Heard {
                sentences,
                unreadable: false,
            };
            (ini, heard)
        }
        Err(why) if why.kind() == io::ErrorKind::NotFound => (Ini::default(), Heard::default()),
        Err(why) => {
            let heard = Heard {
                sentences: vec![format!(
                    "LARP.ini could not be read ({why}); the defaults are used."
                )],
                unreadable: true,
            };
            (Ini::default(), heard)
        }
    }
}

/// Reads `key = value` lines; a key may be written in any letter case. `home` replaces a leading
/// `~/`. The second value holds one sentence for every line that was not used, ready for the log.
pub fn parse(text: &str, home: Option<&Path>) -> (Ini, Vec<String>) {
    let mut ini = Ini::default();
    let mut said = Vec::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (index, raw) in text.lines().enumerate() {
        let number = index + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            said.push(format!(
                "LARP.ini line {number}: \"{line}\" is not a setting; left out."
            ));
            continue;
        };
        let (key, value) = (key.trim(), unquote(value.trim()));
        match key.to_ascii_lowercase().as_str() {
            "mods" | "game" => {
                if value.is_empty() {
                    continue;
                }
                let wants_home = value == "~" || value.starts_with("~/");
                if wants_home && home.is_none() {
                    said.push(format!(
                        "LARP.ini line {number}: \"~\" can't be used here, because your home folder is not known; write the whole path."
                    ));
                    continue;
                }
                match full_path(value, home) {
                    Some(path) if key.eq_ignore_ascii_case("mods") => ini.mods = Some(path),
                    Some(path) => ini.game = Some(path),
                    None => said.push(format!(
                        "LARP.ini line {number}: \"{key}\" needs a full path, starting with / or ~/; left out."
                    )),
                }
            }
            "notices" => {
                if value.is_empty() {
                    continue;
                }
                match value.to_ascii_lowercase().as_str() {
                    "on" | "yes" | "true" | "1" => ini.notices = true,
                    "off" | "no" | "false" | "0" => ini.notices = false,
                    _ => said.push(format!(
                        "LARP.ini line {number}: \"notices\" is \"on\" or \"off\", not \"{value}\"; left out."
                    )),
                }
            }
            _ => said.push(format!(
                "LARP.ini line {number}: \"{key}\" is not a setting; left out."
            )),
        }
    }
    (ini, said)
}

/// Takes one matching pair of double quotes off a value.
fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value)
}

/// An absolute path, with a leading `~` or `~/` turned into `home`; `None` for anything else.
fn full_path(value: &str, home: Option<&Path>) -> Option<PathBuf> {
    if value == "~" {
        return home.map(Path::to_path_buf);
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return home.map(|h| h.join(rest));
    }
    value.starts_with('/').then(|| PathBuf::from(value))
}

/// What a folder chosen as the mods folder is, by the rule the loader uses: a folder holding the
/// file `LARP.so` is PengVIn's mods folder, whose mods are in the folder its `LARP.ini` names, or
/// else in its `LARP` folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    /// The folder to use as it is: it holds no `LARP.so`, or its `LARP.ini` names this very
    /// folder.
    AsItIs,
    /// PengVIn's mods folder; the `LARP` folder inside it, which is there, is the one to use.
    Larp(PathBuf),
    /// PengVIn's mods folder, and the `LARP` folder inside it (given) is not there yet.
    NoLarp(PathBuf),
    /// PengVIn's mods folder, whose `LARP.ini` names this other folder as the mods folder.
    Named(PathBuf),
}

/// What the folder `chosen` is ([`Chosen`]); `home` stands for `~` in its `LARP.ini`, which is
/// read as the loader reads it ([`read`]).
pub fn chosen(chosen: &Path, home: Option<&Path>) -> Chosen {
    if !chosen.join(LIBRARY).is_file() {
        return Chosen::AsItIs;
    }
    let (settings, _) = read(&chosen.join(SETTINGS), home);
    match settings.mods {
        Some(named) if same_folder(&named, chosen) => Chosen::AsItIs,
        Some(named) => Chosen::Named(named),
        None => {
            let larp = chosen.join(FOLDER);
            match larp.is_dir() {
                true => Chosen::Larp(larp),
                false => Chosen::NoLarp(larp),
            }
        }
    }
}

/// Whether `a` and `b` are one folder: the same once links are followed, or, when either cannot
/// be followed, the same absolute path.
fn same_folder(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => std::path::absolute(a).ok() == std::path::absolute(b).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_text_is_the_defaults() {
        let (ini, said) = parse("", None);
        assert_eq!((ini.mods, ini.game, ini.notices), (None, None, true));
        assert!(said.is_empty());
    }

    #[test]
    fn each_key_is_read() {
        let home = Path::new("/h");
        let (ini, said) = parse("mods = ~/m\ngame=/g a/b\n", Some(home));
        assert_eq!(ini.mods, Some(PathBuf::from("/h/m")));
        assert_eq!(ini.game, Some(PathBuf::from("/g a/b")));
        assert!(said.is_empty());
        for off in ["off", "OFF", "no", "0"] {
            assert!(!parse(&format!("notices = {off}"), None).0.notices, "{off}");
        }
        assert!(parse("notices = on", None).0.notices);
    }

    #[test]
    fn a_key_may_be_written_in_any_letter_case() {
        let (ini, said) = parse("Mods = /m\nGAME = /g\nNotices = off\n", None);
        assert_eq!(ini.mods, Some(PathBuf::from("/m")));
        assert_eq!(ini.game, Some(PathBuf::from("/g")));
        assert!(!ini.notices);
        assert!(said.is_empty());
        let (_, said) = parse("Mods = m\n", None);
        assert_eq!(
            said,
            ["LARP.ini line 1: \"Mods\" needs a full path, starting with / or ~/; left out."]
        );
    }

    #[test]
    fn a_file_is_read_whole_or_said_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("LARP.ini");
        assert_eq!(read(&path, None), (Ini::default(), Heard::default()));

        std::fs::write(&path, "mods = /m\njust words\n").unwrap();
        let (ini, heard) = read(&path, None);
        assert_eq!(ini.mods, Some(PathBuf::from("/m")));
        assert_eq!(
            heard,
            Heard {
                sentences: vec![
                    "LARP.ini line 2: \"just words\" is not a setting; left out.".into()
                ],
                unreadable: false,
            }
        );

        std::fs::write(&path, b"mods = /m\xff\n").unwrap();
        let (ini, heard) = read(&path, None);
        assert_eq!(ini, Ini::default());
        assert!(heard.unreadable);
        let [sentence] = &heard.sentences[..] else {
            panic!("{heard:?}")
        };
        assert!(
            sentence.starts_with("LARP.ini could not be read (")
                && sentence.ends_with("); the defaults are used."),
            "{sentence}"
        );
    }

    #[test]
    fn a_file_from_another_editor_reads_the_same() {
        let (ini, said) = parse("\u{feff}# c\r\n; c\r\nmods = \"/a b/c\"\r\n", None);
        assert_eq!(ini.mods, Some(PathBuf::from("/a b/c")));
        assert!(said.is_empty());
    }

    #[test]
    fn what_is_not_understood_is_said_and_left() {
        let text = "mods = rel/path\ndrive = G\njust words\nnotices = maybe\n";
        let (ini, said) = parse(text, None);
        assert_eq!((ini.mods, ini.game, ini.notices), (None, None, true));
        assert_eq!(said.len(), 4);
        assert_eq!(
            said[0],
            "LARP.ini line 1: \"mods\" needs a full path, starting with / or ~/; left out."
        );
        assert_eq!(
            said[1],
            "LARP.ini line 2: \"drive\" is not a setting; left out."
        );
        assert_eq!(
            said[2],
            "LARP.ini line 3: \"just words\" is not a setting; left out."
        );
        assert_eq!(
            said[3],
            "LARP.ini line 4: \"notices\" is \"on\" or \"off\", not \"maybe\"; left out."
        );
    }

    #[test]
    fn the_last_usable_value_counts_and_home_may_be_missing() {
        let (ini, said) = parse("mods = /a\nmods = /b\nmods = nope\n", None);
        assert_eq!(ini.mods, Some(PathBuf::from("/b")));
        assert_eq!(said.len(), 1);
        let (ini, said) = parse("mods = ~/m\ngame = ~bob/x\ngame =\n", None);
        assert_eq!((ini.mods, ini.game), (None, None));
        assert_eq!(said.len(), 2);
        assert_eq!(
            said[0],
            "LARP.ini line 1: \"~\" can't be used here, because your home folder is not known; write the whole path."
        );
        assert_eq!(
            said[1],
            "LARP.ini line 2: \"game\" needs a full path, starting with / or ~/; left out."
        );
    }

    #[test]
    fn with_no_home_a_bare_tilde_is_the_home_sentence_and_other_paths_the_full_path_one() {
        let (ini, said) = parse("mods = ~\nmods = m\ngame = ~bob/x\n", None);
        assert_eq!((ini.mods, ini.game), (None, None));
        assert_eq!(
            said,
            [
                "LARP.ini line 1: \"~\" can't be used here, because your home folder is not known; write the whole path.",
                "LARP.ini line 2: \"mods\" needs a full path, starting with / or ~/; left out.",
                "LARP.ini line 3: \"game\" needs a full path, starting with / or ~/; left out.",
            ]
        );
    }

    /// PengVIn's mods folder in `root`: `LARP.so`, with `LARP.ini` holding `ini` when given.
    fn pengvin(root: &Path, ini: Option<&str>) -> PathBuf {
        let folder = root.join("mods");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join(LIBRARY), b"").unwrap();
        if let Some(ini) = ini {
            std::fs::write(folder.join(SETTINGS), ini).unwrap();
        }
        folder
    }

    #[test]
    fn a_folder_without_the_library_is_used_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(chosen(dir.path(), None), Chosen::AsItIs);
        // A folder of that name is not the library.
        std::fs::create_dir(dir.path().join(LIBRARY)).unwrap();
        assert_eq!(chosen(dir.path(), None), Chosen::AsItIs);
    }

    #[test]
    fn pengvin_s_mods_folder_gives_its_larp_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = pengvin(dir.path(), None);
        assert_eq!(chosen(&folder, None), Chosen::NoLarp(folder.join(FOLDER)));
        std::fs::create_dir(folder.join(FOLDER)).unwrap();
        assert_eq!(chosen(&folder, None), Chosen::Larp(folder.join(FOLDER)));
    }

    #[test]
    fn larp_ini_is_read_as_the_loader_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = pengvin(dir.path(), Some(""));
        std::fs::create_dir(folder.join(FOLDER)).unwrap();
        let ini = |text: &str| std::fs::write(folder.join(SETTINGS), text).unwrap();

        ini(&format!("Mods = \"{}/\"\n", folder.display()));
        assert_eq!(chosen(&folder, None), Chosen::AsItIs, "this very folder");
        ini("mods = ~/mods\n");
        assert_eq!(chosen(&folder, Some(dir.path())), Chosen::AsItIs, "by ~");
        ini("mods = /elsewhere\n");
        assert_eq!(
            chosen(&folder, None),
            Chosen::Named(PathBuf::from("/elsewhere"))
        );
        // A line not understood keeps the default, as in the loader.
        ini("mods = elsewhere\n");
        assert_eq!(chosen(&folder, None), Chosen::Larp(folder.join(FOLDER)));
        std::fs::write(folder.join(SETTINGS), b"mods = /x\xff\n").unwrap();
        assert_eq!(chosen(&folder, None), Chosen::Larp(folder.join(FOLDER)));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_this_very_folder_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = pengvin(dir.path(), None);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        std::fs::write(
            folder.join(SETTINGS),
            format!("mods = {}\n", link.display()),
        )
        .unwrap();
        assert_eq!(chosen(&folder, None), Chosen::AsItIs);
    }
}
