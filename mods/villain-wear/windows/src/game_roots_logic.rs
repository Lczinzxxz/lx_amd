//! Where the title's files are, read from what the program that started it says. Pure, so the Linux test build runs the
//! tests (src/lib.rs includes this file under `cfg(test)`).

/// The title's program file.
const TITLE_EXE: &str = "game_scarlett_master.exe";

/// The folder of the title's program file when `arg` (one command line argument, `--name=value` too) names it.
pub fn folder_of_arg(arg: &str) -> Option<&str> {
    let path = if arg.starts_with('-') { arg.split_once('=')?.1 } else { arg }.trim_matches('"');
    let cut = path.rfind(['\\', '/'])?;
    path[cut + 1..].eq_ignore_ascii_case(TITLE_EXE).then(|| &path[..=cut])
}

/// The first `"key": "value"` of a JSON text (Modmee `iris_live.inc` `json_string`).
pub fn json_string(text: &str, key: &str) -> Option<String> {
    let after = text.split_once(&format!("\"{key}\""))?.1;
    let value = after.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            c => out.push(c),
        }
    }
    None
}

/// The path a one-line text file holds.
pub fn text_path(text: &str) -> &str {
    text.trim_start_matches('\u{feff}').trim()
}

#[cfg(test)]
mod game_roots_tests {
    use super::*;

    #[test]
    fn the_title_named_on_the_command_line_gives_its_folder() {
        assert_eq!(folder_of_arg(r"D:\Games\Title\game_scarlett_master.exe"), Some(r"D:\Games\Title\"));
        assert_eq!(folder_of_arg(r"--exe=D:/Title/Game_Scarlett_Master.EXE"), Some("D:/Title/"));
        assert_eq!(folder_of_arg("\"D:\\Title\\game_scarlett_master.exe\""), Some("D:\\Title\\"));
        for other in ["game_scarlett_master.exe", r"D:\bin\runner.exe", "--fullscreen", "--width=1920", ""] {
            assert_eq!(folder_of_arg(other), None, "{other}");
        }
    }

    #[test]
    fn the_saved_folder_is_read_from_the_config() {
        let cfg = r#"{ "paths": { "gameDir" : "D:\\Games\\Title", "dataDir": "x" } }"#;
        assert_eq!(json_string(cfg, "gameDir").as_deref(), Some(r"D:\Games\Title"));
        assert_eq!(json_string(cfg, "cacheDir"), None);
        assert_eq!(json_string(r#"{"gameDir": null}"#, "gameDir"), None);
        assert_eq!(text_path("\u{feff}D:\\Title\r\n"), "D:\\Title");
    }
}
