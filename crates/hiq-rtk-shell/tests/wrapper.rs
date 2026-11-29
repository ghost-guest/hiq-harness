use std::{
    fs,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "hiq-rtk-shell-{name}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fake_rtk(directory: &Path, body: &str) -> PathBuf {
    let path = directory.join("rtk");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write fake rtk");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod fake rtk");
    path
}

fn run_wrapper(rtk: &Path, script: &str, extra_env: &[(&str, &str)]) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hiq-rtk-shell"));
    command
        .arg("-lc")
        .arg(script)
        .env("HIQ_RTK_BIN", rtk)
        .env("HIQ_REAL_BASH", "/bin/bash")
        .env("HIQ_RTK_DATA_DIR", rtk.parent().expect("rtk parent"))
        .env_remove("HIQ_RTK_SHELL_ACTIVE")
        .env_remove("HIQ_RTK_DISABLED")
        .env_remove("RTK_DISABLED");
    for (key, value) in extra_env {
        command.env(key, value);
    }
    let output = command.output().expect("run wrapper");
    assert!(
        output.status.success(),
        "wrapper failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

#[test]
fn rewrites_when_rtk_returns_zero() {
    let temp = TempDir::new("rewrite");
    let rtk = fake_rtk(temp.path(), r#"printf '%s\n' 'printf "rewritten\\n"'"#);
    let output = run_wrapper(&rtk, r#"printf 'original\n'"#, &[]);
    assert_eq!(output, "rewritten\n");
}

#[test]
fn passes_through_when_rtk_declines() {
    let temp = TempDir::new("decline");
    let rtk = fake_rtk(temp.path(), "exit 1");
    let output = run_wrapper(&rtk, r#"printf 'original\n'"#, &[]);
    assert_eq!(output, "original\n");
}

#[test]
fn disabled_env_passes_through() {
    let temp = TempDir::new("disabled");
    let rtk = fake_rtk(temp.path(), r#"printf '%s\n' 'printf "rewritten\\n"'"#);
    let output = run_wrapper(&rtk, r#"printf 'original\n'"#, &[("HIQ_RTK_DISABLED", "1")]);
    assert_eq!(output, "original\n");
}

#[test]
fn recursion_marker_passes_through() {
    let temp = TempDir::new("recursive");
    let rtk = fake_rtk(temp.path(), r#"printf '%s\n' 'printf "rewritten\\n"'"#);
    let output = run_wrapper(
        &rtk,
        r#"printf 'original\n'"#,
        &[("HIQ_RTK_SHELL_ACTIVE", "1")],
    );
    assert_eq!(output, "original\n");
}
