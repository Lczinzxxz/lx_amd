//! `LARP_OPTION_SCRIPT=<file>`: options of the menu over the game (F10) changed at set times
//! of a run, as a player would change them there, for runs nobody plays (test harnesses). One
//! change a line, `<seconds from the start> <key> <value>`, the value one of the option's
//! choices as `settings.ini` writes them or `default`; `#` starts a comment.

use std::time::{Duration, Instant};

/// One change of the script.
#[derive(Debug, PartialEq)]
struct Step {
    at: Duration,
    key: String,
    value: String,
}

fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut words = line.splitn(3, char::is_whitespace);
        let (Some(at), Some(key), Some(value)) = (words.next(), words.next(), words.next()) else {
            return Err(format!("line {}: not `<seconds> <key> <value>`", n + 1));
        };
        let at: f64 = at.trim_end_matches('s').parse().map_err(|_| format!("line {}: `{at}` is no number of seconds", n + 1))?;
        steps.push(Step { at: Duration::from_secs_f64(at.max(0.0)), key: key.to_owned(), value: value.trim().to_owned() });
    }
    steps.sort_by_key(|s| s.at);
    Ok(steps)
}

/// Starts the script's thread, if the variable names one: its times count from here.
pub(super) fn start() {
    let Some(path) = std::env::var_os("LARP_OPTION_SCRIPT") else { return };
    let steps = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
        Ok(steps) => steps,
        Err(e) => {
            println!("settings       option script {}: not used ({e})", path.to_string_lossy());
            return;
        }
    };
    println!("settings       option script {}: {} changes", path.to_string_lossy(), steps.len());
    let began = Instant::now();
    let _ = std::thread::Builder::new().name("larp-option-script".into()).spawn(move || {
        for step in steps {
            std::thread::sleep(step.at.saturating_sub(began.elapsed()));
            let mut state = super::state();
            let Some(s) = state.as_mut() else { return };
            let Some(o) = s.opts.iter().position(|o| o.def.key == step.key) else {
                println!("settings       option script: no option `{}`", step.key);
                continue;
            };
            let to = if step.value.eq_ignore_ascii_case("default") {
                None
            } else if let Some(i) = s.opts[o].def.choices.iter().position(|c| c.text.eq_ignore_ascii_case(&step.value)) {
                Some(i)
            } else {
                println!("settings       option script: `{}` is no choice of `{}`", step.value, step.key);
                continue;
            };
            super::menu::change(s, o, to);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_is_read_in_time_order_with_its_comments_left_out() {
        let steps = parse("# modes\n150 upscaler_mode native\n120s upscaler_mode quality # first\n\n").unwrap();
        assert_eq!(steps.iter().map(|s| (s.at.as_secs(), s.value.as_str())).collect::<Vec<_>>(), [(120, "quality"), (150, "native")]);
        assert_eq!(steps[0].key, "upscaler_mode");
        assert!(parse("soon upscaler_mode native").is_err());
        assert!(parse("120 upscaler_mode").is_err());
        assert_eq!(parse("5 upscaler_mode ultra quality").unwrap()[0].value, "ultra quality");
    }
}
