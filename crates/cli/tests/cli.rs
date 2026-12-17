use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn mio(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_mio"));
    c.current_dir(dir);
    c
}

fn collect_tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, cur: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let mut entries: Vec<_> = fs::read_dir(cur)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.insert(
                    p.strip_prefix(base).unwrap().to_path_buf(),
                    fs::read(&p).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn ui_project_includes_standalone_runtime() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        mio(dir.path())
            .args(["new", "dashboard", "--ui"])
            .status()
            .unwrap()
            .success()
    );
    let root = dir.path().join("dashboard");
    for path in [
        "src/view.rs",
        "preview/main.rs",
        "runtime/crates/ui/NOTICE",
        "runtime/crates/ui/LICENSE",
        "runtime/crates/ui/src/lib.rs",
        "runtime/crates/host/src/lib.rs",
        "runtime/crates/hal/src/lib.rs",
    ] {
        assert!(root.join(path).is_file(), "missing {path}");
    }
    for subdir in [".", "preview", "runtime"] {
        let result = Command::new("cargo")
            .current_dir(root.join(subdir))
            .args(["metadata", "--offline", "--no-deps", "--format-version=1"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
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

#[test]
fn help_groups_tasks_and_documents_device_side_effects() {
    let d = tempfile::tempdir().unwrap();
    let out = mio(d.path()).arg("--help").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    for expected in [
        "建工程",
        "看界面",
        "构建与上板",
        "排障与维护",
        "不写入设备",
        "写入目标设备",
        "退出码",
    ] {
        assert!(text.contains(expected), "help missing `{expected}`:\n{text}");
    }
}

#[test]
fn non_interactive_missing_path_fails_immediately() {
    let d = tempfile::tempdir().unwrap();
    let out = mio(d.path())
        .arg("new")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("mio new"),
        "expected usage hint in stderr, got: {stderr}"
    );
    assert!(fs::read_dir(d.path()).unwrap().next().is_none());
}

#[test]
fn preview_on_serial_project_suggests_ui_without_modifying_files() {
    let d = tempfile::tempdir().unwrap();
    assert!(mio(d.path()).args(["new", "serial_app"]).status().unwrap().success());
    let proj = d.path().join("serial_app");
    let before = collect_tree(&proj);
    let out = mio(&proj).arg("preview").output().unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("preview/Cargo.toml"), "stderr: {stderr}");
    assert!(stderr.contains("mio new dashboard --ui"), "stderr: {stderr}");
    assert_eq!(before, collect_tree(&proj));
}

#[cfg(unix)]
#[test]
fn doctor_and_build_json_outputs_are_machine_parseable() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let bin_dir = d.path().join("fakebin");
    fs::create_dir(&bin_dir).unwrap();

    // Stub cargo and rustc present, espflash missing, rustup missing target -> reports both!
    for (name, script) in [
        ("cargo", "if [ \"$1\" = \"--version\" ]; then echo 'cargo 1.89.0'; exit 0; fi\nexit 1"),
        ("rustc", "echo 'rustc 1.89.0'; exit 0"),
        ("rustup", "echo 'x86_64-unknown-linux-gnu'; exit 0"),
    ] {
        let p = bin_dir.join(name);
        fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let doc = mio(d.path())
        .env("PATH", &bin_dir)
        .args(["doctor", "--json"])
        .output()
        .unwrap();
    assert!(!doc.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&doc.stdout).expect("doctor --json must emit valid JSON");
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["command"], "doctor");
    assert_eq!(parsed["healthy"], false);
    let checks = parsed["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 4);
    assert!(checks.iter().any(|c| c["name"] == "espflash" && c["ok"] == false));
    assert!(
        checks
            .iter()
            .any(|c| c["name"] == "riscv32imc-unknown-none-elf" && c["ok"] == false)
    );

    // Create a project and test both default `mio build` (single path stdout) and `mio build --json`.
    assert!(mio(d.path()).args(["new", "app"]).status().unwrap().success());
    let proj = d.path().join("app");
    let fake_elf = proj.join("target-elf-bin");
    fs::write(&fake_elf, b"\x7fELF").unwrap();
    let cargo_ok = format!(
        "#!/bin/sh\nprintf '%s\\n' '{{\"reason\":\"compiler-artifact\",\"package_id\":\"app 0.1.0\",\"manifest_path\":\"/tmp/Cargo.toml\",\"target\":{{\"kind\":[\"bin\"],\"crate_types\":[\"bin\"],\"name\":\"app\",\"src_path\":\"/tmp/main.rs\",\"edition\":\"2024\",\"doc\":true,\"doctest\":false,\"test\":true}},\"profile\":{{\"opt_level\":\"0\",\"debuginfo\":2,\"debug_assertions\":true,\"overflow_checks\":true,\"test\":false}},\"features\":[],\"filenames\":[\"{elf}\"],\"executable\":\"{elf}\",\"fresh\":false}}'\n",
        elf = fake_elf.display()
    );
    let cargo_path = bin_dir.join("cargo");
    fs::write(&cargo_path, cargo_ok).unwrap();
    fs::set_permissions(&cargo_path, fs::Permissions::from_mode(0o755)).unwrap();

    let plain_build = mio(&proj).env("PATH", &bin_dir).arg("build").output().unwrap();
    assert!(plain_build.status.success());
    assert_eq!(
        String::from_utf8_lossy(&plain_build.stdout).trim(),
        fake_elf.display().to_string()
    );

    let json_build = mio(&proj)
        .env("PATH", &bin_dir)
        .args(["build", "--json"])
        .output()
        .unwrap();
    assert!(json_build.status.success());
    let bval: serde_json::Value =
        serde_json::from_slice(&json_build.stdout).expect("build --json must emit valid JSON");
    assert_eq!(bval["schema_version"], 1);
    assert_eq!(bval["status"], "ok");
    assert_eq!(bval["artifact"], fake_elf.display().to_string());
}

#[cfg(unix)]
mod pty_tests {
    use super::*;
    use std::{
        io::{Read, Write},
        os::fd::FromRawFd,
        os::unix::process::CommandExt,
        thread,
        time::Duration,
    };

    struct PtySession {
        master: fs::File,
        master_fd: i32,
        child: std::process::Child,
    }

    fn spawn_in_pty(
        cwd: &Path,
        args: &[&str],
        cols: u16,
        rows: u16,
        envs: &[(&str, &str)],
        remove_ci: bool,
    ) -> PtySession {
        let mut master_fd: i32 = -1;
        let mut slave_fd: i32 = -1;
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe {
            libc::openpty(
                &mut master_fd,
                &mut slave_fd,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &ws,
            )
        };
        assert_eq!(rc, 0, "openpty failed");

        let stdin_fd = unsafe { libc::dup(slave_fd) };
        let stdout_fd = unsafe { libc::dup(slave_fd) };
        let stderr_fd = slave_fd;
        assert!(stdin_fd >= 0 && stdout_fd >= 0);

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mio"));
        cmd.current_dir(cwd).args(args);
        if remove_ci {
            cmd.env_remove("CI");
            cmd.env_remove("NO_COLOR");
        }
        cmd.env("TERM", "xterm-256color");
        for &(k, v) in envs {
            cmd.env(k, v);
        }
        unsafe {
            cmd.stdin(Stdio::from_raw_fd(stdin_fd))
                .stdout(Stdio::from_raw_fd(stdout_fd))
                .stderr(Stdio::from_raw_fd(stderr_fd))
                .pre_exec(move || {
                    if libc::setsid() < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    let _ = libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                    Ok(())
                });
        }
        let child = cmd.spawn().expect("spawn in pty");
        let master = unsafe { fs::File::from_raw_fd(master_fd) };
        PtySession {
            master,
            master_fd,
            child,
        }
    }

    impl PtySession {
        fn resize(&self, cols: u16, rows: u16) {
            let ws = libc::winsize {
                ws_row: rows,
                ws_col: cols,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            unsafe {
                let _ = libc::ioctl(self.master_fd, libc::TIOCSWINSZ as _, &ws);
            }
        }

        fn send(&mut self, bytes: &[u8], pause_ms: u64) {
            self.master.write_all(bytes).unwrap();
            self.master.flush().unwrap();
            thread::sleep(Duration::from_millis(pause_ms));
        }

        fn finish(mut self) -> (std::process::ExitStatus, String) {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                match self.master.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => panic!("pty read error: {e}"),
                }
            }
            let status = self.child.wait().unwrap();
            (status, String::from_utf8_lossy(&buf).into_owned())
        }
    }

    #[test]
    fn pty_wizard_esc_back_validation_and_equivalence_with_cli_args() {
        let wiz_dir = tempfile::tempdir().unwrap();
        let arg_dir = tempfile::tempdir().unwrap();

        // Create an existing folder to trigger in-place validation error first.
        fs::create_dir(wiz_dir.path().join("taken")).unwrap();

        let mut sess = spawn_in_pty(wiz_dir.path(), &["new"], 80, 24, &[], true);
        thread::sleep(Duration::from_millis(120));

        // 1) Enter existing path "taken" -> stays on path step with in-place error.
        sess.send(b"taken\r", 90);
        // 2) Clear with Ctrl+U, type "wrong_name", press Enter -> advances to template step.
        sess.send(b"\x15wrong_name\r", 90);
        // 3) Press standalone Esc to go back to path step!
        sess.send(b"\x1b", 120);
        // 4) Clear with Ctrl+U, enter final name "panel_app", press Enter -> template step.
        sess.send(b"\x15panel_app\r", 90);
        // 5) Default highlighted template is index 1 (图形界面), press Enter -> confirm step.
        sess.send(b"\r", 90);
        // 6) Confirm creation!
        sess.send(b"\r", 90);

        let (status, transcript) = sess.finish();
        assert!(status.success(), "wizard failed:\n{transcript}");
        assert!(transcript.contains("已存在"), "expected in-place error:\n{transcript}");
        assert!(transcript.contains("mio preview"), "expected UI next step:\n{transcript}");
        assert!(!wiz_dir.path().join("wrong_name").exists());

        // Compare every generated file byte-for-byte against non-interactive `mio new panel_app --ui`.
        assert!(
            mio(arg_dir.path())
                .args(["new", "panel_app", "--ui"])
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            collect_tree(&wiz_dir.path().join("panel_app")),
            collect_tree(&arg_dir.path().join("panel_app")),
            "interactive wizard output must exactly match parameter mode"
        );
    }

    #[test]
    fn pty_wizard_ctrl_c_cancels_cleanly_and_40col_no_color_and_dumb_work() {
        // A) Ctrl+C before confirmation writes zero files.
        let cancel_dir = tempfile::tempdir().unwrap();
        let mut s_cancel = spawn_in_pty(cancel_dir.path(), &["new"], 80, 24, &[], true);
        thread::sleep(Duration::from_millis(120));
        s_cancel.send(b"aborted_app\r", 90);
        s_cancel.send(b"\x03", 90);
        let (st_cancel, out_cancel) = s_cancel.finish();
        assert!(!st_cancel.success());
        assert!(out_cancel.contains("\x1b[?25h"), "cursor must be restored on cancel");
        assert!(!cancel_dir.path().join("aborted_app").exists());

        // B) 40-column narrow terminal + NO_COLOR=1 + dynamic resize + --ui (skips template step).
        let narrow_dir = tempfile::tempdir().unwrap();
        let mut s_narrow = spawn_in_pty(
            narrow_dir.path(),
            &["new", "--ui"],
            40,
            20,
            &[("NO_COLOR", "1")],
            true,
        );
        thread::sleep(Duration::from_millis(120));
        s_narrow.resize(120, 30);
        s_narrow.resize(40, 20);
        thread::sleep(Duration::from_millis(60));
        s_narrow.send(b"narrow_ui_project_long_name\r", 90);
        // Since `--ui` was passed, template step is skipped -> straight to confirm!
        s_narrow.send(b"\r", 90);
        let (st_narrow, out_narrow) = s_narrow.finish();
        assert!(st_narrow.success(), "narrow wizard failed:\n{out_narrow}");
        assert!(
            !out_narrow.contains("\x1b[1;36m") && !out_narrow.contains("\x1b[32m"),
            "NO_COLOR must suppress ANSI color sequences:\n{out_narrow}"
        );
        assert!(
            out_narrow.contains("narrow_ui_project_long_name"),
            "critical path must not be truncated:\n{out_narrow}"
        );
        assert!(narrow_dir.path().join("narrow_ui_project_long_name/preview/Cargo.toml").is_file());

        // C) TERM=dumb uses pure ASCII line prompts without ANSI escape sequences.
        let dumb_dir = tempfile::tempdir().unwrap();
        let mut s_dumb = spawn_in_pty(
            dumb_dir.path(),
            &["new"],
            80,
            24,
            &[("TERM", "dumb")],
            true,
        );
        thread::sleep(Duration::from_millis(120));
        s_dumb.send(b"dumb_serial\n", 80);
        s_dumb.send(b"1\n", 80); // select 1) 串口示例
        s_dumb.send(b"1\n", 80); // confirm 1) 确认创建
        let (st_dumb, out_dumb) = s_dumb.finish();
        assert!(st_dumb.success(), "dumb terminal wizard failed:\n{out_dumb}");
        assert!(
            !out_dumb.contains('\x1b'),
            "TERM=dumb output must not contain ANSI escape codes:\n{out_dumb}"
        );
        assert!(out_dumb.contains("mio build"), "serial template should suggest mio build");
        assert!(dumb_dir.path().join("dumb_serial/Cargo.toml").is_file());
        assert!(!dumb_dir.path().join("dumb_serial/preview").exists());
    }
}

