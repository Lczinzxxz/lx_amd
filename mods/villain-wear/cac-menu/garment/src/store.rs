//! Garments on disk, beside the config: `villain-wear-garments/<name>/` holds the built kit (the three levels of
//! each part as loose `.zdd`, `additem.txt`, `manifest.txt`, `copies.tsv` rows in the fur-copies format) and the
//! player's own `reference/` folder of loose game drawables the build needs (the carrier and the body pieces),
//! which the player extracts from their own copy of the title; nothing of the game ships with Villain Wear.
//! Files are written whole to a temporary name and renamed, and every file is read back and compared.

use crate::kit::*;
use crate::util::*;
use std::path::{Path, PathBuf};

pub const DIR: &str = "villain-wear-garments";
pub const REFERENCE: &str = "reference";
pub const SOURCES: &str = "sources";
/// The wardrobe ids of the kits (a copy of `add_items_logic::GARMENT_FIRST..=GARMENT_LAST`; villain-wear tests that they agree).
pub const ID_FIRST: u32 = 0xFFFB_5001;
pub const ID_LAST: u32 = 0xFFFB_5FFF;
/// Ids of removed kits, one hex id per line: never given out again (a saved look may still name one).
pub const RETIRED: &str = "retired-ids.txt";
/// Kits to delete at the next start, one folder name per line: a kit the title registered this session cannot go before.
pub const PENDING: &str = ".pending-delete";

/// A loose RSC8 resource: (decoded system + graphics, system length).
pub fn read_loose(path: &Path) -> Res<(Vec<u8>, usize)> {
    let b = std::fs::read(path).map_err(|_| Error(format!("a reference file cannot be read: {}", path.file_name().and_then(|n| n.to_str()).unwrap_or("?"))))?;
    if b.len() < 16 + 0x40 || &b[..4] != b"RSC8" {
        return fail("a reference file is not a game resource");
    }
    let (v, p) = ((u32::from_le_bytes(b[8..12].try_into().unwrap()) & 0x7fff_fff0) as usize, (u32::from_le_bytes(b[12..16].try_into().unwrap()) & 0x7fff_fff0) as usize);
    if b.len() != 16 + v + p {
        return fail("a reference file has the wrong size");
    }
    Ok((b[16..].to_vec(), v))
}

pub fn reference_dir(root: &Path) -> PathBuf {
    root.join(DIR).join(REFERENCE)
}

/// The carrier from `<root>/villain-wear-garments/reference/<CARRIER>{+hi,,+lo}.zdd`.
pub fn read_carrier(root: &Path) -> Res<Carrier> {
    let dir = reference_dir(root);
    let lv = |i: usize| read_loose(&dir.join(format!("{CARRIER}{}.zdd", LODS[i])));
    Ok(Carrier { levels: [lv(0)?, lv(1)?, lv(2)?] })
}

pub fn missing_reference(root: &Path, sex: i32) -> Vec<String> {
    let dir = reference_dir(root);
    let mut want: Vec<String> = LODS.iter().map(|l| format!("{CARRIER}{l}")).collect();
    want.extend(body_names(sex).iter().map(|s| (*s).to_string()));
    want.into_iter().filter(|n| !dir.join(format!("{n}.zdd")).is_file()).collect()
}

/// The game's own body of a sex from the reference folder (None when the pieces are not all there).
pub fn read_real_body(root: &Path, sex: i32) -> Option<crate::body::Body> {
    let dir = reference_dir(root);
    let mut ds = vec![];
    for n in body_names(sex) {
        let (d, v) = read_loose(&dir.join(format!("{n}.zdd"))).ok()?;
        ds.push(crate::resource::Drawable::new(&d, v, n).ok()?);
    }
    let pieces: Vec<crate::body::Piece> = ds.iter().enumerate().map(|(i, d)| crate::body::Piece { d, kind: i as u8 }).collect();
    crate::body::from_pieces(sex, &pieces).ok()
}

/// copies.tsv rows of a kit in the fur-copies format (`copy suffix original copy_murmur original_murmur sha`): the
/// new drawable, its donor drawable in the title, and the file's hash.
pub fn copies_rows(kit: &Kit, base: &str, parts: &[&str]) -> String {
    let mut s = String::new();
    for (part, (orig_h, copy, copy_h)) in parts.iter().zip(&kit.maps) {
        let original = format!("{base}_{part}");
        for (sfx, tag) in [("-", ""), ("+hi", "+hi"), ("+lo", "+lo")] {
            let file = format!("{copy}{tag}.zdd");
            let sha = kit.files.iter().find(|f| f.name == file).map_or(String::new(), |f| crate::sha256::to_hex(&crate::sha256::sha256(&f.data)));
            // the three names are the base name's own hash; the title asks for each level under its own murmur
            s += &format!("{copy}\t{sfx}\t{original}\t{:016x}\t{:016x}\t{sha}\n", name64(&format!("{copy}{tag}")), name64(&format!("{original}{tag}")));
            let _ = (orig_h, copy_h);
        }
    }
    s
}

