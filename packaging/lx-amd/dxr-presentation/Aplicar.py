from pathlib import Path
import shutil
import subprocess
import sys


def replace(text, old, new, count=1):
    if text.count(old) != count:
        raise ValueError(f"A base do DXR mudou perto de {old!r}")
    return text.replace(old, new)


root = Path(sys.argv[1]).resolve(strict=True)
patch = Path(__file__).resolve().parent
cache_fix = (patch / "reutilizar-pipelines.patch").read_bytes()
pipeline = (root / "crates/larp-gpu/src/pipeline/make.rs").read_bytes()
geforce = b"self.asked.load(Ordering::Relaxed) == u64::MAX"
if b"let disk_only = disk_ticket && " + geforce in pipeline:
    # This archived branch has the same predicate directly in the caller.
    cache_fix = cache_fix.replace(b"disk_ticket && self.unasked()", b"disk_ticket && " + geforce)
    cache_fix = cache_fix.replace(b"             && self.unasked()\n", b"             && " + geforce + b"\n")
subprocess.run(["git", "apply", "--check", "-"], input=cache_fix, cwd=root, check=True)
subprocess.run(["git", "apply", "-"], input=cache_fix, cwd=root, check=True)
assets = patch.parents[2] / "assets"
gpu = root / "crates/larp-gpu"
source = gpu / "src"
overlay = source / "overlay.rs"
data = overlay.read_text(encoding="utf-8")
data = replace(data, "    Top = 2,\n}", "    Top = 2,\n    Boot = 3,\n}")
data = replace(data, "const PLACES: [Place; 3] = [Place::Middle, Place::Corner, Place::Top];",
               "const PLACES: [Place; 4] = [Place::Boot, Place::Middle, Place::Corner, Place::Top];")
data = replace(data, "static SLOTS: [Slot; 3]", "static SLOTS: [Slot; 4]")
data = replace(data, "panel: Mutex::new(None) } }; 3]", "panel: Mutex::new(None) } }; 4]")
data = replace(data, "static DRAWN: [Mutex<Option<Drawn>>; 3] = [const { Mutex::new(None) }; 3];",
               "static DRAWN: [Mutex<Option<Drawn>>; 4] = [const { Mutex::new(None) }; 4];")
data = replace(data, "Place::Middle =>", "Place::Middle | Place::Boot =>", count=3)
data = replace(data, "pub(crate) fn shown() -> bool {\n    SHOWN.load",
               "mod lx_boot;\n\npub(crate) fn shown() -> bool {\n    lx_boot::advance();\n    SHOWN.load")
overlay.write_text(data, encoding="utf-8", newline="\n")
shutil.copyfile(patch / "lx_boot.rs", source / "overlay/lx_boot.rs")
for name in ("splash-lx.png", "splash-lx-natal.png"):
    shutil.copyfile(assets / name, source / "overlay" / name)

manifest = gpu / "Cargo.toml"
data = manifest.read_text(encoding="utf-8")
data = replace(data, "[dependencies]\n", '[dependencies]\npng = "=0.18.1"\n')
manifest.write_text(data, encoding="utf-8", newline="\n")
