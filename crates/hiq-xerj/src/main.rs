//! Launch the upstream XERJ MCP server for a HIQ session.
//!
//! XERJ is a Rust search engine with its own MCP stdio server. `xerj mcp`
//! deliberately does not start the node (upstream `llms.txt`), so HIQ needs a
//! tiny process-boundary adapter: ensure a local node, then replace this
//! process with `xerj mcp`. Keeping the adapter separate means HIQ does not
//! fork XERJ's engine or copy its tool protocol.

use std::{
    env,
    fs::{self, OpenOptions},
    io::Write,
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const DEFAULT_PORT: u16 = 9399;
const START_TIMEOUT: Duration = Duration::from_secs(20);

fn main() {
    if let Err(error) = run() {
        eprintln!("[hiq-xerj] {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let xerj = locate_xerj()?;
    let data_dir = data_dir();
    fs::create_dir_all(&data_dir)
        .map_err(|error| format!("创建 XERJ 数据目录 {} 失败：{error}", data_dir.display()))?;
    let requested_port = env::var("HIQ_XERJ_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .unwrap_or(DEFAULT_PORT);
    let port = ensure_node(&xerj, &data_dir, requested_port)?;

    let url = format!("http://127.0.0.1:{port}");
    let mut command = Command::new(&xerj);
    command
        .arg("mcp")
        .env("XERJ_URL", &url)
        .env("XERJ_DATA_DIR", &data_dir)
        // HIQ never forwards telemetry or upstream field reports on behalf of
        // the user. XERJ's own opt-out covers both the node and MCP tools.
        .env("XERJ_DISABLE_FEEDBACK", "true")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = command.exec();
        Err(format!(
            "启动 {} mcp 失败（XERJ_URL={url}）：{error}",
            xerj.display()
        ))
    }

    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .map_err(|error| format!("启动 {} mcp 失败：{error}", xerj.display()))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("xerj mcp 退出：{status}"))
        }
    }
}

fn locate_xerj() -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Some(path) = env::var_os("HIQ_XERJ_BIN") {
        candidates.push(PathBuf::from(path));
    }
    if let Ok(executable) = env::current_exe() {
        if let Some(directory) = executable.parent() {
            let name = if cfg!(windows) { "xerj.exe" } else { "xerj" };
            candidates.push(directory.join(name));
            candidates.push(directory.join("../Resources/bin").join(name));
            candidates.push(directory.join("../../Resources/bin").join(name));
        }
    }
    if let Ok(cwd) = env::current_dir() {
        let name = if cfg!(windows) { "xerj.exe" } else { "xerj" };
        candidates.push(cwd.join("vendor/bin").join(name));
        candidates.push(cwd.join("plugins/hiq-xerj/bin").join(name));
    }
    candidates.push(
        data_dir()
            .join("bin")
            .join(if cfg!(windows) { "xerj.exe" } else { "xerj" }),
    );
    if let Some(paths) = env::var_os("PATH") {
        let name = if cfg!(windows) { "xerj.exe" } else { "xerj" };
        candidates.extend(env::split_paths(&paths).map(|directory| directory.join(name)));
    }
    candidates
        .into_iter()
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| {
            "找不到 xerj。运行 scripts/fetch-xerj.sh，或设置 HIQ_XERJ_BIN 指向上游二进制。"
                .to_string()
        })
}

fn data_dir() -> PathBuf {
    if let Some(path) = env::var_os("HIQ_XERJ_DATA_DIR") {
        return PathBuf::from(path);
    }
    if let Some(root) = env::var_os("HIQ_DIM_ROOT").map(PathBuf::from) {
        if let Some(parent) = root.parent() {
            return parent.join("xerj");
        }
    }
    if let Some(home) = env::var_os("HIQ_HOME").map(PathBuf::from) {
        return home.join("xerj");
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        hiq_capabilities::user_home()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library/Application Support/HIQ/xerj")
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        hiq_capabilities::hiq_home().join("xerj")
    }
}

