//! Dima's SQLite usage source.
//!
//! Dima records one `model/usage` timeline event per provider round trip. The
//! event body is JSON in a SQLite TEXT column; we deliberately parse it with
//! `serde_json` instead of SQLite's JSON extension so the query works on every
//! bundled SQLite build.
//!
//! The database is opened read-only and with a busy timeout: Dima keeps the
//! WAL hot while a turn streams, and the Usage page must never write to it or
//! fail the whole scan because a checkpoint is momentarily holding a lock.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use super::*;

/// Everything one Dima database scan contributes.
pub(super) struct DimaScan {
    pub(super) files: Vec<FileUsage>,
    pub(super) unreadable: usize,
}

/// Cheap change detector: event count, last row id, and catalog activity.
/// `rowid` is monotonic for this table (the primary key is composite), so an
/// insert always changes this tuple even when `updated_at_ms` has not been
/// bumped yet for a still-streaming session.
pub(super) fn stamp(path: &Path) -> Option<(i64, i64, i64)> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )
    .ok()?;
    connection.busy_timeout(Duration::from_secs(2)).ok()?;
    connection
        .query_row(
            "SELECT
               (SELECT COUNT(*) FROM timeline_events),
               (SELECT COALESCE(MAX(rowid), 0) FROM timeline_events),
               (SELECT COALESCE(MAX(updated_at_ms), 0) FROM session_catalog)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .ok()
}

/// Read every main-branch session in Dima's database. A failure to open the
/// database is reported as one unreadable source rather than pretending there
/// is no usage.
pub(super) fn scan(path: &Path) -> DimaScan {
    match scan_inner(path) {
        Ok(files) => DimaScan {
            files,
            unreadable: 0,
        },
        Err(_) => DimaScan {
            files: Vec::new(),
            unreadable: 1,
        },
    }
}

