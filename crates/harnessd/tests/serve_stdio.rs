//! Real process plumbing: a fake app-server on the other end of a pipe.
//!
//! MockEngine covers the logic; this covers the parts logic tests cannot reach —
//! framing, id matching, reverse requests, and the `harnessd serve` binary itself.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

const FAKE_ENGINE: &str = r#"
import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    m = json.loads(line)
    method = m.get("method")
    if method is None:
        continue                      # a response to our reverse request
    mid = m.get("id")
    def reply(result):
        print(json.dumps({"id": mid, "result": result}), flush=True)
    if method == "initialize":
        reply({"serverInfo": {"name": "fake"}})
    elif method == "thread/start":
        reply({"thread": {"id": "thr_fake"}})
    elif method in ("prompt/run", "prompt/request"):
        reply({"output": "hello", "model": "deepseek-flash", "events": []})
        print(json.dumps({"id": 9000, "method": "item/commandExecution/requestApproval",
                          "params": {"tool": "list_dir"}}), flush=True)
        print(json.dumps({"method": "item/agentMessage/delta",
                          "params": {"delta": "hello"}}), flush=True)
        print(json.dumps({"method": "item/completed",
                          "params": {"item": {"type": "agentMessage", "id": "i1"}}}), flush=True)
        print(json.dumps({"method": "turn/completed", "params": {}}), flush=True)
    elif method == "turn/start":
        reply({"turn": {"id": "turn_1"}})
        print(json.dumps({"id": 9000, "method": "item/commandExecution/requestApproval",
                          "params": {"tool": "list_dir"}}), flush=True)
        print(json.dumps({"method": "item/agentMessage/delta",
                          "params": {"delta": "hello"}}), flush=True)
        print(json.dumps({"method": "item/completed",
                          "params": {"item": {"type": "agentMessage", "id": "i1"}}}), flush=True)
        print(json.dumps({"method": "turn/completed", "params": {}}), flush=True)
    elif method == "model/list":
        reply({"models": [{"id": "deepseek-v4-pro"}]})
    else:
        reply({})
"#;

/// One file per test: the two tests run in parallel in the same process, and a
/// shared path lets the faster one delete the script the other is about to spawn.
fn fake_script(label: &str) -> std::path::PathBuf {
    let mut p = std::env::temp_dir();
    p.push(format!("fake-engine-{}-{}.py", std::process::id(), label));
    std::fs::write(&p, FAKE_ENGINE).unwrap();
    p
}

/// Same engine, but the turn events land **after** `handle()` has returned.
///
/// The synchronous `pump()` at the end of `handle` used to catch them by luck
/// when the fake replied instantly, so the first-prompt test passed even with
/// the drain skipped. Real HTTP turns always arrive later; a 400ms delay makes
/// that the only path under test.
const FAKE_ENGINE_DELAYED: &str = r#"
import json, sys, time
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    m = json.loads(line)
    method = m.get("method")
    if method is None:
        continue
    mid = m.get("id")
    def reply(result):
        print(json.dumps({"id": mid, "result": result}), flush=True)
    if method == "initialize":
        reply({"serverInfo": {"name": "fake"}})
    elif method == "thread/start":
        reply({"thread": {"id": "thr_fake"}})
    elif method in ("prompt/run", "prompt/request"):
        reply({"output": "hello", "model": "deepseek-flash", "events": []})
        time.sleep(0.4)
        print(json.dumps({"method": "item/agentMessage/delta",
                          "params": {"delta": "hello"}}), flush=True)
        print(json.dumps({"method": "turn/completed", "params": {}}), flush=True)
    else:
        reply({})
"#;

fn delayed_fake_script(label: &str) -> std::path::PathBuf {
    let mut p = std::env::temp_dir();
    p.push(format!(
        "fake-engine-slow-{}-{}.py",
        std::process::id(),
        label
    ));
    std::fs::write(&p, FAKE_ENGINE_DELAYED).unwrap();
    p
}

