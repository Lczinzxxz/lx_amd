use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use super::{Key, Member, backend};
use crate::d3d12x::object_store;

const FILE: &str = "ray-joining.txt";

/// The programs that were being read or joined when the title died, by the start of their keys.
#[derive(Default)]
struct Deaths {
    once: BTreeSet<u64>,
    /// In two sessions in a row.
    twice: BTreeSet<u64>,
}

impl Deaths {
    fn of(text: &str, stamp: &str) -> Self {
        let (mut deaths, mut before, mut open) = (Self::default(), BTreeSet::new(), BTreeSet::new());
        let mut lines = text.lines();
        if lines.next() != Some(stamp) {
            return deaths;
        }
        for line in lines {
            let mut words = line.split(' ');
            let what = words.next();
            let keys = words.filter_map(|key| u64::from_str_radix(key, 16).ok());
            match what {
                Some("once") => before.extend(keys),
                Some("twice") => deaths.twice.extend(keys),
                Some("+") => open.extend(keys),
                Some("-") => keys.for_each(|key| {
                    open.remove(&key);
                }),
                Some("closed") => return deaths,
                _ => {}
            }
        }
        let (twice, once) = open.into_iter().partition(|key| before.contains(key));
        deaths.once = once;
        deaths.twice.extend::<BTreeSet<_>>(twice);
        deaths
    }

    fn begin(&self, path: &Path, stamp: &str) -> io::Result<File> {
        let fresh = path.with_extension("new");
        let mut file = File::create(&fresh)?;
        file.write_all(format!("{stamp}\nonce{}\ntwice{}\n", words(&self.once), words(&self.twice)).as_bytes())?;
        fs::rename(&fresh, path)?;
        Ok(file)
    }
}

struct Session {
    file: File,
    once: BTreeSet<u64>,
    twice: BTreeSet<u64>,
}

static SESSION: OnceLock<Option<Session>> = OnceLock::new();

fn session() -> Option<&'static Session> {
    let begin = || {
        let vk = backend::get().filter(|vk| vk.keeps_objects())?;
        let stamp = format!("{} {} {}", env!("CARGO_PKG_VERSION"), pengvin_shader::SOURCE_HASH, vk.object_store.identity.dir_name());
        let path = object_store::shaders_dir().join(FILE);
        let deaths = Deaths::of(&fs::read_to_string(&path).unwrap_or_default(), &stamp);
        match deaths.begin(&path, &stamp) {
            Ok(file) => Some(Session { file, once: deaths.once, twice: deaths.twice }),
            Err(why) => {
                tracing::warn!(%why, "a death while ray hits are joined will not be remembered");
                None
            }
        }
    };
    SESSION.get_or_init(begin).as_ref()
}

fn write(line: String) {
    if let Some(mut file) = SESSION.get().and_then(Option::as_ref).map(|session| &session.file) {
        let _ = file.write_all(line.as_bytes());
    }
}

fn short(key: &Key) -> u64 {
    u64::from_be_bytes(*key.first_chunk().expect("a key has 32 bytes"))
}

fn words<'a>(keys: impl IntoIterator<Item = &'a u64>) -> String {
    keys.into_iter().map(|key| format!(" {key:016x}")).collect()
}

/// Whether the last recorded session died while it read or joined this program, and the one before did not.
pub(super) fn once(key: &Key) -> bool {
    session().is_some_and(|session| session.once.contains(&short(key)))
}

/// Whether the last two sessions both died while they read or joined this program.
pub(super) fn twice(key: &Key) -> bool {
    session().is_some_and(|session| session.twice.contains(&short(key)))
}

/// While this lives, a death counts against the programs.
pub(super) struct Open(String);

pub(super) fn open(members: &[Arc<Member>]) -> Open {
    let keys = words(&members.iter().map(|member| short(&member.key)).collect::<Vec<_>>());
    session();
    write(format!("+{keys}\n"));
    Open(keys)
}

impl Drop for Open {
    fn drop(&mut self) {
        write(format!("-{}\n", self.0));
    }
}

/// The title ends as it should or lost the card: what is still open is not to blame.
pub(super) fn closed() {
    write("closed\n".to_owned());
}
