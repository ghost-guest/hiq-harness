//! Transparent execution-shell wrapper for Dima + RTK.
//!
//! Dima's `exec` builds `shell -lc <script>` (`host_platform.rs`), and its
//! `exec-shell.json` only accepts a path whose basename is one of
//! `bash/zsh/sh/dash/ksh`. HIQ therefore installs this binary as
//! `Contents/Resources/bin/hiq-shell/bash` and points Dima at it.
//!
//! The rewrite protocol is copied from RTK's Pi extension
//! (`hooks/pi/rtk.ts`): run `rtk rewrite -- <script>`, accept exit 0 or 3,
//! and treat every other outcome as a pass-through. RTK itself is Rust and
//! Apache-2.0; HIQ ships the `rtk-oss` edition so no BUSL engine is linked.
//!
//! This file is only a process-boundary adapter. It never writes RTK output
//! into the system prompt or tool definitions, so the model's stable prefix
//! (`P`) is unchanged; only the current tool result (`d`) can shrink.

use std::{
    env,
    ffi::OsString,
    fs,
    io::Read as _,
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const REWRITE_TIMEOUT: Duration = Duration::from_secs(2);
const ACTIVE_ENV: &str = "HIQ_RTK_SHELL_ACTIVE";
const DISABLED_ENV: &str = "HIQ_RTK_DISABLED";

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let real_bash = match locate_real_bash() {
        Some(path) => path,
        None => {
            eprintln!("[hiq-rtk-shell] no real bash found");
            process::exit(127);
        }
    };

    let mut args = args;
    if let Some(index) = script_arg_index(&args) {
        if let Some(script) = args[index].to_str() {
            if let Some(rewritten) = rewrite(script) {
                args[index] = OsString::from(rewritten);
            }
        }
    }

    let mut command = Command::new(&real_bash);
    command
        .args(&args)
        .env(ACTIVE_ENV, "1")
        .env("RTK_TELEMETRY_DISABLED", "1")
        .env("HIQ_REAL_BASH", &real_bash);
    if let Some(rtk) = locate_rtk() {
        command.env("HIQ_RTK_BIN", &rtk);
        if let Some(path) = rtk_path(&rtk) {
            command.env("PATH", path);
        }
    }
    for (key, value) in rtk_data_env() {
        command.env(key, value);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let error = command.exec();
        eprintln!(
            "[hiq-rtk-shell] exec {} failed: {error}",
            real_bash.display()
        );
        process::exit(127);
    }

    #[cfg(not(unix))]
    {
        match command.status() {
            Ok(status) => process::exit(status.code().unwrap_or(1)),
            Err(error) => {
                eprintln!(
                    "[hiq-rtk-shell] spawn {} failed: {error}",
                    real_bash.display()
                );
                process::exit(127);
            }
        }
    }
}

/// Return the argv index holding the script passed to `-c` or a combined
/// short-option form such as `-lc`. `-i` disables rewriting: an interactive
/// shell must not have its startup semantics changed.
fn script_arg_index(args: &[OsString]) -> Option<usize> {
    let mut interactive = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].to_str()?;
        if arg == "--" {
            return None;
        }
        if arg == "-" || !arg.starts_with('-') {
            return None;
        }
        if arg.starts_with("--") {
            index += 1;
            continue;
        }
        let flags = &arg[1..];
        if flags.contains('i') {
            interactive = true;
        }
        if flags.contains('c') {
            if interactive || index + 1 >= args.len() {
                return None;
            }
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

fn rewrite(script: &str) -> Option<String> {
    if env::var_os(ACTIVE_ENV).is_some()
        || env::var_os(DISABLED_ENV).is_some_and(|value| value == "1")
        || env::var_os("RTK_DISABLED").is_some_and(|value| value == "1")
    {
        return None;
    }
    let trimmed = script.trim();
    if trimmed.is_empty() || trimmed.starts_with("rtk ") || trimmed == "rtk" {
        return None;
    }

    let rtk = locate_rtk()?;
    let data = rtk_data_dir();
    prepare_data_dirs(&data);

    let mut command = Command::new(&rtk);
    command
        .arg("rewrite")
        .arg("--")
        .arg(script)
        .env("RTK_TELEMETRY_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (key, value) in rtk_data_env() {
        command.env(key, value);
    }
    let mut child = command.spawn().ok()?;

    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut buffer = String::new();
        let _ = stdout.read_to_string(&mut buffer);
        buffer
    });
    let deadline = Instant::now() + REWRITE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = match reader.join() {
                    Ok(output) => output,
                    Err(_) => return None,
                };
                if !status.success() && status.code() != Some(3) {
                    return None;
                }
                let rewritten = output.trim();
                if rewritten.is_empty() || rewritten == trimmed {
                    return None;
                }
                return Some(rewritten.to_string());
            }
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Ok(None) | Err(_) => {
                if let Err(error) = child.kill() {
                    eprintln!("[hiq-rtk-shell] kill rewrite failed: {error}");
                }
                if let Err(error) = child.wait() {
                    eprintln!("[hiq-rtk-shell] wait rewrite failed: {error}");
                }
                if let Err(error) = reader.join() {
                    eprintln!("[hiq-rtk-shell] rewrite reader panicked: {error:?}");
                }
                return None;
            }
        }
    }
}

