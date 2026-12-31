use std::fs;
use std::path::PathBuf;

#[path = "build/source.rs"]
mod source;
#[path = "build/trace.rs"]
mod trace;

/// Files that count as one part each time, with the file that says which: tracing them block by block would cost more
/// than it tells. The second are small and every program recoded for a card goes through them.
const WHOLE: [(&str, &[&str]); 2] =
    [("graph", &["ir/graph/"]), ("recoded", &["recode/live.rs", "recode/origin.rs", "recode/quick.rs"])];

fn whole_of(name: &str) -> Option<usize> {
    WHOLE.iter().position(|(_, files)| files.iter().any(|f| name.starts_with(f)))
}

fn feed(state: &mut blake3::Hasher, name: &str, text: &str) {
    state.update(name.as_bytes()).update(&[0]);
    state.update(blake3::hash(source::code(text).as_bytes()).as_bytes());
}

fn workers(count: usize) -> usize {
    std::env::var("NUM_JOBS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map(usize::from).unwrap_or(1))
        .clamp(1, count.max(1))
}

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let src = root.join("src");
    let abi = root.join("../pengvin-shader-abi");
    let abi_src = abi.join("src");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../pengvin-shader-abi/src");
    println!("cargo:rerun-if-changed=../pengvin-shader-abi/Cargo.toml");
    let mut common = blake3::Hasher::new();
    common.update(b"pengvin-trace-v1");
    feed(&mut common, "trace", include_str!("build/trace.rs"));
    feed(&mut common, "source", include_str!("build/source.rs"));
    common
        .update(source::manifest(&fs::read_to_string(root.join("Cargo.toml")).unwrap()).as_bytes());
    common.update(
        source::manifest(&fs::read_to_string(abi.join("Cargo.toml")).unwrap()).as_bytes(),
    );
    for file in source::rust(&abi_src) {
        let rel = file.path.strip_prefix(&abi_src).unwrap();
        if rel == std::path::Path::new("ftz_probe.rs") {
            continue;
        }
        let name = format!("pengvin-shader-abi/{}", rel.to_str().unwrap().replace('\\', "/"));
        feed(&mut common, &name, &file.text);
    }
    common.update(&[u8::from(cfg!(feature = "op-tally"))]);
    let mut state = common.clone();

    let source_files: Vec<_> = source::rust(&src)
        .into_iter()
        .filter_map(|file| {
            let rel = file.path.strip_prefix(&src).unwrap();
            if rel.starts_with("harness") {
                return None;
            }
            let name = rel.to_str().unwrap().replace('\\', "/");
            Some((name, file))
        })
        .collect();

    let n = workers(source_files.len());
    let chunk = source_files.len().div_ceil(n).max(1);
    let parsed_chunks: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = source_files
            .chunks(chunk)
            .map(|slice| {
                scope.spawn(move || {
                    slice
                        .iter()
                        .map(|(name, file)| {
                            let code_str = source::code(&file.text);
                            let code_hash = blake3::hash(code_str.as_bytes());
                            let whole_part = whole_of(name).map(|part| (part, code_str));
                            let ast = if matches!(name.as_str(), "dependencies.rs" | "lib.rs" | "gfx10/names.rs")
                                || whole_part.is_some()
                            {
                                None
                            } else {
                                let parsed = trace::parse_file(name, &file.text);
                                let raw = fs::read_to_string(&file.path).unwrap();
                                Some((parsed, raw))
                            };
                            (code_hash, whole_part, ast)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let mut program = trace::Program::default();
    let mut to_instrument = Vec::new();
    let mut whole = WHOLE.map(|_| String::new());
    for ((name, file), (code_hash, whole_part, ast)) in
        source_files.into_iter().zip(parsed_chunks.into_iter().flatten())
    {
        state.update(name.as_bytes()).update(&[0]);
        state.update(code_hash.as_bytes());
        if matches!(name.as_str(), "dependencies.rs" | "lib.rs" | "gfx10/names.rs") {
            common.update(name.as_bytes()).update(&[0]);
            common.update(code_hash.as_bytes());
            continue;
        }
        if let Some((part, code_str)) = whole_part {
            whole[part].push_str(&name);
            whole[part].push_str(&code_str);
            continue;
        }
        let (parsed, raw) = ast.unwrap();
        program.register(&parsed);
        to_instrument.push((name, file, parsed, raw));
    }

    let n = workers(to_instrument.len());
    let prepared_chunks: Vec<_> = {
        let program_ref = &program;
        let items = std::sync::Mutex::new(to_instrument.into_iter().enumerate());
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..n)
                .map(|_| {
                    scope.spawn(|| {
                        let mut local = Vec::new();
                        loop {
                            let next = items.lock().unwrap().next();
                            let Some((idx, (name, file, parsed, raw))) = next else {
                                break;
                            };
                            let prepared = program_ref.prepare(&name, parsed, &file.text, raw);
                            local.push((idx, file.path, prepared));
                        }
                        local
                    })
                })
                .collect();
            let mut all: Vec<_> = handles
                .into_iter()
                .flat_map(|h| h.join().unwrap())
                .collect();
            all.sort_by_key(|(idx, _, _)| *idx);
            all
        })
    };

    let mut files = std::collections::HashMap::new();
    for (_, path, prepared) in prepared_chunks {
        let code = program.apply(prepared);
        files.insert(path, code);
    }
    for item in walkdir::WalkDir::new(&src) {
        let path = item.unwrap().into_path();
        let rel = path.strip_prefix(&src).unwrap();
        if path.extension().is_none_or(|x| x != "rs") || rel.starts_with("harness") {
            continue;
        }
        let dest = out.join(rel);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        if let Some(code) = files.remove(&path) {
            fs::write(dest, code).unwrap();
        } else if rel.components().count() > 1 {
            fs::copy(path, dest).unwrap();
        }
    }
    fs::write(out.join("translator.rs"), "pub mod dxbc; pub mod gfx10; pub(crate) mod ir; pub mod lane; pub mod linkage; pub mod merge; pub mod native; pub mod recode; pub mod spirv;").unwrap();
    fs::write(out.join("source_hash"), state.finalize().to_hex().as_str()).unwrap();
    for ((part, _), text) in WHOLE.iter().zip(whole) {
        fs::write(out.join(part), program.whole(part, text).to_string()).unwrap();
    }
    let units = program.finish(&mut common);
    fs::write(out.join("layout"), common.finalize().as_bytes()).unwrap();
    fs::write(out.join("units"), units.as_flattened()).unwrap();
}
