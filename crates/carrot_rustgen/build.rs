//! The registry cache must distinguish changes to binding generation, not merely
//! the Carrot version or the location/mtime of the current driver executable.
use std::{
    fs,
    path::{Path, PathBuf},
};

fn sources(path: &Path, out: &mut Vec<PathBuf>) {
    println!("cargo:rerun-if-changed={}", path.display());
    if path.is_dir() {
        for entry in fs::read_dir(path).expect("read Rust generation source directory") {
            sources(&entry.expect("read Rust generation source entry").path(), out);
        }
    } else {
        out.push(path.to_path_buf());
    }
}

fn main() {
    let mut files = Vec::new();
    sources(Path::new("src"), &mut files);
    sources(Path::new("Cargo.toml"), &mut files);
    files.sort();
    let mut hash = carrot_sha256::Sha256::new();
    for file in files {
        let name = file.to_str().expect("UTF-8 Rust generation source path").replace('\\', "/");
        let data = fs::read(&file).expect("read Rust generation source");
        hash.update(&(name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update(&(data.len() as u64).to_le_bytes());
        hash.update(&data);
    }
    println!("cargo:rustc-env=CARROT_RUSTGEN_FINGERPRINT={}", hash.finish_hex());
}