#[cfg(unix)]
#[test]
fn run_timings_reports_phased_durations_and_merged_stages() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let bin_dir = d.path().join("fakebin");
    fs::create_dir(&bin_dir).unwrap();

    assert!(mio(d.path()).args(["new", "app"]).status().unwrap().success());
    let proj = d.path().join("app");
    let fake_elf = proj.join("target-elf-bin");
    fs::write(&fake_elf, b"\x7fELF").unwrap();

    let cargo_script = format!(
        "#!/bin/sh\nprintf '%s\\n' '{{\"reason\":\"compiler-artifact\",\"package_id\":\"app 0.1.0\",\"manifest_path\":\"/tmp/Cargo.toml\",\"target\":{{\"kind\":[\"bin\"],\"crate_types\":[\"bin\"],\"name\":\"app\",\"src_path\":\"/tmp/main.rs\",\"edition\":\"2024\",\"doc\":true,\"doctest\":false,\"test\":true}},\"profile\":{{\"opt_level\":\"0\",\"debuginfo\":2,\"debug_assertions\":true,\"overflow_checks\":true,\"test\":false}},\"features\":[],\"filenames\":[\"{elf}\"],\"executable\":\"{elf}\",\"fresh\":false}}'\n",
        elf = fake_elf.display()
    );
    let espflash_script = "\
#!/bin/sh
if [ \"$1\" = \"flash\" ]; then
  echo 'Flashing image...'
  exit 0
fi
if [ \"$1\" = \"monitor\" ]; then
  echo 'Serial port: /dev/ttyUSB0'
  echo 'ESP-ROM:esp32c3-api1-20210207'
  echo 'rst:0x15 (USB_UART_CHIP_RESET),boot:0x8'
  echo 'Hello from RavomIO!'
  sleep 5
  exit 0
fi
exit 1
";
    for (name, script) in [("cargo", cargo_script.as_str()), ("espflash", espflash_script)] {
        let p = bin_dir.join(name);
        fs::write(&p, script).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let human = mio(&proj)
        .env("PATH", format!("{}:/bin:/usr/bin", bin_dir.display()))
        .args(["run", "--timings"])
        .output()
        .unwrap();
    assert!(
        human.status.success(),
        "human --timings failed: {}",
        String::from_utf8_lossy(&human.stderr)
    );
    let human_out = String::from_utf8_lossy(&human.stdout);
    for expected in [
        "mio run --timings 报告",
        "(cli):",
        "(build):",
        "(link): merged -> build",
        "(package): merged -> flash",
        "(flash):",
        "(boot_to_first_output):",
        "Hello from RavomIO!",
    ] {
        assert!(
            human_out.contains(expected),
            "missing `{expected}` in:\n{human_out}"
        );
    }

    let json_out = mio(&proj)
        .env("PATH", format!("{}:/bin:/usr/bin", bin_dir.display()))
        .args(["run", "--timings", "--json"])
        .output()
        .unwrap();
    assert!(
        json_out.status.success(),
        "json --timings failed: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let val: serde_json::Value =
        serde_json::from_slice(&json_out.stdout).expect("run --timings --json must emit valid JSON");
    assert_eq!(val["schema_version"], 1);
    assert_eq!(val["command"], "run");
    assert_eq!(val["status"], "ok");
    assert_eq!(val["first_output_line"], "Hello from RavomIO!");

    let phases = val["phases"].as_array().unwrap();
    let find_phase = |name: &str| {
        phases
            .iter()
            .find(|p| p["name"] == name)
            .unwrap_or_else(|| panic!("missing phase {name}"))
    };
    assert_eq!(find_phase("build")["status"], "measured");
    assert_eq!(find_phase("link")["status"], "merged");
    assert_eq!(find_phase("link")["merged_into"], "build");
    assert!(find_phase("link").get("duration_ms").is_none());
    assert_eq!(find_phase("package")["status"], "merged");
    assert_eq!(find_phase("package")["merged_into"], "flash");
    assert!(find_phase("package").get("duration_ms").is_none());
    assert_eq!(find_phase("flash")["status"], "measured");
    assert_eq!(find_phase("boot_to_first_output")["status"], "measured");
}

#[cfg(unix)]
#[test]
fn run_timings_timeout_reports_timeout_without_zero_padding() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let bin_dir = d.path().join("fakebin");
    fs::create_dir(&bin_dir).unwrap();

    assert!(mio(d.path()).args(["new", "app"]).status().unwrap().success());
    let proj = d.path().join("app");
    let fake_elf = proj.join("target-elf-bin");
    fs::write(&fake_elf, b"\x7fELF").unwrap();

    let cargo_script = format!(
        "#!/bin/sh\nprintf '%s\\n' '{{\"reason\":\"compiler-artifact\",\"package_id\":\"app 0.1.0\",\"manifest_path\":\"/tmp/Cargo.toml\",\"target\":{{\"kind\":[\"bin\"],\"crate_types\":[\"bin\"],\"name\":\"app\",\"src_path\":\"/tmp/main.rs\",\"edition\":\"2024\",\"doc\":true,\"doctest\":false,\"test\":true}},\"profile\":{{\"opt_level\":\"0\",\"debuginfo\":2,\"debug_assertions\":true,\"overflow_checks\":true,\"test\":false}},\"features\":[],\"filenames\":[\"{elf}\"],\"executable\":\"{elf}\",\"fresh\":false}}'\n",
        elf = fake_elf.display()
    );
    let espflash_script = "\
#!/bin/sh
if [ \"$1\" = \"flash\" ]; then
  exit 0
fi
if [ \"$1\" = \"monitor\" ]; then
  echo 'Serial port: /dev/ttyUSB0'
  echo 'ESP-ROM:esp32c3-api1-20210207'
  sleep 5
  exit 0
fi
exit 1
";
    for (name, script) in [("cargo", cargo_script.as_str()), ("espflash", espflash_script)] {
        let p = bin_dir.join(name);
        fs::write(&p, script).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let out = mio(&proj)
        .env("PATH", format!("{}:/bin:/usr/bin", bin_dir.display()))
        .args(["run", "--timings", "--timings-timeout", "1", "--json"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let val: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("timeout --timings --json must emit valid JSON");
    assert_eq!(val["status"], "timeout");
    let boot = val["phases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "boot_to_first_output")
        .unwrap();
    assert_eq!(boot["status"], "timeout");
    assert!(boot.get("duration_ms").is_none());
}
