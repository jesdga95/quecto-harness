//! Gathers the sources that decide what a recording holds, for the stamp.

use std::{env, fs, path::Path};

fn gather(dir: &Path, out: &mut Vec<u8>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("a source folder")
        .map(|e| e.expect("a source file").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            gather(&path, out);
            continue;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // These two only run scenarios and judge the results.
        if name == "main.rs" || name == "prove.rs" {
            continue;
        }
        let body = fs::read(&path).expect("a readable source");
        out.extend(format!("{name} {}\n", body.len()).into_bytes());
        out.extend(body);
    }
}

fn main() {
    println!("cargo::rerun-if-changed=src");
    let mut all = Vec::new();
    gather(Path::new("src"), &mut all);
    let out = env::var("OUT_DIR").expect("an output folder");
    fs::write(Path::new(&out).join("suite"), all).expect("a writable output folder");
}
