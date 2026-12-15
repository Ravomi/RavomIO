use std::{env, fs, path::Path};

// Embed only the runtime sources and their licenses, never target/ or local projects.
fn collect(path: &Path, entries: &mut Vec<String>) {
    if path.is_dir() {
        for child in fs::read_dir(path).unwrap() {
            collect(&child.unwrap().path(), entries);
        }
    } else {
        let relative = path
            .strip_prefix("..")
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        let source = path.canonicalize().unwrap();
        entries.push(format!(
            "(\"runtime/crates/{relative}\", include_str!({source:?})),"
        ));
    }
}

fn main() {
    let mut entries = Vec::new();
    for file in [
        "ui/src",
        "ui/LICENSE",
        "ui/NOTICE",
        "ui/font-licenses",
        "ui/Cargo.toml",
        "hal/src",
        "hal/Cargo.toml",
        "host/src",
        "host/Cargo.toml",
    ] {
        let path = Path::new("..").join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        collect(&path, &mut entries);
    }
    entries.sort();
    let out = env::var_os("OUT_DIR").unwrap();
    fs::write(
        Path::new(&out).join("runtime.rs"),
        format!("&[{}]", entries.join("\n")),
    )
    .unwrap();
}
