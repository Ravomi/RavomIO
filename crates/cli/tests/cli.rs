use std::{fs, path::Path, process::Command};
fn mio(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_mio"));
    c.current_dir(dir);
    c
}

#[test]
fn scaffold_preserves_existing_files() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    assert!(
        mio(p)
            .args(["n", "demo"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let project = p.join("demo");
    assert!(
        Command::new("cargo")
            .current_dir(&project)
            .args(["metadata", "--offline", "--no-deps", "--format-version=1"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let file = project.join("src/main.rs");
    fs::write(&file, "existing").unwrap();
    assert!(
        !mio(p)
            .args(["new", "demo"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!mio(&project).arg("i").output().unwrap().status.success());
    assert_eq!(fs::read_to_string(file).unwrap(), "existing");
}

#[test]
fn unsupported_board_creates_nothing() {
    let d = tempfile::tempdir().unwrap();
    assert!(
        !mio(d.path())
            .args(["new", "demo", "--board", "unknown"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!d.path().join("demo").exists());
}

#[cfg(unix)]
#[test]
fn failed_build_never_flashes() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    assert!(
        mio(p)
            .args(["new", "demo"])
            .output()
            .unwrap()
            .status
            .success()
    );
    for (name, script) in [
        ("cargo", "echo build > built; exit 1"),
        ("espflash", "echo flash > flashed"),
    ] {
        let path = p.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let project = p.join("demo");
    assert!(
        !mio(&project)
            .env("PATH", p)
            .arg("r")
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(project.join("built").exists());
    assert!(!project.join("flashed").exists());
}
