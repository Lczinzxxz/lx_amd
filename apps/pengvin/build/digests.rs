use crate::source;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct Digests {
    file: PathBuf,
    known: BTreeMap<String, String>,
    used: BTreeMap<String, String>,
}

impl Digests {
    pub fn open(file: PathBuf) -> Self {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let known = text
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(key, rows)| (key.to_owned(), rows.to_owned()))
            .collect();
        Self {
            file,
            known,
            used: BTreeMap::new(),
        }
    }

    pub fn rust(&mut self, root: &Path) -> Vec<(PathBuf, blake3::Hash)> {
        let mut key = blake3::Hasher::new();
        for item in walkdir::WalkDir::new(root).sort_by_file_name() {
            let path = item.expect("shader compilation input").into_path();
            if path.extension().is_some_and(|x| x == "rs") {
                key.update(path.as_os_str().as_encoded_bytes()).update(&[0]);
                key.update(blake3::hash(&std::fs::read(&path).unwrap()).as_bytes());
            }
        }
        let key = key.finalize().to_hex().to_string();
        let rows = self.known.remove(&key).unwrap_or_else(|| {
            let files = source::rust(root);
            let workers = std::env::var("NUM_JOBS")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or_else(|| std::thread::available_parallelism().map(usize::from).unwrap_or(1))
                .clamp(1, files.len().max(1));
            let chunk = files.len().div_ceil(workers).max(1);
            let parts: Vec<Vec<String>> = std::thread::scope(|scope| {
                let handles: Vec<_> = files
                    .chunks(chunk)
                    .map(|slice| {
                        scope.spawn(move || {
                            slice
                                .iter()
                                .map(|file| {
                                    let code = blake3::hash(source::code(&file.text).as_bytes());
                                    format!("{code}{}", file.path.to_str().unwrap())
                                })
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            parts.into_iter().flatten().collect::<Vec<_>>().join("\t")
        });
        let files = rows
            .split('\t')
            .filter(|row| !row.is_empty())
            .map(|row| {
                let (code, path) = row.split_at(2 * blake3::OUT_LEN);
                (PathBuf::from(path), blake3::Hash::from_hex(code).unwrap())
            })
            .collect();
        self.used.insert(key, rows);
        files
    }

    pub fn save(self) {
        let text: String = self
            .used
            .iter()
            .map(|(key, rows)| format!("{key}\t{rows}\n"))
            .collect();
        std::fs::write(self.file, text).unwrap();
    }
}
