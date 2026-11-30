//! Session files in the same on-disk shape orbit already reads.
//!
//! **Source / change note** (required by the project's first rule): the format
//! is copied from pi's session store
//! (`apps/orbit/crates/orbit-rpc/src/session_store.rs`, which itself mirrors
//! `apps/orbit/crates/orbit-pi/src/sessions.rs`). Orbit is the reader; harnessd
//! is the writer. Keeping the byte shape identical means the sidebar, history,
//! preview and title code in orbit need no changes.
//!
//! Layout: `<sessions_root>/<workspace-slug>/<timestamp>_<id>.jsonl`
//! where the slug is the absolute workspace path with `/` replaced by `-`.
//! The root is `~/.orbit-pi/sessions` unless `HARNESS_SESSIONS_DIR` overrides
//! it — the exact rule used by `orbit_rpc::session_store::sessions_root`.

use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Value};

const ENTRY_KIND_SESSION: &str = "session";
const ENTRY_KIND_MESSAGE: &str = "message";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFile {
    pub path: PathBuf,
    pub id: String,
    pub cwd: PathBuf,
}

pub fn sessions_root() -> PathBuf {
    if let Ok(dir) = std::env::var("HARNESS_SESSIONS_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    let home = home_dir().unwrap_or_else(std::env::temp_dir);
    home.join(".orbit-pi").join("sessions")
}

/// The current user's home directory on every host.
///
/// `HOME` is the POSIX convention. Windows sets `USERPROFILE` for interactive
/// users and, on domain/legacy setups, only `HOMEDRIVE` + `HOMEPATH`; both are
/// checked before falling back to the caller's default.
pub fn home_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(home));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(profile));
    }
    match (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
        (Some(drive), Some(path)) if !drive.is_empty() && !path.is_empty() => {
            let mut home = PathBuf::from(drive);
            home.push(path);
            Some(home)
        }
        _ => None,
    }
}

/// Orbit canonicalizes a session's cwd when it scans the store (so `/tmp` and
/// `/private/tmp` land under the same project). Store the canonical path too,
/// otherwise the session still groups correctly but every path comparison in
/// the UI has to do the work again.
pub fn workspace_slug(workspace: &Path) -> String {
    let workspace = fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let raw = workspace.to_string_lossy();
    // Same on-disk rule as pi / the Orbit bridge: a Windows drive colon and
    // both separators become `-`, so `D:\work` is one legal directory name.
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

pub fn create_session(workspace: &Path, thread_id: Option<&str>) -> std::io::Result<SessionFile> {
    create_session_in(&sessions_root(), workspace, thread_id)
}

pub fn create_session_in(
    root: &Path,
    workspace: &Path,
    thread_id: Option<&str>,
) -> std::io::Result<SessionFile> {
    let workspace = fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let dir = root.join(workspace_slug(&workspace));
    fs::create_dir_all(&dir)?;

    let id = new_session_id();
    let path = dir.join(format!("{}_{}.jsonl", now_ms(), id));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let header = json!({
        "type": ENTRY_KIND_SESSION,
        "version": 3,
        "id": id,
        "timestamp": now_secs(),
        "cwd": workspace.to_string_lossy(),
        "name": Value::Null,
        // Not part of pi's shape. Orbit ignores unknown header fields; harnessd
        // uses it to resume the engine thread after a cold session switch.
        "threadId": thread_id,
    });
    let mut line = header.to_string();
    line.push('\n');
    file.write_all(line.as_bytes())?;
    file.flush()?;

    Ok(SessionFile {
        path,
        id,
        cwd: workspace,
    })
}

/// Append one message in pi's entry shape.
///
/// `write_all` is deliberate: `writeln!` can short-write a long multibyte line
/// and still return `Ok`, leaving a half JSON line that makes the whole session
/// unreadable (the bug is documented in orbit-rpc's writer).
pub fn append_message(path: &Path, role: &str, text: &str) -> std::io::Result<()> {
    let entry = json!({
        "type": ENTRY_KIND_MESSAGE,
        "timestamp": now_secs(),
        "message": {
            "role": role,
            "content": [{ "type": "text", "text": text }],
            "timestamp": now_ms(),
        }
    });
    let mut line = entry.to_string();
    line.push('\n');
    let mut file = OpenOptions::new().append(true).open(path)?;
    let before = file.metadata()?.len();
    file.write_all(line.as_bytes())?;
    file.flush()?;
    let written = file.metadata()?.len().saturating_sub(before);
    if written != line.len() as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::WriteZero,
            format!(
                "short write: expected {} bytes, wrote {written}",
                line.len()
            ),
        ));
    }
    Ok(())
}

pub fn read_messages(path: &Path) -> std::io::Result<Vec<Value>> {
    let file = fs::File::open(path)?;
    let mut out = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) == Some(ENTRY_KIND_MESSAGE) {
            if let Some(message) = value.get("message") {
                out.push(message.clone());
            }
        }
    }
    Ok(out)
}