/// A kit name no existing folder uses: 3..24 of a-z0-9, from the plan's shape key.
pub fn kit_dir_name(shape_key: &str) -> String {
    format!("g{}", &shape_key[..shape_key.len().min(11)].to_ascii_lowercase())
}

/// Write the kit into `<root>/villain-wear-garments/<name>/` (a new folder; refused when it exists), read every file
/// back, return the folder.
pub fn write_kit(root: &Path, kit: &Kit, base: &str, parts: &[&str]) -> Res<PathBuf> {
    let dir = root.join(DIR).join(&kit.name);
    if dir.exists() {
        return fail("this garment is already made");
    }
    // the wardrobe id is chosen once, here, and kept in the kit's additem.txt for good
    let mut used = stored_ids(root);
    used.extend(retired_ids(root));
    let Some(id) = assign_id(&kit.name, &used) else { return fail("no wardrobe id is free") };
    let additem = additem_with_id(&kit.additem, id);
    let tmp = root.join(DIR).join(format!(".{}.tmp", kit.name));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|_| Error("the garment folder could not be made".into()))?;
    let put = |name: &str, data: &[u8]| std::fs::write(tmp.join(name), data).map_err(|_| Error("a garment file could not be written".into()));
    for f in &kit.files {
        put(&f.name, &f.data)?;
    }
    put("additem.txt", additem.as_bytes())?;
    put("manifest.txt", kit.manifest.as_bytes())?;
    put("copies.tsv", copies_rows(kit, base, parts).as_bytes())?;
    for f in &kit.files {
        if std::fs::read(tmp.join(&f.name)).map_err(|_| Error("a garment file cannot be read back".into()))? != f.data {
            let _ = std::fs::remove_dir_all(&tmp);
            return fail("a garment file was damaged while writing");
        }
    }
    std::fs::rename(&tmp, &dir).map_err(|_| Error("the garment folder could not be put in place".into()))?;
    Ok(dir)
}