fn scan_inner(path: &Path) -> rusqlite::Result<Vec<FileUsage>> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )?;
    connection.busy_timeout(Duration::from_secs(2))?;
    connection.pragma_update(None, "query_only", true)?;

    let mut sessions = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    {
        let mut statement = connection.prepare(
            "SELECT c.session_id, c.cwd, c.updated_at_ms, c.preview, m.title, a.created_at_ms
             FROM session_catalog c
             LEFT JOIN session_metadata m ON m.session_id = c.session_id
             LEFT JOIN agent_sessions a ON a.session_id = c.session_id
             ORDER BY c.updated_at_ms ASC, c.session_id ASC",
        )?;
        let rows = statement.query_map([], |row| {
            let id: String = row.get(0)?;
            let cwd: Option<String> = row.get(1).ok();
            let updated: Option<i64> = row.get(2).ok();
            let preview: Option<String> = row.get(3).ok();
            let title: Option<String> = row.get(4).ok();
            let created: Option<i64> = row.get(5).ok();
            Ok((id, cwd, updated, preview, title, created))
        })?;
        for row in rows {
            let (id, cwd, updated, preview, title, created) = row?;
            let started_ms = created.filter(|value| *value > 0).unwrap_or(0);
            let ended_ms = updated.unwrap_or(started_ms);
            let title = title
                .filter(|text| !text.trim().is_empty())
                .or_else(|| preview.filter(|text| !text.trim().is_empty()))
                .map(|text| title_from(&text))
                .unwrap_or_default();
            let index = sessions.len();
            by_id.insert(id.clone(), index);
            sessions.push(FileUsage {
                session_id: id,
                workspace_path: cwd.unwrap_or_default(),
                title,
                started_ms,
                ended_ms,
                ..FileUsage::default()
            });
        }
    }

    // Per-session parsing state. A request's model is announced by `model/call`
    // before its `model/usage`; tool events share the same request id.
    // Request ids are only unique inside one Dima session. Every map below is
    // therefore keyed by `(session, request_id)` or `(session, call_id)`;
    // using the raw ids lets two sessions that reuse an id inherit each
    // other's model, duration, or outcome.
    let mut model_calls: HashMap<(usize, String), (String, String)> = HashMap::new();
    let mut request_models: HashMap<(usize, String), u16> = HashMap::new();
    let mut request_starts: HashMap<(usize, String), i64> = HashMap::new();
    let mut outcomes: HashMap<(usize, String), Outcome> = HashMap::new();
    // `(session, tool, start, model)` — event rows from every session share
    // one query, so the owning session travels with the pending call.
    let mut pending_tools: HashMap<(usize, String), (usize, u16, i64, u16)> = HashMap::new();
    let mut last_models = vec![0u16; sessions.len()];

    let mut statement = connection.prepare(
        "SELECT session_id, sequence, kind, body
         FROM timeline_events
         WHERE branch_id = 'main'
           AND kind IN (
             'model/call', 'model/usage', 'step/model-output-end',
             'step/tool-use-start', 'step/tool-result',
             'input/message', 'turn/end'
           )
         ORDER BY session_id ASC, sequence ASC",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let session_id: String = row.get(0)?;
        let sequence: i64 = row.get(1).unwrap_or(0);
        let kind: String = row.get(2)?;
        let body: String = row.get(3)?;
        let Some(session_index) = by_id.get(&session_id).copied() else {
            continue;
        };
        let Some(value) = serde_json::from_str::<Value>(&body).ok() else {
            continue;
        };
        let event = value
            .get("record")
            .and_then(|record| record.get("event"))
            .or_else(|| value.get("event"))
            .unwrap_or(&value);
        let data = &event["data"];
        let event_ts = number_i64(event.get("create_at"))
            .or_else(|| number_i64(event.get("createAt")))
            .or_else(|| number_i64(event.get("create_at_ms")))
            .unwrap_or(0);
        if event_ts > sessions[session_index].ended_ms {
            sessions[session_index].ended_ms = event_ts;
        }
        if sessions[session_index].started_ms == 0 && event_ts > 0 {
            sessions[session_index].started_ms = event_ts;
        }
        let request_id = text(data.get("request_id"))
            .or_else(|| text(data.get("requestId")))
            .unwrap_or_default();

        match kind.as_str() {
            "model/call" => {
                let session = &mut sessions[session_index];
                let request = data.get("request").unwrap_or(data);
                let provider = text(request.get("providerId"))
                    .or_else(|| text(request.get("provider")))
                    .unwrap_or_default();
                let model = text(request.get("modelId"))
                    .or_else(|| text(request.get("model")))
                    .unwrap_or_default();
                let model_ix = intern_pair(&mut session.models, &provider, &model);
                last_models[session_index] = model_ix;
                if !request_id.is_empty() {
                    let request_key = (session_index, request_id.clone());
                    model_calls.insert(request_key.clone(), (provider, model));
                    request_models.insert(request_key.clone(), model_ix);
                    request_starts.insert(request_key, event_ts);
                }
            }
            "model/usage" => {
                let session = &mut sessions[session_index];
                let usage = data.get("usage").unwrap_or(data);
                let prompt = number_u64(usage.get("promptTokens"))
                    .max(number_u64(usage.get("prompt_tokens")));
                let cache_read = number_u64(usage.get("cacheReadTokens"))
                    .max(number_u64(usage.get("cache_read_tokens")));
                let cache_write = number_u64(usage.get("cacheWriteTokens"))
                    .max(number_u64(usage.get("cache_write_tokens")));
                let output = number_u64(usage.get("completionTokens"))
                    .max(number_u64(usage.get("completion_tokens")));
                let total =
                    number_u64(usage.get("totalTokens")).max(number_u64(usage.get("total_tokens")));
                let reasoning = number_u64(usage.get("reasoningTokens"))
                    .max(number_u64(usage.get("reasoning_tokens")));
                let uncached = prompt.saturating_sub(cache_read);
                let request_key = (session_index, request_id.clone());
                let model_ix = request_models
                    .get(&request_key)
                    .copied()
                    .or_else(|| {
                        model_calls.get(&request_key).and_then(|(provider, model)| {
                            session
                                .models
                                .iter()
                                .position(|(p, m)| p == provider && m == model)
                                .map(|index| index as u16)
                        })
                    })
                    .unwrap_or(last_models[session_index]);
                let started = request_starts
                    .get(&request_key)
                    .copied()
                    .filter(|start| *start > 0)
                    .unwrap_or(event_ts);
                let duration_ms = (event_ts > started && started > 0)
                    .then_some(event_ts - started)
                    .filter(|gap| *gap > 0 && *gap <= IDLE_GAP_MS)
                    .map(|gap| gap.min(u32::MAX as i64) as u32);
                let tokens = TokenCounts::from_buckets(
                    uncached,
                    output,
                    cache_read,
                    cache_write,
                    (total > 0).then_some(total),
                );
                if tokens.is_empty() {
                    continue;
                }
                let outcome = outcomes.get(&request_key).copied().unwrap_or(Outcome::Stop);
                let cost_usd = parse_cost(usage.get("cost"));
                session.requests.push(RawRequest {
                    ts_ms: event_ts,
                    model: model_ix,
                    tokens,
                    reasoning: (reasoning > 0).then_some(reasoning),
                    cost_usd,
                    duration_ms,
                    outcome,
                });
            }
            "step/model-output-end" => {
                let session = &mut sessions[session_index];
                let outcome = match text(data.get("status")).as_deref() {
                    Some("failed") | Some("error") => Outcome::Error,
                    _ => match text(data.get("finish_reason"))
                        .or_else(|| text(data.get("finishReason")))
                        .as_deref()
                    {
                        Some("tool_use" | "toolUse" | "tool_calls") => Outcome::ToolUse,
                        Some("length" | "max_tokens") => Outcome::Length,
                        Some("error" | "failed") => Outcome::Error,
                        Some("cancelled" | "canceled" | "aborted") => Outcome::Aborted,
                        Some("stop" | "completed") | None => Outcome::Stop,
                        Some(_) => Outcome::Stop,
                    },
                };
                if !request_id.is_empty() {
                    outcomes.insert((session_index, request_id.clone()), outcome);
                }
                if outcome == Outcome::Error {
                    let model_ix = request_models
                        .get(&(session_index, request_id.clone()))
                        .copied()
                        .unwrap_or(last_models[session_index]);
                    let message = text(data.get("error"))
                        .or_else(|| text(data.get("message")))
                        .unwrap_or_else(|| "model request failed".to_string());
                    session.errors.push(RawError {
                        ts_ms: event_ts,
                        model: model_ix,
                        kind: ErrorKind::Provider,
                        message: cap(&message, ERROR_MESSAGE_MAX),
                    });
                }
            }
            "step/tool-use-start" => {
                let session = &mut sessions[session_index];
                let call_id = text(data.get("call_id"))
                    .or_else(|| text(data.get("callId")))
                    .unwrap_or_default();
                if call_id.is_empty() {
                    continue;
                }
                let name = text(data.get("name")).unwrap_or_else(|| "tool".into());
                let tool_ix = intern_tool(&mut session.tools, &name);
                let model_ix = request_models
                    .get(&(session_index, request_id))
                    .copied()
                    .unwrap_or(last_models[session_index]);
                pending_tools.insert(
                    (session_index, call_id),
                    (session_index, tool_ix, event_ts, model_ix),
                );
            }
            "step/tool-result" => {
                let results = data
                    .get("results")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for item in results {
                    let call_id = text(item.get("call_id"))
                        .or_else(|| text(item.get("callId")))
                        .unwrap_or_default();
                    if call_id.is_empty() {
                        continue;
                    }
                    let result = item.get("result").unwrap_or(&item);
                    let ok = !result
                        .get("isError")
                        .or_else(|| result.get("is_error"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                        && !item
                            .get("isError")
                            .or_else(|| item.get("is_error"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                    let (owner, tool_ix, start_ms, model_ix) = match pending_tools
                        .remove(&(session_index, call_id))
                    {
                        Some(pending) => pending,
                        None => {
                            let name = text(item.get("name"))
                                .or_else(|| text(data.get("name")))
                                .unwrap_or_else(|| "tool".into());
                            let tool_ix = intern_tool(&mut sessions[session_index].tools, &name);
                            (
                                session_index,
                                tool_ix,
                                event_ts,
                                request_models
                                    .get(&(session_index, request_id.clone()))
                                    .copied()
                                    .unwrap_or(last_models[session_index]),
                            )
                        }
                    };
                    let duration_ms = (event_ts > start_ms)
                        .then_some(event_ts - start_ms)
                        .filter(|gap| *gap > 0 && *gap <= IDLE_GAP_MS)
                        .map(|gap| gap.min(u32::MAX as i64) as u32);
                    sessions[owner].tool_runs.push(RawToolRun {
                        ts_ms: start_ms,
                        model: model_ix,
                        tool: tool_ix,
                        duration_ms,
                        ok,
                    });
                    if !ok {
                        let label = sessions[owner]
                            .tools
                            .get(tool_ix as usize)
                            .cloned()
                            .unwrap_or_else(|| "tool".into());
                        sessions[owner].errors.push(RawError {
                            ts_ms: event_ts,
                            model: model_ix,
                            kind: ErrorKind::Tool,
                            message: tr!("usage.tool_returned_error", tool = label),
                        });
                    }
                }
            }
            "input/message" => {
                let session = &mut sessions[session_index];
                let user = data.get("user");
                let blocks = user
                    .and_then(|user| user.get("content"))
                    .and_then(Value::as_array)
                    .or_else(|| data.get("blocks").and_then(Value::as_array));
                let text = blocks.and_then(|blocks| {
                    blocks.iter().find_map(|block| {
                        (block.get("type").and_then(Value::as_str) == Some("text"))
                            .then(|| block.get("text").and_then(Value::as_str))
                            .flatten()
                    })
                });
                if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
                    session.turns.push(event_ts);
                    if session.title.is_empty() {
                        session.title = cap(&title_from(text), 80);
                    }
                }
            }
            "turn/end" => {
                // A cancelled turn still has its billed requests. Dima does
                // not attach the request ids to the turn event, so no outcome
                // is invented here; the per-request output event owns it.
                let _ = sequence;
            }
            _ => {}
        }
    }

    // Tool calls with no result were still invoked (the run was stopped, or
    // the database was read mid-execution), matching the JSONL scanner's rule.
    for (_, (session_index, tool, started, model)) in pending_tools {
        sessions[session_index].tool_runs.push(RawToolRun {
            ts_ms: started,
            model,
            tool,
            duration_ms: None,
            ok: true,
        });
    }

    Ok(sessions)
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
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

fn number_i64(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(Value::Number(number)) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|value| value.is_finite())
                .map(|value| value.round() as i64)
        }),
        Some(Value::String(text)) => text.trim().parse().ok(),
        _ => None,
    }
}

fn parse_cost(value: Option<&Value>) -> Option<f64> {
    let cost = value?;
    cost.get("total")
        .and_then(Value::as_f64)
        .or_else(|| cost.as_f64())
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
}