fn ensure_node(xerj: &Path, data_dir: &Path, requested_port: u16) -> Result<u16, String> {
    let lock = data_dir.join("node.lock");
    for attempt in 0..2 {
        if let Some(port) = running_node_port(data_dir) {
            return Ok(port);
        }
        match OpenOptions::new().create_new(true).write(true).open(&lock) {
            Ok(mut file) => {
                let _ = writeln!(file, "{}", std::process::id());
                let result = start_node(xerj, data_dir, requested_port);
                let _ = fs::remove_file(&lock);
                return result;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                match wait_for_launched_node(data_dir, requested_port, START_TIMEOUT) {
                    Ok(port) => return Ok(port),
                    // A previous launcher can die after creating the lock but
                    // before the node listens. Reclaim it once instead of
                    // leaving every later session blocked for 20 seconds.
                    Err(()) if attempt == 0 => {
                        let _ = fs::remove_file(&lock);
                    }
                    Err(()) => {
                        return Err(format!(
                            "另一个 HIQ 会话正在启动 XERJ，但端口在 {} 秒内没有就绪",
                            START_TIMEOUT.as_secs()
                        ));
                    }
                }
            }
            Err(error) => return Err(format!("创建 XERJ 启动锁 {} 失败：{error}", lock.display())),
        }
    }
    Err("XERJ 节点无法启动".to_string())
}

fn start_node(xerj: &Path, data_dir: &Path, requested_port: u16) -> Result<u16, String> {
    let port = choose_port(requested_port)?;
    let log_path = data_dir.join("node.log");
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|error| format!("打开 XERJ 日志 {} 失败：{error}", log_path.display()))?;
    let stderr = log
        .try_clone()
        .map_err(|error| format!("复制 XERJ 日志句柄失败：{error}"))?;
    // `--detach` is upstream's supported service mode: it returns once the
    // node serves and leaves the process owned by launchd rather than by this
    // MCP connection. A node parented to a short-lived stdio server disappears
    // when the client disconnects, which would make every session cold-start.
    let status = Command::new(xerj)
        .args(["--insecure", "--detach", "--data-dir"])
        .arg(data_dir)
        .args(["--port", &port.to_string(), "--auto-port"])
        .env("XERJ_DATA_DIR", data_dir)
        .env("XERJ_DISABLE_FEEDBACK", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(stderr))
        .status()
        .map_err(|error| format!("启动 XERJ 节点 {} 失败：{error}", xerj.display()))?;
    if !status.success() {
        let tail = log_tail(&log_path);
        return Err(format!(
            "XERJ 节点启动命令退出：{status}。日志 {}：\n{tail}",
            log_path.display()
        ));
    }
    wait_for_launched_node(data_dir, port, START_TIMEOUT).map_err(|()| {
        let tail = log_tail(&log_path);
        format!(
            "XERJ 节点在 {} 秒内未就绪。日志 {}：\n{tail}",
            START_TIMEOUT.as_secs(),
            log_path.display()
        )
    })
}

/// XERJ binds BASE, BASE+1 and BASE+2. `--auto-port` only advances after a
/// bind failure, and in practice a conflict on BASE+1 still aborts startup, so
/// HIQ probes the full three-port window before handing the base to upstream.
fn choose_port(requested_port: u16) -> Result<u16, String> {
    let last = requested_port.saturating_add(200).min(65533);
    for port in requested_port..=last {
        if (0..3).all(|offset| port_is_free(port + offset)) {
            return Ok(port);
        }
    }
    Err(format!(
        "找不到连续三个空闲端口（从 {requested_port} 开始尝试到 {last}）"
    ))
}

fn port_is_free(port: u16) -> bool {
    TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port))).is_ok()
}

fn wait_for_launched_node(
    data_dir: &Path,
    requested_port: u16,
    timeout: Duration,
) -> Result<u16, ()> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(port) = running_node_port(data_dir) {
            return Ok(port);
        }
        if node_is_up(requested_port) {
            return Ok(requested_port);
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(())
}

fn running_node_port(data_dir: &Path) -> Option<u16> {
    let text = fs::read_to_string(data_dir.join("node.launch.json")).ok()?;
    let document: serde_json::Value = serde_json::from_str(&text).ok()?;
    let port = document.get("port")?.as_u64()?;
    let port = u16::try_from(port).ok()?;
    node_is_up(port).then_some(port)
}

fn node_is_up(port: u16) -> bool {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok()
}

fn log_tail(path: &Path) -> String {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => return format!("<读取日志 {} 失败：{error}>", path.display()),
    };
    let mut start = text.len().saturating_sub(4_000);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_prefers_the_explicit_override() {
        let previous = env::var_os("HIQ_XERJ_DATA_DIR");
        env::set_var("HIQ_XERJ_DATA_DIR", "/tmp/hiq-xerj-test");
        assert_eq!(data_dir(), PathBuf::from("/tmp/hiq-xerj-test"));
        match previous {
            Some(value) => env::set_var("HIQ_XERJ_DATA_DIR", value),
            None => env::remove_var("HIQ_XERJ_DATA_DIR"),
        }
    }

    #[test]
    fn node_probe_rejects_a_closed_loopback_port() {
        assert!(!node_is_up(1));
    }
}