#[test]
fn jsonrpc_engine_talks_to_a_real_process() {
    let script = fake_script("jsonrpc");
    let mut engine = harnessd::engine::JsonRpcEngine::spawn(
        "python3",
        &["-u".into(), script.to_string_lossy().into()],
    )
    .expect("spawn fake engine");

    use harnessd::engine::Engine;
    let out = engine.request("initialize", json!({})).expect("initialize");
    assert_eq!(out["serverInfo"]["name"], "fake");

    let out = engine
        .request("thread/start", json!({"input": []}))
        .expect("thread/start");
    assert_eq!(out["thread"]["id"], "thr_fake");

    // This turn emits two notifications and one reverse request before completing.
    let out = engine
        .request("turn/start", json!({"threadId": "thr_fake"}))
        .expect("turn/start");
    assert_eq!(out["turn"]["id"], "turn_1");

    let notes = engine.notifications();
    // reverse approval + text delta + item/completed + turn/completed
    assert_eq!(
        notes.len(),
        4,
        "reverse request must not be swallowed: {notes:?}"
    );
    assert!(notes
        .iter()
        .any(|n| n.method.as_deref() == Some("item/agentMessage/delta")));

    // Answering the reverse request must not deadlock the session.
    engine
        .respond(9000, json!({"decision": "approved"}))
        .expect("respond");
    assert_eq!(
        engine.request("model/list", json!({})).expect("model/list")["models"][0]["id"],
        "deepseek-v4-pro"
    );

    let _ = std::fs::remove_file(&script);
}

#[test]
fn serve_binary_streams_events_for_one_prompt() {
    let script = fake_script("serve");
    let log = std::env::temp_dir().join(format!("harnessd-serve-{}.ndjson", std::process::id()));
    let _ = std::fs::remove_file(&log);

    let mut child = Command::new(env!("CARGO_BIN_EXE_harnessd"))
        .args(["serve", "--engine", "python3", "-u"])
        .arg(&script)
        .arg("--log")
        .arg(&log)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start harnessd");

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    // First prompt opens the thread, second one runs a turn.
    writeln!(
        stdin,
        r#"{{"id":1,"method":"Prompt","params":{{"text":"hi"}}}}"#
    )
    .unwrap();
    writeln!(
        stdin,
        r#"{{"id":2,"method":"Prompt","params":{{"text":"again"}}}}"#
    )
    .unwrap();
    stdin.flush().unwrap();
    drop(stdin); // EOF lets serve finish instead of blocking the reader forever

    let mut lines = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        lines.push(line);
        if lines.len() > 32 {
            break;
        }
    }
    let _ = child.wait();

    let parsed: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str(l.trim()).ok())
        .collect();
    assert!(
        parsed
            .iter()
            .any(|f| f["result"]["thread"]["id"] == "thr_fake"),
        "no thread reply: {lines:?}"
    );
    assert!(
        parsed.iter().any(|f| f["result"]["output"] == "hello"),
        "no prompt output: {lines:?}"
    );
    assert!(
        parsed
            .iter()
            .any(|f| f["method"] == "event" && f["params"]["kind"] == "text_delta"),
        "no text delta reached the client: {lines:?}"
    );
    assert!(
        parsed
            .iter()
            .any(|f| f["method"] == "event" && f["params"]["kind"] == "turn_end"),
        "turn never completed: {lines:?}"
    );
}

#[test]
fn orbit_dialect_end_to_end() {
    let script = fake_script("orbit");
    let log = std::env::temp_dir().join(format!("harnessd-orbit-{}.ndjson", std::process::id()));
    let _ = std::fs::remove_file(&log);

    let mut child = Command::new(env!("CARGO_BIN_EXE_harnessd"))
        .args(["serve", "--compat", "orbit", "--engine", "python3", "-u"])
        .arg(&script)
        .arg("--log")
        .arg(&log)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start harnessd");

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    // orbit sends its own shape: id + type + message.
    writeln!(stdin, r#"{{"id":"c1","type":"prompt","message":"hi"}}"#).unwrap();
    writeln!(stdin, r#"{{"id":"c2","type":"prompt","message":"again"}}"#).unwrap();
    stdin.flush().unwrap();
    drop(stdin);

    let mut lines = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        lines.push(line);
        if lines.len() > 32 {
            break;
        }
    }
    let _ = child.wait();

    let parsed: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str(l.trim()).ok())
        .collect();
    let responses: Vec<&Value> = parsed.iter().filter(|v| v["type"] == "response").collect();
    assert_eq!(responses.len(), 2, "one response per command: {lines:?}");
    assert_eq!(responses[0]["id"], "c1");
    assert_eq!(responses[0]["command"], "prompt");
    assert_eq!(responses[0]["success"], true);

    assert!(
        parsed.iter().any(
            |v| v["type"] == "message_update" && v["assistantMessageEvent"]["delta"] == "hello"
        ),
        "no streamed text in orbit's dialect: {lines:?}"
    );
    assert!(
        parsed.iter().any(|v| v["type"] == "agent_end"),
        "no agent_end: {lines:?}"
    );
}

