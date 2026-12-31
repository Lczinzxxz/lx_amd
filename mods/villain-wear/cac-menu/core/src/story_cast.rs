//! The story cast (owner 12-12): characters a lead is dressed as the Protagonist Swap way (the lead keeps its own model
//! and rig and wears the character's look). Only models NOT in this table use the real model change.
//! Table: `villain-wear-story-cast.tsv` (tools/gen_story_cast.py, from Protagonist Swap's roster.rs), matched by model
//! key, never by name (six roster ids differ from the cs_ model names).

use std::collections::HashMap;

pub const FILE: &str = "villain-wear-story-cast.tsv";

#[derive(Default, Debug, Clone)]
pub struct StoryCast {
    ids: HashMap<u64, String>,
}

impl StoryCast {
    /// `key_hex \t id \t name \t kind` lines; `#` comments and bad lines skipped (count returned).
    pub fn parse(text: &str) -> (StoryCast, usize) {
        let mut ids = HashMap::new();
        let mut bad = 0;
        for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let mut f = l.split('\t');
            let key = f.next().and_then(|k| u64::from_str_radix(k.trim_start_matches("0x"), 16).ok());
            let id = f.next().map(str::trim).filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'));
            match (key, id) {
                (Some(k), Some(i)) => {
                    ids.insert(k, i.to_string());
                }
                _ => bad += 1,
            }
        }
        (StoryCast { ids }, bad)
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Protagonist Swap's id for a model key, when it is story cast.
    pub fn id_of(&self, key: u64) -> Option<&str> {
        self.ids.get(&key).map(String::as_str)
    }
}

/// Protagonist Swap's settings text with `lead` (`lucia` / `jason`) dressed as `id` (the lead's own name = back to
/// themselves): `<lead> = id`, `<lead>_look = 0` and `<lead>_body = own` set, every other line kept as it was.
pub fn swap_ini_with(text: &str, lead: &str, id: &str) -> String {
    let want = [(lead.to_string(), id.to_string()), (format!("{lead}_look"), "0".into()), (format!("{lead}_body"), "own".into())];
    let mut seen = [false; 3];
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            let key = l.split('=').next().map(str::trim).unwrap_or("");
            if l.trim_start().starts_with(';') || !l.contains('=') {
                return l.to_string();
            }
            match want.iter().position(|(k, _)| k == key) {
                Some(i) => {
                    seen[i] = true;
                    format!("{} = {}", want[i].0, want[i].1)
                }
                None => l.to_string(),
            }
        })
        .collect();
    for (i, (k, v)) in want.iter().enumerate() {
        if !seen[i] {
            out.push(format!("{k} = {v}"));
        }
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_by_key() {
        let (c, bad) = StoryCast::parse("# x\n0x63073d1ee4a0783a\tvicki\tVicki\tf\n0x1\tBad Id\tX\tm\nnope\n");
        assert_eq!(bad, 2);
        assert_eq!(c.id_of(0x6307_3d1e_e4a0_783a), Some("vicki"));
        assert_eq!(c.id_of(0x1), None);
    }

    #[test]
    fn ini_edit_keeps_other_lines() {
        let t = "; comment lucia = no\nmod = on\nlucia = lucia\nlucia_look = 3\njason = cal\n";
        let s = swap_ini_with(t, "lucia", "vicki");
        assert_eq!(s, "; comment lucia = no\nmod = on\nlucia = vicki\nlucia_look = 0\njason = cal\nlucia_body = own\n");
        assert!(swap_ini_with(&s, "lucia", "lucia").contains("lucia = lucia\n"));
    }
}
