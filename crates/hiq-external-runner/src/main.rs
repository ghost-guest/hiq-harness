//! Durable launcher for HIQ's external coding agents.
//!
//! The bridge and MCP sidecar are short-lived compared with a Codex/Claude
//! task. Waiting for the agent inside those processes loses the exit status as
//! soon as the caller exits. This helper is the tiny detached process that owns
//! the wait and atomically records `exit.json`.
//!
//! Process-group ownership follows the same rule as `scripts/lib/detach.sh`:
//! the agent is its own group leader, so HIQ can cancel the whole tree without
//! touching the runner or the desktop.

use std::{
    env, fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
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

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExitRecord {
    code: Option<i32>,
    signal: Option<i32>,
    at: u64,
    error: Option<String>,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hiq-external-runner: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let spec_path = env::args()
        .nth(1)
        .ok_or("usage: hiq-external-runner <run.json>")?;
    let spec: RunSpec = serde_json::from_str(&fs::read_to_string(&spec_path)?)?;
    fs::create_dir_all(&spec.task_dir)?;

    let stdout = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&spec.stdout)?;
    let stderr = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&spec.stderr)?;
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    hiq_capabilities::hide_console(&mut command);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Give the agent its own process group. Cancellation can then signal
        // the agent and every child it spawned without killing this runner
        // before it has written the exit record.
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            write_exit(
                &spec.task_dir,
                ExitRecord {
                    code: None,
                    signal: None,
                    at: now_secs(),
                    error: Some(format!("spawn {}: {error}", spec.program.display())),
                },
            )?;
            return Err(error.into());
        }
    };
    write_private_json(
        &spec.task_dir.join("agent.pid"),
        &serde_json::json!({"pid": child.id()}),
    )?;
    let status = child.wait()?;
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt as _;
        status.signal()
    };
    #[cfg(not(unix))]
    let signal = None;
    write_exit(
        &spec.task_dir,
        ExitRecord {
            code: status.code(),
            signal,
            at: now_secs(),
            error: None,
        },
    )?;
    Ok(())
}

fn write_exit(task_dir: &Path, record: ExitRecord) -> Result<(), std::io::Error> {
    write_private_json(&task_dir.join("exit.json"), &record)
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

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