/// The very first prompt maps to `thread/start`, not to a turn method, so
/// `is_streaming` is still false when `handle` returns; the text waits in
/// `pending_prompt` until the engine's `thread/started` notification. Skipping
/// the drain on `is_streaming` alone would strand that prompt forever — the
/// first message of every new session never ran.
#[test]
fn first_prompt_of_a_session_runs_its_turn() {
    // Events arrive after `handle` returns: only the drain can deliver them.
    let script = delayed_fake_script("first");
    let log = std::env::temp_dir().join(format!(
        "harnessd-first-{}-{}.ndjson",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut child = Command::new(env!("CARGO_BIN_EXE_harnessd"))
        .args(["serve", "--compat", "orbit", "--engine", "python3", "-u"])
        .arg(&script)
        .arg("--log")
        .arg(&log)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start harnessd");

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    // Exactly one prompt: no second command to accidentally pump the pending one.
    writeln!(stdin, r#"{{"id":"only","type":"prompt","message":"hi"}}"#).unwrap();
    stdin.flush().unwrap();
    drop(stdin);

    let mut lines = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        lines.push(line);
        if lines.len() > 80 {
            break;
        }
    }
    let _ = child.wait();
    let _ = std::fs::remove_file(&script);

    let parsed: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str(l.trim()).ok())
        .collect();
    assert!(
        parsed.iter().any(|v| v["type"] == "response"
            && v["id"] == "only"
            && v["data"]["thread"]["id"] == "thr_fake"),
        "no thread reply: {lines:?}"
    );
    assert!(
        parsed.iter().any(
            |v| v["type"] == "message_update" && v["assistantMessageEvent"]["delta"] == "hello"
        ),
        "the first prompt never ran: {lines:?}"
    );
    assert!(
        parsed.iter().any(|v| v["type"] == "agent_end"),
        "the first turn never closed: {lines:?}"
    );
}

/// A local slash command starts **no** engine turn. Draining it used to wait
/// for a terminal event that never comes: one late notification from the
/// previous turn flipped `saw_any` on, and the loop sat until
/// `HARNESSD_TURN_TIMEOUT`. Every command queued behind it starved — the
/// `/sop status` → `/sop run` pair timed out after 30s in the real app.
///
/// This fake engine deliberately emits a late, non-terminal notification after
/// each real turn, which is exactly what the HTTP/SSE transport does
/// (`turn.artifacts`, usage snapshots).
#[test]
fn local_commands_after_a_turn_do_not_wait_for_a_terminal_event() {
    const FAKE: &str = r#"
import json, sys, threading, time
def late():
    time.sleep(0.35)
    print(json.dumps({"method": "item/agentMessage/delta",
                      "params": {"delta": "late"}}), flush=True)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    m = json.loads(line)
    method = m.get("method")
    if method is None:
        continue
    mid = m.get("id")
    def reply(result):
        print(json.dumps({"id": mid, "result": result}), flush=True)
    if method == "initialize":
        reply({"serverInfo": {"name": "fake"}})
    elif method == "thread/start":
        reply({"thread": {"id": "thr_local"}})
    elif method in ("prompt/run", "prompt/request"):
        reply({"output": "hello", "model": "deepseek-flash", "events": []})
        print(json.dumps({"method": "turn/completed", "params": {}}), flush=True)
        threading.Thread(target=late, daemon=True).start()
    else:
        reply({})
"#;

    let root = std::env::temp_dir().join(format!(
        "harnessd-sop-local-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let ws = root.join("ws");
    let sessions = root.join("sessions");
    std::fs::create_dir_all(ws.join(".harness")).unwrap();
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(
        ws.join(".harness/sop.json"),
        serde_json::to_string(&json!({
            "id": "local",
            "name": "本地流程",
            "nodes": [
                {"id": "a", "name": "甲", "kind": {"type": "script", "command": "printf ok"}},
                {"id": "b", "name": "乙", "kind": {"type": "script", "command": "printf ok2"}}
            ],
            "edges": [{"from": "a", "to": "b"}]
        }))
        .unwrap(),
    )
    .unwrap();
    let script = root.join("fake.py");
    std::fs::write(&script, FAKE).unwrap();
    let log = root.join("bus.ndjson");

    let mut child = Command::new(env!("CARGO_BIN_EXE_harnessd"))
        .args(["serve", "--compat", "orbit", "--engine", "python3", "-u"])
        .arg(&script)
        .arg("--log")
        .arg(&log)
        .current_dir(&ws)
        .env("HARNESS_SESSIONS_DIR", &sessions)
        // Old behaviour waits this long per local command; the assertion below
        // is 2s, so the regression is unambiguous rather than timing-sensitive.
        .env("HARNESSD_TURN_TIMEOUT", "5")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start harnessd");

    let started = std::time::Instant::now();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    writeln!(stdin, r#"{{"id":"r1","type":"prompt","message":"hi"}}"#).unwrap();
    writeln!(
        stdin,
        r#"{{"id":"s1","type":"prompt","message":"/sop status"}}"#
    )
    .unwrap();
    writeln!(
        stdin,
        r#"{{"id":"s2","type":"prompt","message":"/sop run"}}"#
    )
    .unwrap();
    stdin.flush().unwrap();
    drop(stdin);

    let mut lines = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        lines.push(line);
        if lines.len() > 200 {
            break;
        }
    }
    let elapsed = started.elapsed();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&root);

    let parsed: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str(l.trim()).ok())
        .collect();
    let response = |id: &str| {
        parsed
            .iter()
            .find(|v| v["type"] == "response" && v["id"] == id)
            .cloned()
    };
    let status = response("s1").unwrap_or_else(|| panic!("no /sop status reply: {lines:?}"));
    assert_eq!(status["success"], true);
    assert!(status["data"]["output"]
        .as_str()
        .unwrap_or_default()
        .contains("本地流程"));
    let run = response("s2").unwrap_or_else(|| panic!("no /sop run reply: {lines:?}"));
    assert_eq!(run["success"], true);
    assert!(
        run["data"]["output"]
            .as_str()
            .unwrap_or_default()
            .contains("全部节点完成"),
        "run did not finish: {lines:?}"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "local commands waited {elapsed:?}; a local reply must not drain a turn"
    );
}

/// Goal mode must be usable from the existing composer: `/goal …` is a local
/// command, then the supervisor starts the first work turn itself. This drives
/// the same JSONL path Orbit uses.
#[test]
fn orbit_goal_command_sets_a_goal_and_starts_a_turn() {
    let script = fake_script("goal");
    let root = std::env::temp_dir().join(format!(
        "harnessd-goal-orbit-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let ws = root.join("ws");
    let sessions = root.join("sessions");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&sessions).unwrap();
    let log = root.join("bus.ndjson");

    let mut child = Command::new(env!("CARGO_BIN_EXE_harnessd"))
        .args(["serve", "--compat", "orbit", "--engine", "python3", "-u"])
        .arg(&script)
        .arg("--log")
        .arg(&log)
        .current_dir(&ws)
        .env("HARNESS_SESSIONS_DIR", &sessions)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start harnessd");

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    writeln!(
        stdin,
        r#"{{"id":"g1","type":"prompt","message":"/goal ship it"}}"#
    )
    .unwrap();
    stdin.flush().unwrap();
    drop(stdin);

    let mut lines = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        lines.push(line);
        if lines.len() > 80 {
            break;
        }
    }
    let _ = child.wait();
    let parsed: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str(l.trim()).ok())
        .collect();

    let response = parsed
        .iter()
        .find(|v| v["type"] == "response" && v["id"] == "g1")
        .expect("goal command has no response");
    assert_eq!(response["success"], true, "response: {response}");
    assert_eq!(response["data"]["goal"]["objective"], "ship it");
    assert!(
        parsed.iter().any(|v| v["type"] == "message_update"
            && v["assistantMessageEvent"]["delta"]
                .as_str()
                .unwrap_or_default()
                .contains("目标已设置")),
        "goal acknowledgement was not rendered: {lines:?}"
    );
    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(ws.join(".harness/goal.json")).unwrap())
            .unwrap();
    assert_eq!(stored["status"], "active");
    assert!(
        parsed.iter().any(|v| v["type"] == "agent_settled"),
        "goal turn never settled: {lines:?}"
    );
    std::fs::remove_dir_all(root).ok();
}