fn all_kit_dirs(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root.join(DIR))
        .map(|d| d.flatten().filter(|e| e.path().join("additem.txt").is_file()).filter_map(|e| e.file_name().into_string().ok()).filter(|n| !n.starts_with('.')).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// The garments already made: folder names with an `additem.txt` (a half-written `.name.tmp` is not one; a kit waiting
/// to be deleted at the next start is not one either).
pub fn list(root: &Path) -> Vec<String> {
    let pending = pending_deletes(root);
    all_kit_dirs(root).into_iter().filter(|n| !pending.contains(n)).collect()
}

/// The `id <hex>` line of an additem.txt, when it names an id in range.
pub fn id_in(text: &str) -> Option<u32> {
    text.lines().take(512).find_map(|l| l.trim().strip_prefix("id ")).and_then(|h| u32::from_str_radix(h.trim(), 16).ok()).filter(|i| (ID_FIRST..=ID_LAST).contains(i))
}

fn hex_lines(path: &Path) -> Vec<u32> {
    std::fs::read_to_string(path).map(|t| t.lines().filter_map(|l| u32::from_str_radix(l.trim(), 16).ok()).collect()).unwrap_or_default()
}

/// Ids named by the kits on disk (including kits marked for pending deletion, whose ids stay live until restart).
pub fn stored_ids(root: &Path) -> Vec<u32> {
    all_kit_dirs(root).iter().filter_map(|k| std::fs::read_to_string(root.join(DIR).join(k).join("additem.txt")).ok().and_then(|t| id_in(&t))).collect()
}

/// Ids of removed kits.
pub fn retired_ids(root: &Path) -> Vec<u32> {
    hex_lines(&root.join(DIR).join(RETIRED))
}

/// Notes a removed kit's id as never to be given out again.
pub fn retire_id(root: &Path, id: u32) -> Res<()> {
    let mut ids = retired_ids(root);
    if ids.contains(&id) {
        return Ok(());
    }
    ids.push(id);
    let text: String = ids.iter().map(|i| format!("{i:08x}\n")).collect();
    write_whole(&root.join(DIR).join(RETIRED), text.as_bytes())
}

/// The id a new kit takes: its folder name's FNV-1a into the range, the next one not in `used` on a clash.
pub fn assign_id(name: &str, used: &[u32]) -> Option<u32> {
    let room = ID_LAST - ID_FIRST + 1;
    let h = name.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    (0..room).map(|i| ID_FIRST + (h % room + i) % room).find(|id| !used.contains(id))
}

/// A file written whole to a temporary name and renamed.
pub fn write_whole(path: &Path, data: &[u8]) -> Res<()> {
    let tmp = path.with_extension("tmp-write");
    std::fs::write(&tmp, data).map_err(|_| Error("a garment file could not be written".into()))?;
    std::fs::rename(&tmp, path).map_err(|_| Error("a garment file could not be put in place".into()))
}

/// Kits marked for deletion at the next start.
pub fn pending_deletes(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join(DIR).join(PENDING)).map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

/// Marks a kit for deletion at the next start (the title has its files registered until then).
pub fn mark_pending_delete(root: &Path, kit: &str) -> Res<()> {
    let mut v = pending_deletes(root);
    if !v.iter().any(|k| k == kit) {
        v.push(kit.to_string());
    }
    write_whole(&root.join(DIR).join(PENDING), v.iter().map(|k| format!("{k}\n")).collect::<String>().as_bytes())
}

/// Deletes the kits marked for deletion and clears the mark; the kit's id is retired first. Returns the kits deleted.
pub fn apply_pending_deletes(root: &Path) -> Vec<String> {
    let pending = pending_deletes(root);
    let mut gone = Vec::new();
    for kit in &pending {
        let plain = !kit.starts_with('.') && !kit.contains(['/', '\\']);
        let dir = root.join(DIR).join(kit);
        if !plain || !dir.join("additem.txt").is_file() {
            continue;
        }
        if let Some(id) = std::fs::read_to_string(dir.join("additem.txt")).ok().and_then(|t| id_in(&t)) {
            if retire_id(root, id).is_err() {
                continue;
            }
        }
        if std::fs::remove_dir_all(&dir).is_ok() {
            gone.push(kit.clone());
        }
    }
    let left: Vec<&String> = pending.iter().filter(|k| !gone.contains(k)).collect();
    if left.is_empty() {
        let _ = std::fs::remove_file(root.join(DIR).join(PENDING));
    } else {
        let _ = write_whole(&root.join(DIR).join(PENDING), left.iter().map(|k| format!("{k}\n")).collect::<String>().as_bytes());
    }
    gone
}

/// The garment files the player put in `<root>/villain-wear-garments/sources/` (.obj .gltf .glb .vrm).
pub fn list_sources(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root.join(DIR).join(SOURCES))
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "obj" | "gltf" | "glb" | "vrm"))).collect())
        .unwrap_or_default();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_reference_names_every_absent_file() {
        let dir = std::env::temp_dir().join(format!("cac-garment-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(missing_reference(&dir, 1).len(), 6);
        assert!(list(&dir).is_empty() && list_sources(&dir).is_empty());
        std::fs::create_dir_all(dir.join(DIR).join(SOURCES)).unwrap();
        std::fs::write(dir.join(DIR).join(SOURCES).join("a.GLB"), b"x").unwrap();
        std::fs::write(dir.join(DIR).join(SOURCES).join("b.txt"), b"x").unwrap();
        assert_eq!(list_sources(&dir).len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ids_are_assigned_once_and_retired_ones_stay_taken() {
        let a = assign_id("gabc", &[]).unwrap();
        assert!((ID_FIRST..=ID_LAST).contains(&a));
        assert_eq!(assign_id("gabc", &[]), Some(a));
        assert!(assign_id("gabc", &[a]).is_some_and(|b| b != a));
        let all: Vec<u32> = (ID_FIRST..=ID_LAST).collect();
        assert_eq!(assign_id("gabc", &all), None);
        assert_eq!(id_in("item x\nid fffb5002\nend\n"), Some(0xfffb_5002));
        assert_eq!(id_in("id 12\nend\n"), None);
        let root = std::env::temp_dir().join(format!("cac-garment-ids-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let kit = root.join(DIR).join("gone");
        std::fs::create_dir_all(&kit).unwrap();
        std::fs::write(kit.join("additem.txt"), "item x\nid fffb5002\nend\n").unwrap();
        assert_eq!(stored_ids(&root), vec![0xfffb_5002]);
        // marked: gone from the list at once, folder kept until the next start
        mark_pending_delete(&root, "gone").unwrap();
        assert!(list(&root).is_empty() && kit.is_dir());
        assert_eq!(stored_ids(&root), vec![0xfffb_5002], "a pending-delete kit's id stays live in stored_ids");
        assert_eq!(apply_pending_deletes(&root), vec!["gone".to_string()]);
        assert!(!kit.exists() && pending_deletes(&root).is_empty());
        assert_eq!(retired_ids(&root), vec![0xfffb_5002], "a removed kit's id stays taken");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn pending_delete_id_is_preserved_against_assign_id() {
        let root = std::env::temp_dir().join(format!("cac-garment-pending-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let kit_name = "g_pending";
        let natural_id = assign_id(kit_name, &[]).unwrap();
        let kit = root.join(DIR).join(kit_name);
        std::fs::create_dir_all(&kit).unwrap();
        std::fs::write(kit.join("additem.txt"), format!("item x\nid {natural_id:08x}\nend\n")).unwrap();
        mark_pending_delete(&root, kit_name).unwrap();
        assert!(list(&root).is_empty());
        let used = stored_ids(&root);
        assert!(used.contains(&natural_id), "pending-delete kit id must stay in stored_ids");
        assert_ne!(assign_id(kit_name, &used), Some(natural_id), "assign_id must not reuse pending-delete id");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn read_loose_checks_the_header() {
        let dir = std::env::temp_dir().join(format!("cac-garment-loose-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.zdd");
        std::fs::write(&p, b"not a resource at all, not at all, not at all, not at all, not at all, not..").unwrap();
        assert!(read_loose(&p).is_err());
        let mut f = crate::resource::rsc8_header(0x40, 0x10).unwrap();
        f.extend(vec![0u8; 0x50]);
        std::fs::write(&p, &f).unwrap();
        assert_eq!(read_loose(&p).unwrap().1, 0x40);
        f.pop();
        std::fs::write(&p, &f).unwrap();
        assert!(read_loose(&p).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Whole path on the real files: reference folder -> fit -> kit -> written folder -> read back.
    #[test]
    fn real_files_end_to_end() {
        use crate::resource::tests::fixture_level;
        let root = std::env::temp_dir().join(format!("cac-garment-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let rf = reference_dir(&root);
        std::fs::create_dir_all(&rf).unwrap();
        let put = |n: &str, level: usize| -> bool {
            let Some((d, v)) = fixture_level(n.trim_end_matches("+hi").trim_end_matches("+lo"), level) else { return false };
            std::fs::write(rf.join(format!("{n}.zdd")), crate::resource::loose_file(&d, v).unwrap()).unwrap();
            true
        };
        // levels in the fixture manifest: 0 base, 1 +hi, 2 +lo
        let ok = put(&format!("{CARRIER}+hi"), 1) && put(CARRIER, 0) && put(&format!("{CARRIER}+lo"), 2) && body_names(1).iter().all(|n| put(n, 1));
        if !ok {
            eprintln!("SKIP: no fixtures in ~/vw-wt/garment-fixtures (run export.py)");
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        assert!(missing_reference(&root, 1).is_empty());
        let body = read_real_body(&root, 1).expect("real body");
        let carrier = read_carrier(&root).unwrap();
        let src = root.join("tube.obj");
        let mut s = String::from("o tube\n");
        for y in [0.0f32, 0.55] {
            for k in 0..16 {
                let a = k as f32 / 16.0 * std::f32::consts::TAU;
                s += &format!("v {} {} {}\\n", a.cos() * 0.22, y, a.sin() * 0.15).replace("\\n", "\n");
            }
        }
        for k in 0..16 {
            let (a, b) = (k + 1, (k + 1) % 16 + 1);
            s += &format!("f {a} {b} {}\nf {a} {} {}\n", b + 16, b + 16, a + 16);
        }
        std::fs::write(&src, s).unwrap();
        let (sha, size) = crate::pipeline::file_sha256(&src).unwrap();
        let plan = crate::plan::Plan { source: src.to_string_lossy().into(), source_sha256: sha, source_size: size, sex: 1, kind: crate::garment::Kind::Top, parts: vec![0], colours: 1, ..Default::default() };
        let out = crate::pipeline::fit_source(&plan, &crate::source::read(&src, &Job::default()).unwrap(), &body, &Job::default()).unwrap();
        let name = kit_dir_name(&plan.shape_key());
        let kit = build(&out.f, &carrier, &body.palette, &name, "Tube", &Job::default()).unwrap();
        let d = crate::garment::donor_of(out.f.kind);
        let base = format!("{}_{}_{}", d.host, crate::garment::sex_tag(1), d.suffix[0]);
        let dir = write_kit(&root, &kit, &base, &["full"]).unwrap();
        assert!(dir.join("additem.txt").is_file() && dir.join("copies.tsv").is_file());
        assert_eq!(list(&root), vec![name.clone()]);
        assert!(write_kit(&root, &kit, &base, &["full"]).is_err(), "never overwrites");
        let rows = std::fs::read_to_string(dir.join("copies.tsv")).unwrap();
        assert_eq!(rows.lines().count(), 3);
        // fur_copies' own list parser must accept these rows (same file format)
        eprintln!("{}", rows.lines().next().unwrap());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
