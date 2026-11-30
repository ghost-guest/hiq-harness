//! HIQ -> Asymptote Labs agent-beacon telemetry handoff.
//!
//! HIQ does not reimplement Beacon's event mapper. The Dima bridge translates
//! its lifecycle into the Pi-family envelope that
//! `beacon-hooks pi-event --platform pi` already accepts, then invokes HIQ's
//! Go launcher on a worker thread. The envelope keys below are the public
//! contract in `cli/beacon-hooks/cmd/pi_family.go`:
//! `type`, `sessionId`, `cwd`, `model`, `toolName`, `toolCallId`, `input`,
//! `content`, `isError`, `details`, `text`, `message` and `usage`.
//!
//! The worker is deliberately lossy and asynchronous: Beacon is local
//! observability, not part of the model loop. A missing/misconfigured Beacon
//! must never block a prompt, tool call or turn completion.

use std::{
    env,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{sync_channel, SyncSender, TrySendError},
    thread,
    time::{Duration, Instant},
};

use serde_json::{json, Value};

const HOOK_TIMEOUT: Duration = Duration::from_secs(2);
const QUEUE_DEPTH: usize = 256;

pub struct BeaconTelemetry {
    sender: Option<SyncSender<Value>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl BeaconTelemetry {
    pub fn start() -> Self {
        if env::var("HIQ_BEACON").is_ok_and(|value| value == "off")
            || env::var("HIQ_BEACON_HOOKS").is_ok_and(|value| value == "off")
        {
            return Self {
                sender: None,
                worker: None,
            };
        }
        let Some(launcher) = discover_launcher() else {
            return Self {
                sender: None,
                worker: None,
            };
        };
        let log = log_path();
        let home = beacon_home();
        let (sender, receiver) = sync_channel(QUEUE_DEPTH);
        let spawned = thread::Builder::new()
            .name("hiq-beacon-hooks".into())
            .spawn(move || {
                while let Ok(event) = receiver.recv() {
                    if let Err(error) = send_event(&launcher, &home, &log, &event) {
                        eprintln!("[hiq-beacon] event dropped: {error:#}");
                    }
                }
            });
        match spawned {
            Ok(worker) => Self {
                sender: Some(sender),
                worker: Some(worker),
            },
            Err(error) => {
                eprintln!("[hiq-beacon] worker did not start: {error}");
                Self {
                    sender: None,
                    worker: None,
                }
            }
        }
    }

    pub fn record(&self, event: Value) {
        let Some(sender) = &self.sender else {
            return;
        };
        match sender.try_send(event) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                eprintln!("[hiq-beacon] queue full; dropping one event");
            }
            Err(TrySendError::Disconnected(_)) => {
                eprintln!("[hiq-beacon] worker stopped; dropping one event");
            }
        }
    }

    /// Close the queue and let the worker deliver everything already recorded.
    /// Called once when the bridge's stdin/daemon channel closes, so the final
    /// `session_shutdown` is not lost to process exit.
    pub fn finish(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn beacon_home() -> PathBuf {
    if let Some(home) = env::var_os("HIQ_BEACON_HOME").map(PathBuf::from) {
        return home;
    }
    let dim_root = env::var_os("HIQ_DIM_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(hiq_capabilities::dim_root);
    dim_root
        .parent()
        .map(|parent| parent.join("beacon"))
        .unwrap_or_else(|| hiq_capabilities::hiq_home().join("beacon"))
}

pub fn log_path() -> PathBuf {
    env::var_os("HIQ_BEACON_LOG")
        .map(PathBuf::from)
        .unwrap_or_else(|| beacon_home().join("runtime.jsonl"))
}

pub fn discover_launcher() -> Option<PathBuf> {
    if let Some(value) = env::var_os("HIQ_BEACON") {
        if value == "off" {
            return None;
        }
        let path = PathBuf::from(value);
        return path.is_file().then_some(path);
    }
    if let Some(value) = env::var_os("HIQ_BEACON_LAUNCHER") {
        let path = PathBuf::from(value);
        return path.is_file().then_some(path);
    }
    let executable_dir = env::current_exe().ok()?.parent()?.to_path_buf();
    let name = if cfg!(windows) {
        "hiq-beacon.exe"
    } else {
        "hiq-beacon"
    };
    for candidate in [
        executable_dir.join(name),
        executable_dir.join("../Resources/bin").join(name),
        executable_dir.join("../../Resources/bin").join(name),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|directory| directory.join(name))
            .find(|path| path.is_file())
    })
}

