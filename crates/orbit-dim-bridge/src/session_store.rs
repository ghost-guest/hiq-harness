//! Orbit's pi session JSONL store.
//!
//! Orbit itself owns this contract (`apps/orbit/crates/orbit-pi/src/sessions.rs`):
//! the sidebar scans `<agent>/sessions/<workspace>/<file>.jsonl`, the first line
//! is `{"type":"session","id":...}`, and conversational entries are
//! `{"type":"message","message":...}`. Dim has its own store, so the bridge
//! mirrors the Orbit-visible transcript here while Dim remains the execution
//! source of truth.

use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};

pub struct SessionHeader {
    pub id: String,
    pub cwd: PathBuf,
}

pub fn sessions_dir() -> PathBuf {
    if let Some(dir) = env::var_os("HIQ_PI_SESSIONS_DIR") {
        return PathBuf::from(dir);
    }
    let agent_dir = env::var_os("PI_CODING_AGENT_DIR")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".pi/agent")))
        .unwrap_or_else(|| PathBuf::from(".pi/agent"));
    agent_dir.join("sessions")
}

pub fn create_session_file(cwd: &Path, id: &str) -> Result<PathBuf> {
    let dir = sessions_dir().join(workspace_slug(cwd));
    fs::create_dir_all(&dir)
        .with_context(|| format!("create Orbit session directory {}", dir.display()))?;
    let path = dir.join(format!("{}_{}.jsonl", now_millis(), id));
    let header = json!({
        "type": "session",
        "id": id,
        "cwd": cwd.to_string_lossy(),
        "timestamp": now_millis(),
    });
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| format!("create Orbit session file {}", path.display()))?;
    writeln!(file, "{header}")?;
    Ok(path)
}

pub fn append_message(path: &Path, message: Value) -> Result<()> {
    append_entry(
        path,
        json!({
            "type": "message",
            "timestamp": now_millis(),
            "message": message,
        }),
    )
}

pub fn append_session_name(path: &Path, name: &str) -> Result<()> {
    append_entry(
        path,
        json!({
            "type": "session_info",
            "timestamp": now_millis(),
            "name": name,
        }),
    )
}

fn append_entry(path: &Path, entry: Value) -> Result<()> {
    let mut file = fs::OpenOptions::new().append(true).open(path)?;
    writeln!(file, "{entry}")?;
    Ok(())
}

pub fn read_session(path: &Path) -> Result<SessionHeader> {
    let file = fs::File::open(path)
        .with_context(|| format!("open Orbit session file {}", path.display()))?;
    let first = BufReader::new(file)
        .lines()
        .next()
        .transpose()?
        .ok_or_else(|| anyhow!("empty Orbit session file"))?;
    let header: Value = serde_json::from_str(&first)?;
    if header.get("type").and_then(Value::as_str) != Some("session") {
        return Err(anyhow!("not an Orbit session header"));
    }
    let id = header
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("session header has no id"))?
        .to_string();
    let cwd = header
        .get("cwd")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("session header has no cwd"))?;
    Ok(SessionHeader {
        id,
        cwd: PathBuf::from(cwd),
    })
}

pub fn read_messages(path: &Path) -> Result<Vec<Value>> {
    let file = fs::File::open(path)?;
    let mut messages = Vec::new();
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { break };
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) == Some("message") {
            if let Some(message) = value.get("message") {
                messages.push(message.clone());
            }
        }
    }
    Ok(messages)
}

pub fn last_session_name(path: &Path) -> Result<Option<String>> {
    let file = fs::File::open(path)?;
    let mut name = None;
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { break };
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) == Some("session_info") {
            name = value
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
    }
    Ok(name)
}

pub fn rewrite_header_id(path: &Path, id: &str) -> Result<()> {
    let contents = fs::read_to_string(path)?;
    let mut lines = contents.lines();
    let first = lines.next().ok_or_else(|| anyhow!("empty session file"))?;
    let mut header: Value = serde_json::from_str(first)?;
    header["id"] = Value::String(id.to_string());
    let rest: Vec<&str> = lines.collect();
    let mut next = format!("{header}\n");
    if !rest.is_empty() {
        next.push_str(&rest.join("\n"));
        next.push('\n');
    }
    fs::write(path, next)?;
    Ok(())
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn workspace_slug(cwd: &Path) -> String {
    let raw = cwd.to_string_lossy();
    format!("--{}--", raw.trim_matches('/').replace('/', "-"))
}