pub fn read_header(path: &Path) -> std::io::Result<Value> {
    let file = fs::File::open(path)?;
    let mut first = String::new();
    BufReader::new(file).read_line(&mut first)?;
    serde_json::from_str(first.trim())
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

pub fn set_thread_id(path: &Path, thread_id: &str) -> std::io::Result<()> {
    rewrite_header(path, |header| {
        header["threadId"] = Value::String(thread_id.to_string());
    })
}

pub fn set_session_name(path: &Path, name: &str) -> std::io::Result<()> {
    rewrite_header(path, |header| {
        header["name"] = Value::String(name.to_string());
    })
}

/// Rewrite only the first line; every entry is copied through untouched.
fn rewrite_header(path: &Path, edit: impl FnOnce(&mut Value)) -> std::io::Result<()> {
    let body = fs::read_to_string(path)?;
    let mut lines = body.lines();
    let first = lines.next().unwrap_or_default();
    let rest: String = lines.map(|line| format!("{line}\n")).collect();

    let mut header: Value = serde_json::from_str(first)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    edit(&mut header);

    let mut out = String::new();
    out.push_str(&header.to_string());
    out.push('\n');
    out.push_str(&rest);
    fs::write(path, out)
}

fn new_session_id() -> String {
    // Same shape as orbit-rpc: millisecond timestamp + pid + process-local
    // counter. The counter is what keeps two "new task" clicks in the same
    // millisecond from truncating each other's file.
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}-{}-{}", now_ms(), std::process::id(), seq)
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

fn now_secs() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().to_string())
        .unwrap_or_else(|_| "0".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(tag: &str) -> (PathBuf, PathBuf) {
        let uniq = format!("{}-{:?}", std::process::id(), std::thread::current().id());
        let root = std::env::temp_dir().join(format!("harnessd-session-{tag}-{uniq}"));
        let workspace = std::env::temp_dir().join(format!("harnessd-session-ws-{tag}-{uniq}"));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&workspace);
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&workspace).unwrap();
        (root, workspace)
    }

    #[test]
    fn creates_the_header_orbit_scans_for() {
        let (root, workspace) = fresh("header");
        let session = create_session_in(&root, &workspace, Some("thr_1")).unwrap();
        let header = read_header(&session.path).unwrap();
        assert_eq!(header["type"], "session");
        assert_eq!(header["version"], 3);
        assert_eq!(header["threadId"], "thr_1");
        assert_eq!(
            header["cwd"].as_str(),
            Some(session.cwd.to_string_lossy().as_ref())
        );
        assert!(session
            .path
            .starts_with(root.join(workspace_slug(&workspace))));
    }

    /// A Windows drive colon and both separators must collapse into one legal
    /// directory component, matching pi's on-disk convention.
    #[test]
    fn workspace_slug_is_one_legal_component_on_every_platform() {
        let slug = |path: &str| workspace_slug(Path::new(path));
        assert_eq!(slug("/Users/me/proj"), "--Users-me-proj--");
        assert_eq!(slug("/Users/me/proj/"), "--Users-me-proj--");
        assert_eq!(slug(r"D:\work\hiq-data"), "--D--work-hiq-data--");
        assert_eq!(slug(r"\\?\D:\work\hiq-data"), "--D--work-hiq-data--");
        assert_eq!(slug(r"\\server\share\proj"), "--server-share-proj--");
    }

    #[test]
    fn writes_messages_that_read_back_verbatim() {
        let (root, workspace) = fresh("messages");
        let session = create_session_in(&root, &workspace, None).unwrap();
        append_message(&session.path, "user", "只回复 OK").unwrap();
        append_message(&session.path, "assistant", "OK").unwrap();
        let messages = read_messages(&session.path).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[0]["content"][0]["text"], "只回复 OK");
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[1]["content"][0]["text"], "OK");
    }

    #[test]
    fn rewrites_only_the_header() {
        let (root, workspace) = fresh("rewrite");
        let session = create_session_in(&root, &workspace, None).unwrap();
        append_message(&session.path, "user", "hi").unwrap();
        set_thread_id(&session.path, "thr_9").unwrap();
        set_session_name(&session.path, "标题").unwrap();
        let header = read_header(&session.path).unwrap();
        assert_eq!(header["threadId"], "thr_9");
        assert_eq!(header["name"], "标题");
        assert_eq!(read_messages(&session.path).unwrap().len(), 1);
    }

    /// The write path must fail loudly when the session file is unwritable,
    /// not pretend the projection was saved.
    #[test]
    fn append_to_a_missing_file_is_an_error() {
        let missing = std::env::temp_dir().join("harnessd-no-such-session.jsonl");
        let _ = fs::remove_file(&missing);
        assert!(append_message(&missing, "user", "hi").is_err());
    }
}
