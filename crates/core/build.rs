//! Bundles every `assets/families/<family>.glb` (built by `tools/fixture_models`) into the binary.

use std::fmt::Write as _;
use std::path::Path;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/families");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "glb")).collect())
        .unwrap_or_default();
    files.sort();
    let mut out = String::from("/// (family, GLB bytes), sorted by family.\nconst BUNDLED: &[(&str, &[u8])] = &[\n");
    for f in files {
        println!("cargo:rerun-if-changed={}", f.display());
        let id = f.file_stem().and_then(|s| s.to_str()).expect("UTF-8 model file name");
        let path = f.canonicalize().expect("model path");
        let _ = writeln!(out, "    ({id:?}, include_bytes!({:?})),", path.display().to_string());
    }
    out.push_str("];\n");
    std::fs::write(Path::new(&std::env::var("OUT_DIR").unwrap()).join("families.rs"), out).unwrap();
}
