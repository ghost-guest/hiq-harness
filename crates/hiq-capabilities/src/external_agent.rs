//! External coding-agent adapters.
//!
//! HIQ treats another coding agent as a collaboration member, never as a
//! model. The protocol boundary is a child process; the first implementation
//! uses each agent's verified non-interactive CLI mode:
//!
//! - Codex: `codex exec --json` (OpenAI Codex CLI)
//! - Claude Code: `claude -p --output-format json`
//! - Pi: `pi --print --mode json`
//! - OpenCode: `opencode run --format json`
//!
//! ACP is the preferred long-term protocol, but these CLIs are the adapters
//! that are installed and usable today. The task model deliberately keeps the
//! process id and log files so the UI can reconnect after a restart.

use std::{
    collections::HashSet,
    env, fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{hide_console, hiq_home};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentKind {
    Codex,
    Claude,
    Pi,
    OpenCode,
}

impl AgentKind {
    pub const ALL: [Self; 4] = [Self::Codex, Self::Claude, Self::Pi, Self::OpenCode];

    pub fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Pi => "pi",
            Self::OpenCode => "opencode",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Pi => "Pi",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn binary(self) -> &'static str {
        self.id()
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.id() == value.trim().to_ascii_lowercase())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPermission {
    ReadOnly,
    WorkspaceWrite,
    FullAccess,
}

impl AgentPermission {
    pub fn from_access_mode(mode: &str) -> Self {
        match mode {
            "full-access" => Self::FullAccess,
            "auto-accept-edits" => Self::WorkspaceWrite,
            _ => Self::ReadOnly,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAvailability {
    pub id: &'static str,
    pub label: &'static str,
    pub binary: &'static str,
    pub available: bool,
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalTask {
    pub id: String,
    pub agent: AgentKind,
    pub cwd: PathBuf,
    pub prompt_preview: String,
    pub pid: u32,
    /// Tasks created before the runner was split out have no `runnerPid`.
    /// Without the default they fail to reload after an upgrade, and a zero
    /// pid must never be probed: `kill -0 0` addresses this process group and
    /// always succeeds, which would pin the task to `running` forever.
    #[serde(default)]
    pub runner_pid: u32,
    pub started_at: u64,
    pub log_path: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalTaskStatus {
    pub task: ExternalTask,
    pub state: &'static str,
    pub exit_code: Option<i32>,
    pub output_tail: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExitRecord {
    code: Option<i32>,
    #[serde(default)]
    signal: Option<i32>,
    at: u64,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RunSpec {
    #[serde(alias = "binary")]
    program: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    task_dir: PathBuf,
    stdout: PathBuf,
    stderr: PathBuf,
}

#[derive(Debug, Error)]
pub enum ExternalAgentError {
    #[error("未知外部 Agent：{0}")]
    UnknownAgent(String),
    #[error("{agent} 未安装或不在 PATH 中")]
    NotInstalled { agent: &'static str },
    #[error("找不到 hiq-external-runner；重新打包 HIQ 或设置 HIQ_EXTERNAL_RUNNER")]
    RunnerUnavailable,
    #[error("工作目录不存在：{0}")]
    MissingWorkspace(String),
    #[error("任务提示词不能为空")]
    EmptyPrompt,
    #[error("找不到任务 {0}")]
    TaskNotFound(String),
    #[error("启动 {agent} 失败：{source}")]
    Spawn {
        agent: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("读写外部 Agent 状态失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("外部 Agent 状态格式无效：{0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct ExternalAgentStore {
    home: PathBuf,
}

impl ExternalAgentStore {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    pub fn from_env() -> Self {
        Self::new(hiq_home())
    }

    pub fn root(&self) -> PathBuf {
        self.home.join("external-agents")
    }

    pub fn list(&self) -> Vec<AgentAvailability> {
        AgentKind::ALL
            .into_iter()
            .map(|agent| {
                let path = find_binary(agent.binary());
                AgentAvailability {
                    id: agent.id(),
                    label: agent.label(),
                    binary: agent.binary(),
                    available: path.is_some(),
                    path,
                }
            })
            .collect()
    }

    pub fn start(
        &self,
        agent: AgentKind,
        cwd: &Path,
        prompt: &str,
        permission: AgentPermission,
    ) -> Result<ExternalTask, ExternalAgentError> {
        if !cwd.is_dir() {
            return Err(ExternalAgentError::MissingWorkspace(
                cwd.display().to_string(),
            ));
        }
        if prompt.trim().is_empty() {
            return Err(ExternalAgentError::EmptyPrompt);
        }
        let binary = find_binary(agent.binary()).ok_or(ExternalAgentError::NotInstalled {
            agent: agent.label(),
        })?;
        let runner = find_runner_binary().ok_or(ExternalAgentError::RunnerUnavailable)?;
        let id = task_id();
        let task_dir = self.root().join(&id);
        fs::create_dir_all(&task_dir)?;
        let log_path = task_dir.join("stream.log");
        let stderr_path = task_dir.join("stderr.log");
        let runner_log = task_dir.join("runner.log");
        let spec_path = task_dir.join("run.json");
        let command = adapter_command(agent, &binary, cwd, prompt, permission);
        let program = PathBuf::from(command.get_program());
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        write_private_json(
            &spec_path,
            &RunSpec {
                program,
                args,
                cwd: cwd.to_path_buf(),
                task_dir: task_dir.clone(),
                stdout: log_path.clone(),
                stderr: stderr_path.clone(),
            },
        )?;
        let mut runner_command = Command::new(runner);
        runner_command
            .arg(&spec_path)
            .stdin(Stdio::null())
            .stdout(Stdio::from(
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&runner_log)?,
            ))
            .stderr(Stdio::from(
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(task_dir.join("runner.stderr.log"))?,
            ));
        hide_console(&mut runner_command);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            // A separate group keeps the runner alive if the bridge/sidecar
            // that launched it is replaced during an app self-update.
            runner_command.process_group(0);
        }
        let mut runner_child =
            runner_command
                .spawn()
                .map_err(|source| ExternalAgentError::Spawn {
                    agent: agent.label(),
                    source,
                })?;
        let runner_pid = runner_child.id();
        // Reap the runner if it finishes while the caller is still alive. If
        // the caller exits first the runner is reparented and continues.
        thread::spawn(move || {
            let _ = runner_child.wait();
        });
        let pid = wait_for_agent_pid(&task_dir, Duration::from_secs(5))?;
        let task = ExternalTask {
            id: id.clone(),
            agent,
            cwd: cwd.to_path_buf(),
            prompt_preview: prompt.chars().take(180).collect(),
            pid,
            runner_pid,
            started_at: now_secs(),
            log_path: log_path.clone(),
        };
        write_json(&task_dir.join("task.json"), &task)?;
        Ok(task)
    }

    pub fn status(&self, id: &str) -> Result<ExternalTaskStatus, ExternalAgentError> {
        let task = self.task(id)?;
        let task_dir = self.task_dir(id);
        let exit_path = task_dir.join("exit.json");
        let exit = read_json::<ExitRecord>(&exit_path).ok();
        let state = if let Some(exit) = exit.as_ref() {
            if exit.error.is_some() {
                "failed"
            } else if exit.code == Some(0) {
                "completed"
            } else {
                "failed"
            }
        } else if process_alive(task.pid) {
            "running"
        } else if task.runner_pid != 0 && process_alive(task.runner_pid) {
            "running"
        } else {
            // The runner may have been killed before it could record an exit.
            // Treating that as unknown makes the UI poll forever; a missing
            // waiter is a failed task, with the log still available.
            "failed"
        };
        Ok(ExternalTaskStatus {
            task,
            state,
            exit_code: exit.and_then(|exit| exit.code),
            output_tail: read_tail(&task_dir.join("stream.log"), 64 * 1024).unwrap_or_default(),
        })
    }

    pub fn read(&self, id: &str, max_bytes: usize) -> Result<String, ExternalAgentError> {
        let task = self.task(id)?;
        let _ = task;
        Ok(read_tail(&self.task_dir(id).join("stream.log"), max_bytes)?)
    }

    pub fn cancel(&self, id: &str) -> Result<(), ExternalAgentError> {
        let task = self.task(id)?;
        if process_alive(task.pid) {
            signal_group(task.pid, "TERM");
            for _ in 0..20 {
                if !process_alive(task.pid) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            if process_alive(task.pid) {
                signal_group(task.pid, "KILL");
            }
        }
        for _ in 0..20 {
            if !process_alive(task.runner_pid) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        if process_alive(task.runner_pid) {
            signal_group(task.runner_pid, "KILL");
        }
        if !self.task_dir(&task.id).join("exit.json").is_file() {
            let _ = write_private_json(
                &self.task_dir(&task.id).join("exit.json"),
                &ExitRecord {
                    code: None,
                    signal: Some(15),
                    at: now_secs(),
                    error: Some("cancelled".into()),
                },
            );
        }
        Ok(())
    }

    pub fn list_tasks(&self) -> Vec<ExternalTask> {
        let Ok(entries) = fs::read_dir(self.root()) else {
            return Vec::new();
        };
        let mut tasks = entries
            .flatten()
            .filter_map(|entry| self.task(entry.file_name().to_str()?).ok())
            .collect::<Vec<_>>();
        tasks.sort_by_key(|task| std::cmp::Reverse(task.started_at));
        tasks
    }

    fn task(&self, id: &str) -> Result<ExternalTask, ExternalAgentError> {
        if id.is_empty()
            || id
                .chars()
                .any(|ch| !(ch.is_ascii_alphanumeric() || ch == '-'))
        {
            return Err(ExternalAgentError::TaskNotFound(id.to_string()));
        }
        read_json(&self.task_dir(id).join("task.json"))
            .map_err(|_| ExternalAgentError::TaskNotFound(id.to_string()))
    }

    fn task_dir(&self, id: &str) -> PathBuf {
        self.root().join(id)
    }
}

impl Default for ExternalAgentStore {
    fn default() -> Self {
        Self::from_env()
    }
}

fn adapter_command(
    agent: AgentKind,
    binary: &Path,
    cwd: &Path,
    prompt: &str,
    permission: AgentPermission,
) -> Command {
    let mut command = launch_command(binary);
    command.current_dir(cwd);
    command.args(adapter_args(agent, cwd, prompt, permission));
    command
}

/// Run `.cmd`/`.bat` shims directly: Rust's Windows `Command` routes those
/// through the command interpreter. PowerShell is not executable that way, so
/// a `.ps1`-only install is handed to `powershell.exe -File` explicitly.
fn launch_command(binary: &Path) -> Command {
    #[cfg(windows)]
    if binary
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("ps1"))
    {
        let mut command = Command::new("powershell.exe");
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ]);
        command.arg(binary);
        return command;
    }
    Command::new(binary)
}

fn adapter_args(
    agent: AgentKind,
    cwd: &Path,
    prompt: &str,
    permission: AgentPermission,
) -> Vec<String> {
    let mut args = Vec::new();
    match agent {
        AgentKind::Codex => {
            args.extend(
                ["exec", "--json", "--skip-git-repo-check", "--cd"]
                    .into_iter()
                    .map(str::to_string),
            );
            args.push(cwd.to_string_lossy().into_owned());
            args.push("--sandbox".to_string());
            args.push(
                match permission {
                    AgentPermission::ReadOnly => "read-only",
                    AgentPermission::WorkspaceWrite => "workspace-write",
                    AgentPermission::FullAccess => "danger-full-access",
                }
                .to_string(),
            );
            args.push(prompt.to_string());
        }
        AgentKind::Claude => {
            args.extend(
                [
                    "-p",
                    "--output-format",
                    "json",
                    "--permission-prompts",
                    "none",
                ]
                .into_iter()
                .map(str::to_string),
            );
            args.push("--permission-mode".to_string());
            args.push(
                match permission {
                    AgentPermission::ReadOnly => "plan",
                    AgentPermission::WorkspaceWrite => "acceptEdits",
                    AgentPermission::FullAccess => "bypassPermissions",
                }
                .to_string(),
            );
            args.push(prompt.to_string());
        }
        AgentKind::Pi => {
            args.extend(
                ["--print", "--mode", "json", "--no-session"]
                    .into_iter()
                    .map(str::to_string),
            );
            if permission == AgentPermission::ReadOnly {
                args.push("--no-tools".to_string());
            }
            args.push(prompt.to_string());
        }
        AgentKind::OpenCode => {
            args.extend(
                ["run", "--format", "json", "--dir"]
                    .into_iter()
                    .map(str::to_string),
            );
            args.push(cwd.to_string_lossy().into_owned());
            if permission != AgentPermission::ReadOnly {
                args.push("--auto".to_string());
            }
            args.push(prompt.to_string());
        }
    }
    args
}

fn find_binary(name: &str) -> Option<PathBuf> {
    find_binary_in_dirs(&search_dirs(), name, cfg!(windows))
}

fn find_binary_in_dirs(dirs: &[PathBuf], name: &str, windows: bool) -> Option<PathBuf> {
    for filename in binary_file_names(name, windows) {
        for directory in dirs {
            let candidate = directory.join(&filename);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn binary_file_names(name: &str, windows: bool) -> Vec<String> {
    if windows {
        ["exe", "cmd", "bat", "ps1"]
            .into_iter()
            .map(|extension| format!("{name}.{extension}"))
            .collect()
    } else {
        vec![name.to_string()]
    }
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path));
    }
    #[cfg(windows)]
    {
        let app_data = env::var_os("APPDATA").map(PathBuf::from);
        let local_data = env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let program_data = env::var_os("PROGRAMDATA").map(PathBuf::from);
        if let Some(app_data) = app_data {
            dirs.push(app_data.join("npm"));
        }
        if let Some(local_data) = local_data {
            dirs.push(local_data.join("Programs"));
            dirs.push(local_data.join("Microsoft").join("WinGet").join("Links"));
            if let Ok(entries) = fs::read_dir(local_data.join("Programs")) {
                dirs.extend(
                    entries
                        .flatten()
                        .map(|entry| entry.path())
                        .filter(|path| path.is_dir()),
                );
            }
        }
        if let Some(program_data) = program_data {
            dirs.push(program_data.join("chocolatey").join("bin"));
        }
        if let Some(home) = crate::user_home() {
            dirs.extend([
                home.join(".pi").join("agent").join("bin"),
                home.join(".local").join("bin"),
                home.join(".volta").join("bin"),
                home.join(".bun").join("bin"),
            ]);
        }
    }
    let mut seen = HashSet::new();
    dirs.retain(|dir| {
        let key = if cfg!(windows) {
            dir.to_string_lossy().to_ascii_lowercase()
        } else {
            dir.to_string_lossy().into_owned()
        };
        seen.insert(key)
    });
    dirs
}

fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        let filter = format!("PID eq {pid}");
        Command::new("tasklist")
            .args(["/FI", &filter, "/FO", "CSV", "/NH"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .output()
            .is_ok_and(|output| {
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains(&pid.to_string())
            })
    }
}

fn signal_group(pid: u32, signal: &str) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        let group = format!("-{pid}");
        let direct = pid.to_string();
        let _ = Command::new("/bin/kill")
            .args([format!("-{signal}"), group])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("/bin/kill")
            .args([format!("-{signal}"), direct])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let mut command = Command::new("taskkill");
        command.args(["/PID", &pid.to_string(), "/T"]);
        if signal == "KILL" {
            command.arg("/F");
        }
        hide_console(&mut command);
        let _ = command.stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

fn wait_for_agent_pid(task_dir: &Path, timeout: Duration) -> Result<u32, ExternalAgentError> {
    let pid_path = task_dir.join("agent.pid");
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Ok(text) = fs::read_to_string(&pid_path) {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(pid) = value.get("pid").and_then(serde_json::Value::as_u64) {
                    return Ok(pid as u32);
                }
            }
        }
        if let Ok(text) = fs::read_to_string(task_dir.join("exit.json")) {
            if let Ok(exit) = serde_json::from_str::<ExitRecord>(&text) {
                let detail = exit
                    .error
                    .unwrap_or_else(|| "agent exited before HIQ could record its pid".into());
                return Err(ExternalAgentError::Io(std::io::Error::other(detail)));
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err(ExternalAgentError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!(
                    "external agent did not start within {}s; see {}",
                    timeout.as_secs(),
                    task_dir.join("runner.stderr.log").display()
                ),
            )));
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn find_runner_binary() -> Option<PathBuf> {
    if let Some(path) = env::var_os("HIQ_EXTERNAL_RUNNER").map(PathBuf::from) {
        return path.is_file().then_some(path);
    }
    let executable = env::current_exe().ok()?;
    let directory = executable.parent()?;
    let name = if cfg!(windows) {
        "hiq-external-runner.exe"
    } else {
        "hiq-external-runner"
    };
    for candidate in [
        directory.join(name),
        directory.join("../Resources/bin").join(name),
        directory.join("../../Resources/bin").join(name),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
    })
}

fn task_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("task-{nanos:x}")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), std::io::Error> {
    write_private_json(path, value)
}

fn write_private_json(path: &Path, value: &impl Serialize) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    let mut file = fs::File::create(&temporary)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    serde_json::to_writer_pretty(&mut file, value).map_err(std::io::Error::other)?;
    file.write_all(b"\n")?;
    fs::rename(temporary, path)?;
    Ok(())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, std::io::Error> {
    let text = fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(std::io::Error::other)
}

fn read_tail(path: &Path, max_bytes: usize) -> Result<String, std::io::Error> {
    let mut bytes = fs::read(path)?;
    if bytes.len() > max_bytes {
        bytes.drain(..bytes.len() - max_bytes);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_supported_agent_ids() {
        for agent in AgentKind::ALL {
            assert_eq!(AgentKind::parse(agent.id()), Some(agent));
        }
        assert_eq!(AgentKind::parse("unknown"), None);
    }

    #[test]
    fn access_modes_map_to_read_only_workspace_or_full() {
        assert_eq!(
            AgentPermission::from_access_mode("supervised"),
            AgentPermission::ReadOnly
        );
        assert_eq!(
            AgentPermission::from_access_mode("auto-accept-edits"),
            AgentPermission::WorkspaceWrite
        );
        assert_eq!(
            AgentPermission::from_access_mode("full-access"),
            AgentPermission::FullAccess
        );
    }

    #[test]
    fn task_ids_cannot_escape_the_store() {
        let store = ExternalAgentStore::new(std::env::temp_dir().join("hiq-agent-test"));
        assert!(matches!(
            store.task("../escape"),
            Err(ExternalAgentError::TaskNotFound(_))
        ));
    }

    #[test]
    fn legacy_task_without_runner_pid_reloads_and_finishes() {
        let home = std::env::temp_dir().join(format!("hiq-agent-legacy-{}", std::process::id()));
        let task_dir = home.join("external-agents").join("task-legacy");
        fs::create_dir_all(&task_dir).unwrap();
        fs::write(
            task_dir.join("task.json"),
            r#"{
  "id": "task-legacy",
  "agent": "codex",
  "cwd": "/tmp",
  "promptPreview": "old task",
  "pid": 999999,
  "startedAt": 1,
  "logPath": "/tmp/stream.log"
}"#,
        )
        .unwrap();
        let store = ExternalAgentStore::new(&home);
        let task = store.task("task-legacy").unwrap();
        assert_eq!(task.runner_pid, 0);
        assert_eq!(store.status("task-legacy").unwrap().state, "failed");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn windows_candidates_prefer_exe_then_cmd_then_bat_then_ps1() {
        assert_eq!(
            binary_file_names("pi", true),
            ["pi.exe", "pi.cmd", "pi.bat", "pi.ps1"]
        );
        assert_eq!(binary_file_names("pi", false), ["pi"]);
    }

    #[test]
    fn npm_cmd_shim_is_discovered() {
        let dir = std::env::temp_dir().join(format!(
            "hiq-agent-shim-{}-{}",
            std::process::id(),
            now_secs()
        ));
        fs::create_dir_all(&dir).unwrap();
        let shim = dir.join("pi.cmd");
        fs::write(&shim, "@echo off\r\n").unwrap();
        let found = find_binary_in_dirs(&[dir.clone()], "pi", true).unwrap();
        assert_eq!(found, shim);
        let _ = fs::remove_dir_all(dir);
    }
}