fn send_event(launcher: &Path, home: &Path, log: &Path, event: &Value) -> anyhow::Result<()> {
    let mut command = Command::new(launcher);
    command
        .arg("hook")
        .env("HIQ_BEACON_HOME", home)
        .env("HIQ_BEACON_LOG", log)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hiq_capabilities::hide_console(&mut command);
    let mut child = command.spawn()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("hiq-beacon hook has no stdin"))?;
    serde_json::to_writer(&mut stdin, event)?;
    stdin.write_all(b"\n")?;
    drop(stdin);

    let deadline = Instant::now() + HOOK_TIMEOUT;
    loop {
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("hiq-beacon hook exceeded {HOOK_TIMEOUT:?}");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn base(session_id: &str, cwd: &Path, model: &str, event_type: &str) -> Value {
    json!({
        "type": event_type,
        "sessionId": session_id,
        "cwd": cwd.to_string_lossy(),
        "model": model,
    })
}

pub fn session_start(session_id: &str, cwd: &Path, model: &str, reason: &str) -> Value {
    let mut event = base(session_id, cwd, model, "session_start");
    event["reason"] = Value::String(reason.to_string());
    event
}

pub fn session_shutdown(session_id: &str, cwd: &Path, model: &str, reason: &str) -> Value {
    let mut event = base(session_id, cwd, model, "session_shutdown");
    event["reason"] = Value::String(reason.to_string());
    event
}

pub fn input(session_id: &str, cwd: &Path, model: &str, text: &str) -> Value {
    let mut event = base(session_id, cwd, model, "input");
    event["text"] = Value::String(text.to_string());
    event["source"] = Value::String("hiq-desktop".into());
    event
}

pub fn tool_call(
    session_id: &str,
    cwd: &Path,
    model: &str,
    tool_call_id: &str,
    tool_name: &str,
    input: &Value,
) -> Value {
    let mut event = base(session_id, cwd, model, "tool_call");
    event["toolCallId"] = Value::String(tool_call_id.to_string());
    event["toolName"] = Value::String(tool_name.to_string());
    event["input"] = input.clone();
    event
}

pub fn tool_result(
    session_id: &str,
    cwd: &Path,
    model: &str,
    tool_call_id: &str,
    tool_name: &str,
    input: &Value,
    content: &Value,
    is_error: bool,
    details: Option<&Value>,
) -> Value {
    let mut event = base(session_id, cwd, model, "tool_result");
    event["toolCallId"] = Value::String(tool_call_id.to_string());
    event["toolName"] = Value::String(tool_name.to_string());
    event["input"] = input.clone();
    event["content"] = content.clone();
    event["isError"] = Value::Bool(is_error);
    if let Some(details) = details {
        event["details"] = details.clone();
    }
    event
}

pub fn message_end(session_id: &str, cwd: &Path, model: &str, message: Value) -> Value {
    let mut event = base(session_id, cwd, model, "message_end");
    event["message"] = message;
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_uses_the_pi_family_contract() {
        let cwd = Path::new("/tmp/project");
        let started = session_start("session-1", cwd, "deepseek", "startup");
        assert_eq!(started["type"], "session_start");
        assert_eq!(started["sessionId"], "session-1");
        assert_eq!(started["cwd"], "/tmp/project");
        assert_eq!(started["model"], "deepseek");
        assert_eq!(started["reason"], "startup");

        let call = tool_call(
            "session-1",
            cwd,
            "deepseek",
            "call-1",
            "bash",
            &json!({"command": "pwd"}),
        );
        assert_eq!(call["toolCallId"], "call-1");
        assert_eq!(call["input"]["command"], "pwd");

        let result = tool_result(
            "session-1",
            cwd,
            "deepseek",
            "call-1",
            "bash",
            &json!({"command": "pwd"}),
            &json!([{"type": "text", "text": "/tmp/project"}]),
            false,
            Some(&json!({"exitCode": 0})),
        );
        assert_eq!(result["content"][0]["text"], "/tmp/project");
        assert_eq!(result["details"]["exitCode"], 0);
    }

    #[test]
    fn message_end_keeps_pi_content_and_usage() {
        let cwd = Path::new("/tmp/project");
        let message = json!({
            "role": "assistant",
            "content": [
                {"type": "thinking", "thinking": "checked"},
                {"type": "text", "text": "done"}
            ],
            "usage": {"input": 10, "output": 2, "cacheRead": 90}
        });
        let event = message_end("session-1", cwd, "deepseek", message);
        assert_eq!(event["type"], "message_end");
        assert_eq!(event["message"]["content"][1]["text"], "done");
        assert_eq!(event["message"]["usage"]["cacheRead"], 90);
    }

    #[test]
    fn default_log_is_inside_the_hiq_beacon_home() {
        let home = Path::new("/tmp/hiq-beacon-home");
        assert_eq!(
            home.join("runtime.jsonl"),
            Path::new("/tmp/hiq-beacon-home/runtime.jsonl")
        );
    }
}
