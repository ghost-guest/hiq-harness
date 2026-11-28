#!/usr/bin/env python3
"""Byte-level prefix audit for the hiq / Codewhale cache layout.

The audit does not trust provider usage numbers. It captures the exact wire
bodies the engine sends and asserts the layout invariants from
`docs/CACHE-ARCHITECTURE.md`:

1. `system` bytes are identical across different workspaces.
2. The tool catalog bytes are identical across different workspaces.
3. Within one thread, turn N+1's messages start with turn N's messages
   verbatim (append-only history).
4. A session-context block exists as the first user message, after the
   system slot.

Exit code 0 means every invariant held.

Usage:
    python3 scripts/prefix-audit.py --engine /tmp/kh/codewhale/target/debug/codewhale
    python3 scripts/prefix-audit.py --turns 5 --workspaces 2 --keep
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

CAPTURED: list[dict] = []
SESSION_OPEN = '<codewhale:runtime_event kind="session_context"'
# Exact-replay warming (Octet `cache_warmer.rs`, pi `cache-warming.ts`) keeps
# the real messages and changes only the output cap, so `max_tokens` is the
# discriminator. The old synthetic tail is kept only for auditing old logs.
WARM_TAIL = "请只回复"


class CaptureHandler(BaseHTTPRequestHandler):
    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get("content-length", "0"))
        raw = self.rfile.read(length)
        try:
            body = json.loads(raw or b"{}")
        except json.JSONDecodeError:
            body = {}
        CAPTURED.append(
            {
                "path": self.path,
                "affinity": self.headers.get("x-session-affinity"),
                "body": body,
                "bytes": len(raw),
            }
        )
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        chunks = [
            {
                "id": "audit",
                "object": "chat.completion.chunk",
                "choices": [
                    {
                        "index": 0,
                        "delta": {"role": "assistant", "content": "ok"},
                        "finish_reason": None,
                    }
                ],
            },
            {
                "id": "audit",
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                "usage": {
                    "prompt_tokens": 100,
                    "completion_tokens": 1,
                    "total_tokens": 101,
                    "prompt_cache_hit_tokens": 0,
                    "prompt_cache_miss_tokens": 100,
                },
            },
        ]
        for chunk in chunks:
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")

    def log_message(self, *_args) -> None:
        pass


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def request(base: str, method: str, path: str, body: dict | None = None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(
        base + path,
        data=data,
        method=method,
        headers={"content-type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=120) as response:
        raw = response.read()
        try:
            return json.loads(raw or b"{}")
        except json.JSONDecodeError:
            return {}


def wait_health(base: str, child: subprocess.Popen, deadline: float) -> None:
    while time.time() < deadline:
        if child.poll() is not None:
            raise SystemExit(f"engine exited early: code={child.returncode}")
        try:
            urllib.request.urlopen(base + "/health", timeout=1)
            return
        except (urllib.error.URLError, ConnectionError):
            time.sleep(0.25)
    raise SystemExit("engine health check timed out")


def system_text(body: dict) -> str:
    messages = body.get("messages") or []
    if messages and messages[0].get("role") == "system":
        content = messages[0].get("content")
        if isinstance(content, str):
            return content
        if isinstance(content, list):
            return "\n".join(
                part.get("text", "") for part in content if isinstance(part, dict)
            )
    return ""


def tools_text(body: dict) -> str:
    return json.dumps(
        body.get("tools") or [],
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
    )


def sha(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()[:12]


def message_key(message: dict) -> str:
    return json.dumps(message, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def first_session_block(body: dict) -> str | None:
    for message in body.get("messages") or []:
        if message.get("role") != "user":
            continue
        content = message.get("content")
        text = content if isinstance(content, str) else json.dumps(content, ensure_ascii=False)
        if SESSION_OPEN in text:
            return text
        break
    return None


def last_user_text(body: dict) -> str:
    for message in reversed(body.get("messages") or []):
        if message.get("role") != "user":
            continue
        content = message.get("content")
        if isinstance(content, str):
            return content
        if isinstance(content, list):
            return "\n".join(
                part.get("text", "")
                for part in content
                if isinstance(part, dict) and part.get("type") == "text"
            )
    return ""


def workspace_scenario(root: str, index: int) -> str:
    path = os.path.join(root, f"work-{index}")
    os.makedirs(path, exist_ok=True)
    with open(os.path.join(path, "AGENTS.md"), "w", encoding="utf-8") as handle:
        handle.write(
            f"# Project {index}\n\nRule {index}: keep this workspace's bytes local.\n"
        )
    return path


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", default="/tmp/kh/codewhale/target/debug/codewhale")
    parser.add_argument("--workspaces", type=int, default=2)
    parser.add_argument("--turns", type=int, default=3)
    parser.add_argument("--keep", action="store_true")
    parser.add_argument("--json-out", default="")
    args = parser.parse_args()

    if not os.access(args.engine, os.X_OK):
        raise SystemExit(f"engine not executable: {args.engine}")

    capture_port = free_port()
    engine_port = free_port()
    base = f"http://127.0.0.1:{engine_port}"
    root = tempfile.mkdtemp(prefix="prefix-audit-")
    home = os.path.join(root, "home")
    os.makedirs(home, exist_ok=True)
    with open(os.path.join(home, "config.toml"), "w", encoding="utf-8") as handle:
        handle.write(
            "route_preferences_version = 1\n"
            'provider = "capture"\n\n'
            "[providers.capture]\n"
            'kind = "openai-compatible"\n'
            'model = "deepseek-v4.1-flash"\n'
            'api_key = "audit-only"\n'
            f'base_url = "http://127.0.0.1:{capture_port}/v1"\n'
            "context_window = 256000\n"
        )

    capture = ThreadingHTTPServer(("127.0.0.1", capture_port), CaptureHandler)
    threading.Thread(target=capture.serve_forever, daemon=True).start()

    env = os.environ.copy()
    env["CODEWHALE_HOME"] = home
    env["CODEWHALE_BASE_URL"] = f"http://127.0.0.1:{capture_port}/v1"
    env.setdefault("HIQ_CACHE_LAYOUT", "split")
    # The audit asserts the production shape, and production (run-hiq.sh)
    # prewarms explicitly. Without this the engine's opt-in prewarm stays off
    # and every "first real request" is cold by construction.
    env.setdefault("HIQ_CACHE_PREWARM", "on")
    log_path = os.path.join(root, "engine.log")
    log = open(log_path, "w", encoding="utf-8")
    child = subprocess.Popen(
        [
            args.engine,
            "app-server",
            "--http",
            "--insecure-no-auth",
            "--port",
            str(engine_port),
        ],
        env=env,
        stdout=log,
        stderr=subprocess.STDOUT,
    )

    try:
        wait_health(base, child, time.time() + 60)

        def new_thread(workspace: str) -> str:
            return request(
                base,
                "POST",
                "/v1/threads",
                {
                    "workspace": workspace,
                    "mode": "agent",
                    "allow_shell": False,
                    "trust_mode": True,
                    "auto_approve": True,
                    "model_provider": "custom",
                    "model_provider_id": "capture",
                    "model": "deepseek-v4.1-flash",
                },
            )["id"]

        def turn(thread_id: str, prompt: str) -> None:
            request(
                base,
                "POST",
                f"/v1/threads/{thread_id}/turns",
                {"prompt": prompt, "mode": "agent"},
            )
            time.sleep(1.5)

        threads: list[tuple[str, str]] = []
        for index in range(args.workspaces):
            workspace = workspace_scenario(root, index)
            thread_id = new_thread(workspace)
            threads.append((workspace, thread_id))
            for turn_index in range(args.turns):
                turn(thread_id, f"work-{index} turn-{turn_index}")
    finally:
        child.terminate()
        try:
            child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            child.kill()
        capture.shutdown()
        log.close()

    rows = [row for row in CAPTURED if row["path"].endswith("/chat/completions")]
    if not rows:
        print("FAIL: captured no upstream request", file=sys.stderr)
        return 1

    records = []
    for index, row in enumerate(rows):
        body = row["body"]
        system = system_text(body)
        tools = tools_text(body)
        session_block = first_session_block(body)
        records.append(
            {
                "index": index,
                "thread": row.get("affinity"),
                "system_hash": sha(system),
                "system_bytes": len(system),
                "tools_hash": sha(tools),
                "tools_bytes": len(tools),
                "session_bytes": len(session_block or ""),
                "messages": [message_key(m) for m in (body.get("messages") or [])][1:],
                "body_bytes": row["bytes"],
                "cache_key": body.get("prompt_cache_key"),
                "max_tokens": body.get("max_tokens"),
                "tool_choice": json.dumps(
                    body.get("tool_choice"), sort_keys=True, separators=(",", ":")
                ),
                "reasoning_effort": body.get("reasoning_effort"),
                "warm": body.get("max_tokens") == 1
                or WARM_TAIL in last_user_text(body),
            }
        )

    failures: list[str] = []

    # Invariant 1-2: every workspace shares the same global system + tools.
    global_pairs = {(r["system_hash"], r["tools_hash"]) for r in records}
    if len(global_pairs) != 1:
        failures.append(
            f"global system/tools drifted across workspaces: {sorted(global_pairs)}"
        )

    # Invariant 4: a session block is the first user message.
    if any(r["session_bytes"] == 0 for r in records):
        failures.append("some request has no session-context block")

    # Invariant 3: history is append-only per thread. An exact-replay warm has
    # the same messages as the real turn it precedes, which is a valid
    # (non-growing) extension; older synthetic-tail warms are skipped.
    by_thread: dict[str, list[dict]] = {}
    for record in records:
        by_thread.setdefault(record["thread"] or "unknown", []).append(record)
    for thread, thread_rows in by_thread.items():
        thread_rows.sort(key=lambda r: r["index"])
        for previous, current in zip(thread_rows, thread_rows[1:]):
            if current["messages"][: len(previous["messages"])] != previous["messages"]:
                failures.append(
                    f"thread {thread}: turn {current['index']} rewrote prior history"
                )

    real_records = [record for record in records if not record["warm"]]
    warm_records = [record for record in records if record["warm"]]

    # Invariant 5: a stable prefix key is sent, and it is the same across
    # workspaces. That is what lets a new session's warm read the G+T blocks
    # another session already wrote instead of starting cold.
    if any(not record["cache_key"] for record in real_records):
        failures.append("a real request carries no prompt_cache_key")
    keys = {record["cache_key"] for record in real_records if record["cache_key"]}
    if len(keys) > 1:
        failures.append(f"prefix key drifted across sessions: {sorted(keys)}")

    # Invariant 6: every thread warms before its first real request, replaying
    # the exact messages/tools/request shape. Only the output cap differs.
    for thread, thread_rows in by_thread.items():
        thread_rows.sort(key=lambda r: r["index"])
        real_rows = [row for row in thread_rows if not row["warm"]]
        if not real_rows:
            failures.append(f"thread {thread}: captured no real request")
            continue
        first_real = real_rows[0]
        warm = next(
            (
                row
                for row in thread_rows
                if row["warm"] and row["index"] < first_real["index"]
            ),
            None,
        )
        if warm is None:
            failures.append(f"thread {thread}: first real request was not warmed")
            continue
        if warm["cache_key"] != first_real["cache_key"]:
            failures.append(
                f"thread {thread}: warm key {warm['cache_key']} != real key "
                f"{first_real['cache_key']}"
            )
        if warm["tool_choice"] != first_real["tool_choice"]:
            failures.append(f"thread {thread}: warm tool_choice differs from real")
        if warm["reasoning_effort"] != first_real["reasoning_effort"]:
            failures.append(f"thread {thread}: warm reasoning_effort differs from real")
        if warm["max_tokens"] != 1:
            failures.append(
                f"thread {thread}: chat warm cap is {warm['max_tokens']}, expected 1"
            )
        if warm["messages"] != first_real["messages"]:
            failures.append(
                f"thread {thread}: warm is not an exact replay of the first real request"
            )

    payload = {
        "engine": args.engine,
        "requests": len(records),
        "workspaces": args.workspaces,
        "turns": args.turns,
        "warm_requests": len(warm_records),
        "records": records,
        "failures": failures,
        "root": root,
    }
    if args.json_out:
        with open(args.json_out, "w", encoding="utf-8") as handle:
            json.dump(payload, handle, ensure_ascii=False, indent=2)

    print(f"requests={len(records)} workspaces={args.workspaces} turns={args.turns}")
    for record in records:
        print(
            "  [{index}] thread={thread} system={system_hash}({system_bytes}B) "
            "tools={tools_hash}({tools_bytes}B) session={session_bytes}B "
            "messages={messages} key={cache_key} warm={warm} body={body_bytes}B".format(
                index=record["index"],
                thread=record["thread"],
                system_hash=record["system_hash"],
                system_bytes=record["system_bytes"],
                tools_hash=record["tools_hash"],
                tools_bytes=record["tools_bytes"],
                session_bytes=record["session_bytes"],
                messages=len(record["messages"]),
                cache_key=record["cache_key"],
                warm=record["warm"],
                body_bytes=record["body_bytes"],
            )
        )
    print(f"engine log: {log_path}")
    print(f"artifacts: {root}")

    if failures:
        for failure in failures:
            print(f"FAIL: {failure}", file=sys.stderr)
        if not args.keep:
            shutil.rmtree(root, ignore_errors=True)
        return 1

    print(
        "PASS: global system+tools stable; history append-only; session block present; "
        "prefix key shared across sessions; every thread warmed before its first turn"
    )
    if not args.keep:
        shutil.rmtree(root, ignore_errors=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
