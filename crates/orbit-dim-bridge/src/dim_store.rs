//! Read-only access to Dima's SQLite store for session usage.
//!
//! Dima already persists one `model/usage` event per request. Re-reading those
//! events is the only way to restore the token counters after the bridge
//! restarts or the user switches sessions: the in-memory counters are cleared
//! on both, while the database keeps the full history.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::default_dim_root;

pub fn database_path() -> PathBuf {
    if let Some(path) = std::env::var_os("HIQ_DIM_DB") {
        return PathBuf::from(path);
    }
    default_dim_root().join("runtime").join("dimcode.sqlite")
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SessionUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total: u64,
    /// Prompt tokens of the newest request, used for the context meter.
    pub last_prompt: u64,
}

pub fn usage_for_session(session_id: &str) -> Option<SessionUsage> {
    usage_at(&database_path(), session_id)
}

fn usage_at(path: &Path, session_id: &str) -> Option<SessionUsage> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )
    .ok()?;
    connection.busy_timeout(Duration::from_secs(1)).ok()?;
    connection.pragma_update(None, "query_only", true).ok()?;
    let mut statement = connection
        .prepare(
            "SELECT body FROM timeline_events
             WHERE session_id = ?1 AND branch_id = 'main' AND kind = 'model/usage'
             ORDER BY sequence ASC",
        )
        .ok()?;
    let mut rows = statement.query([session_id]).ok()?;
    let mut usage = SessionUsage::default();
    let mut saw = false;
    while let Ok(Some(row)) = rows.next() {
        let Ok(body) = row.get::<_, String>(0) else {
            continue;
        };
        let Some(event) = event_of(&body) else {
            continue;
        };
        let data = &event["data"];
        let counters = data.get("usage").unwrap_or(data);
        let prompt =
            number_u64(counters.get("promptTokens")).max(number_u64(counters.get("prompt_tokens")));
        let cache_read = number_u64(counters.get("cacheReadTokens"))
            .max(number_u64(counters.get("cache_read_tokens")));
        let cache_write = number_u64(counters.get("cacheWriteTokens"))
            .max(number_u64(counters.get("cache_write_tokens")));
        let output = number_u64(counters.get("completionTokens"))
            .max(number_u64(counters.get("completion_tokens")));
        let total =
            number_u64(counters.get("totalTokens")).max(number_u64(counters.get("total_tokens")));
        usage.input = usage
            .input
            .saturating_add(prompt.saturating_sub(cache_read));
        usage.output = usage.output.saturating_add(output);
        usage.cache_read = usage.cache_read.saturating_add(cache_read);
        usage.cache_write = usage.cache_write.saturating_add(cache_write);
        usage.total = usage.total.saturating_add(total);
        usage.last_prompt = prompt;
        saw = true;
    }
    saw.then_some(usage)
}

fn event_of(body: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(body).ok()?;
    let event = value
        .get("record")
        .and_then(|record| record.get("event"))
        .or_else(|| value.get("event"))
        .unwrap_or(&value)
        .clone();
    Some(event)
}

fn number_u64(value: Option<&Value>) -> u64 {
    match value {
        Some(Value::Number(number)) => number
            .as_u64()
            .or_else(|| {
                number
                    .as_f64()
                    .filter(|value| value.is_finite() && *value >= 0.0)
                    .map(|value| value.round() as u64)
            })
            .unwrap_or(0),
        Some(Value::String(text)) => text.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_usage_events_and_keeps_latest_prompt() {
        let dir = std::env::temp_dir().join(format!(
            "hiq-bridge-usage-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("dimcode.sqlite");
        let connection = Connection::open(&db).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE timeline_events (
                    session_id TEXT NOT NULL,
                    branch_id TEXT NOT NULL,
                    sequence INTEGER NOT NULL,
                    kind TEXT NOT NULL,
                    body TEXT NOT NULL
                 );",
            )
            .unwrap();
        for (sequence, prompt, cached) in [(1, 100, 40), (2, 200, 180)] {
            let body = serde_json::json!({
                "record": {"event": {"data": {"usage": {
                    "promptTokens": prompt,
                    "completionTokens": 10,
                    "totalTokens": prompt + 10,
                    "cacheReadTokens": cached,
                    "reasoningTokens": 3
                }}}}
            })
            .to_string();
            connection
                .execute(
                    "INSERT INTO timeline_events (session_id, branch_id, sequence, kind, body)
                     VALUES ('s1', 'main', ?1, 'model/usage', ?2)",
                    rusqlite::params![sequence, body],
                )
                .unwrap();
        }
        drop(connection);
        let usage = usage_at(&db, "s1").unwrap();
        assert_eq!(usage.input, (100 - 40) + (200 - 180));
        assert_eq!(usage.output, 20);
        assert_eq!(usage.cache_read, 220);
        assert_eq!(usage.total, 110 + 210);
        assert_eq!(usage.last_prompt, 200);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