fn locate_real_bash() -> Option<PathBuf> {
    if let Some(path) = env::var_os("HIQ_REAL_BASH").map(PathBuf::from) {
        if executable(&path) && !is_self(&path) {
            return Some(path);
        }
    }
    for path in ["/bin/bash", "/usr/local/bin/bash", "/opt/homebrew/bin/bash"] {
        let path = PathBuf::from(path);
        if executable(&path) && !is_self(&path) {
            return Some(path);
        }
    }
    let paths = env::var_os("PATH")?;
    env::split_paths(&paths)
        .map(|directory| directory.join("bash"))
        .find(|path| executable(path) && !is_self(path))
}

fn locate_rtk() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = env::var_os("HIQ_RTK_BIN") {
        candidates.push(PathBuf::from(path));
    }
    if let Ok(executable) = env::current_exe() {
        if let Some(directory) = executable.parent() {
            candidates.push(directory.join("rtk"));
            if let Some(parent) = directory.parent() {
                candidates.push(parent.join("rtk"));
            }
        }
    }
    if let Some(paths) = env::var_os("PATH") {
        candidates.extend(env::split_paths(&paths).map(|directory| directory.join("rtk")));
    }
    candidates.into_iter().find(|path| executable(path))
}

fn rtk_data_dir() -> PathBuf {
    if let Some(path) = env::var_os("HIQ_RTK_DATA_DIR") {
        return PathBuf::from(path);
    }
    if let Some(root) = env::var_os("HIQ_DIM_ROOT").map(PathBuf::from) {
        if let Some(parent) = root.parent() {
            return parent.join("rtk");
        }
    }
    if let Some(home) = env::var_os("HIQ_HOME").map(PathBuf::from) {
        return home.join("rtk");
    }
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library/Application Support/HIQ/rtk")
}

fn rtk_data_env() -> Vec<(&'static str, OsString)> {
    let data = rtk_data_dir();
    prepare_data_dirs(&data);
    let mut values = Vec::new();
    for (key, path) in [
        ("RTK_CONFIG_DIR", data.join("config")),
        ("RTK_DB_PATH", data.join("history.db")),
        ("RTK_TEE_DIR", data.join("tee")),
        ("RTK_RECALL_DB", data.join("recall.db")),
    ] {
        if env::var_os(key).is_none() {
            values.push((key, path.into_os_string()));
        }
    }
    values
}

fn prepare_data_dirs(data: &Path) {
    let _ = fs::create_dir_all(data.join("config"));
    let _ = fs::create_dir_all(data.join("tee"));
}

fn rtk_path(rtk: &Path) -> Option<OsString> {
    let directory = rtk.parent()?.to_path_buf();
    let mut paths = vec![directory];
    if let Some(existing) = env::var_os("PATH") {
        for path in env::split_paths(&existing) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    env::join_paths(paths).ok()
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn is_self(path: &Path) -> bool {
    let Ok(current) = env::current_exe() else {
        return false;
    };
    if path == current {
        return true;
    }
    match (path.canonicalize(), current.canonicalize()) {
        (Ok(path), Ok(current)) => path == current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn finds_c_script() {
        assert_eq!(script_arg_index(&args(&["-c", "git status"])), Some(1));
        assert_eq!(script_arg_index(&args(&["-lc", "git status"])), Some(1));
        assert_eq!(script_arg_index(&args(&["-cl", "git status"])), Some(1));
        assert_eq!(
            script_arg_index(&args(&["-l", "-c", "git status"])),
            Some(2)
        );
    }

    #[test]
    fn interactive_shell_is_not_rewritten() {
        assert_eq!(script_arg_index(&args(&["-i", "-c", "git status"])), None);
        assert_eq!(script_arg_index(&args(&["-ic", "git status"])), None);
    }

    #[test]
    fn non_script_invocations_pass_through() {
        assert_eq!(script_arg_index(&args(&["--version"])), None);
        assert_eq!(script_arg_index(&args(&["-l"])), None);
        assert_eq!(script_arg_index(&args(&["-c"])), None);
        assert_eq!(script_arg_index(&args(&["--", "-c", "git status"])), None);
    }
}
