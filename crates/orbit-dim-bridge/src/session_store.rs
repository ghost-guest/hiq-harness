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
    pub persona_id: Option<String>,
}

pub fn sessions_dir() -> PathBuf {
    if let Some(dir) = env::var_os("HIQ_PI_SESSIONS_DIR") {
        return PathBuf::from(dir);
    }
    let agent_dir = env::var_os("PI_CODING_AGENT_DIR")
        .map(PathBuf::from)
        .or_else(|| hiq_capabilities::user_home().map(|home| home.join(".pi").join("agent")))
        .unwrap_or_else(|| PathBuf::from(".pi/agent"));
    agent_dir.join("sessions")
}

pub fn create_session_file(cwd: &Path, id: &str, persona_id: Option<&str>) -> Result<PathBuf> {
    let dir = sessions_dir().join(workspace_slug(cwd));
    fs::create_dir_all(&dir)
        .with_context(|| format!("create Orbit session directory {}", dir.display()))?;
    let path = dir.join(format!("{}_{}.jsonl", now_millis(), id));
    let mut header = json!({
        "type": "session",
        "id": id,
        "cwd": cwd.to_string_lossy(),
        "timestamp": now_millis(),
    });
    if let Some(persona_id) = persona_id {
        header["personaId"] = Value::String(persona_id.to_string());
    }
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
        persona_id: header
            .get("personaId")
            .and_then(Value::as_str)
            .map(str::to_string),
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

pub fn rewrite_header(path: &Path, id: &str, persona_id: Option<&str>) -> Result<()> {
    let contents = fs::read_to_string(path)?;
    let mut lines = contents.lines();
    let first = lines.next().ok_or_else(|| anyhow!("empty session file"))?;
    let mut header: Value = serde_json::from_str(first)?;
    header["id"] = Value::String(id.to_string());
    match persona_id {
        Some(persona_id) => {
            header["personaId"] = Value::String(persona_id.to_string());
        }
        None => {
            header
                .as_object_mut()
                .map(|object| object.remove("personaId"));
        }
    }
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
    // Pi groups sessions by the workspace path on every host. Windows paths
    // are not legal single directory names as-is: `D:\work` contains both a
    // drive colon and a separator. Strip a verbatim prefix first so the same
    // workspace does not split into `\\?\D:\...` and `D:\...` groups.
    let raw = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .unwrap_or_else(|| raw.into_owned());
    let raw = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let slug = raw
        .trim_matches(|ch| ch == '/' || ch == '\\')
        .replace(['/', '\\', ':'], "-");
    format!("--{slug}--")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "orbit-session-{tag}-{}-{}.jsonl",
            std::process::id(),
            now_millis()
        ))
    }

    #[test]
    fn persona_is_read_from_the_session_header_and_can_be_cleared() {
        let path = scratch_path("persona");
        fs::write(
            &path,
            format!(
                "{}\n",
                json!({
                    "type": "session",
                    "id": "session-1",
                    "cwd": "/tmp/project",
                    "personaId": "xiaomajiang"
                })
            ),
        )
        .expect("write session header");

        let header = read_session(&path).expect("read session");
        assert_eq!(header.id, "session-1");
        assert_eq!(header.cwd, PathBuf::from("/tmp/project"));
        assert_eq!(header.persona_id.as_deref(), Some("xiaomajiang"));

        // `rewrite_header` keeps the transcript after the first line and
        // removes the persona key when the new task has no role.
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut file| writeln!(file, "{{\"type\":\"message\"}}"))
            .expect("append message");
        rewrite_header(&path, "session-2", None).expect("rewrite header");
        let header = read_session(&path).expect("read rewritten session");
        assert_eq!(header.id, "session-2");
        assert!(header.persona_id.is_none());
        assert_eq!(read_messages(&path).expect("messages").len(), 0);

        let contents = fs::read_to_string(&path).expect("read file");
        assert!(contents.lines().count() >= 2, "the transcript must remain");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn workspace_slug_is_one_legal_component_on_every_platform() {
        let slug = |path: &str| workspace_slug(Path::new(path));
        assert_eq!(slug("/Users/me/proj"), "--Users-me-proj--");
        assert_eq!(slug("/Users/me/proj/"), "--Users-me-proj--");
        assert_eq!(slug(r"D:\work\hiq-data"), "--D--work-hiq-data--");
        assert_eq!(slug(r"\\?\D:\work\hiq-data"), "--D--work-hiq-data--");
        assert_eq!(slug(r"\\server\share\proj"), "--server-share-proj--");
        assert_eq!(slug(r"\\?\UNC\server\share\proj"), "--server-share-proj--");
    }
}
