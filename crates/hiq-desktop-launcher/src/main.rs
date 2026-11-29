//! Windows launcher for the packaged HIQ desktop app.
//!
//! A Windows shortcut can start an executable but cannot carry the environment
//! block the process tree needs (`PI_BIN`, the Dima pipe and sidecar paths).
//! This launcher is that environment block. It mirrors the macOS
//! `Contents/MacOS/HIQ` shell launcher in `scripts/bundle-macos.sh`, then starts
//! the GPUI executable from the same install tree.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    if let Err(error) = run() {
        report(&error);
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let executable = env::current_exe().map_err(|error| format!("定位 HIQ.exe 失败：{error}"))?;
    let root = executable
        .parent()
        .ok_or_else(|| "HIQ.exe 没有所在目录".to_string())?;
    let app = root.join("bin").join(app_binary_name());
    if !app.is_file() {
        return Err(format!("找不到 HIQ 桌面程序：{}", app.display()));
    }

    let local = env::var_os("LOCALAPPDATA")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| "没有 LOCALAPPDATA/USERPROFILE，无法定位 HIQ 数据目录".to_string())?
        .join("HIQ");
    let dim_root = local.join("dima");
    let update_root = dim_root.join("updates");
    let resources = root.join("resources");
    let bin = root.join("bin");

    let packaged_dim = bin.join(executable_name("dimcode"));
    let managed_dim = update_root
        .join("current")
        .join("bin")
        .join(executable_name("dimcode"));
    let dim = if managed_dim.is_file() {
        managed_dim
    } else {
        packaged_dim
    };

    let pairs = [
        ("HIQ_HOME", local.to_string_lossy().into_owned()),
        ("PI_BIN", path(&bin.join(executable_name("dima-bridge")))),
        ("HIQ_DIM_BIN", path(&dim)),
        (
            "HIQ_DIM_MODEL_CONFIG",
            path(&resources.join("dima-models.json")),
        ),
        ("HIQ_DIM_ROOT", path(&dim_root)),
        ("HIQ_DIM_HOME", path(&dim_root.join("runtime"))),
        ("HIQ_DIM_SOCKET", r"\\.\pipe\hiq-dim".to_string()),
        ("HIQ_DIMA_UPDATE_ROOT", path(&update_root)),
        ("HIQ_DIM_PROVIDER", "magpie".to_string()),
        ("HIQ_DIM_MODEL", "auto/deepseek-v4.1-flash".to_string()),
        ("HIQ_DIM_RPC_TIMEOUT_SECS", "600".to_string()),
        ("PI_CODING_AGENT_DIR", path(&dim_root.join("agent"))),
        ("DIM_USER_AGENT", format!("hiq/{VERSION}")),
        (
            "HIQ_MEMORY_MCP",
            path(&bin.join(executable_name("hiq-memory-mcp"))),
        ),
        (
            "HIQ_TOOLS_MCP",
            path(&bin.join(executable_name("hiq-tools-mcp"))),
        ),
        (
            "HIQ_GATEWAY_BIN",
            path(&bin.join(executable_name("hiq-gateway"))),
        ),
        (
            "HIQ_EXTERNAL_RUNNER",
            path(&bin.join(executable_name("hiq-external-runner"))),
        ),
        (
            "HIQ_AGENT_DESKTOP_BIN",
            path(&bin.join(executable_name("agent-desktop"))),
        ),
        (
            "HIQ_XERJ_LAUNCHER",
            path(&bin.join(executable_name("hiq-xerj"))),
        ),
        ("HIQ_XERJ_BIN", path(&bin.join(executable_name("xerj")))),
        ("HIQ_XERJ_DATA_DIR", path(&local.join("xerj"))),
        ("HIQ_BEACON", path(&bin.join(executable_name("hiq-beacon")))),
        ("HIQ_BEACON_BIN", path(&bin.join(executable_name("beacon")))),
        (
            "HIQ_BEACON_HOOKS",
            path(&bin.join(executable_name("beacon-hooks"))),
        ),
        ("HIQ_BEACON_HOME", path(&local.join("beacon"))),
        (
            "HIQ_BEACON_LOG",
            path(&local.join("beacon").join("runtime.jsonl")),
        ),
        ("HIQ_RTK_BIN", path(&bin.join(executable_name("rtk")))),
        // HIQ's RTK integration is a bash exec-shell wrapper. Windows has no
        // bash, so the bridge must not claim it enabled. The upstream `rtk.exe`
        // stays packaged for future native filtering.
        ("HIQ_RTK_DISABLED", "1".to_string()),
    ];
    for (name, value) in pairs {
        env::set_var(name, value);
    }

    Command::new(&app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("启动 {} 失败：{error}", app.display()))?;
    Ok(())
}

fn path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn app_binary_name() -> &'static str {
    if cfg!(windows) {
        "HIQApp.exe"
    } else {
        "HIQApp"
    }
}

fn executable_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

#[cfg(windows)]
fn report(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
    let title: Vec<u16> = "HIQ 启动失败".encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn report(message: &str) {
    eprintln!("{message}");
}
