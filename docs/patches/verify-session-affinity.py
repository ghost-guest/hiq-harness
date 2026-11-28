#!/usr/bin/env python3
"""端到端验证 Codewhale 引擎按 Runtime thread 注入 x-session-affinity。

用法：
    python3 docs/patches/verify-session-affinity.py \
        --engine /tmp/kh/codewhale/target/debug/codewhale

脚本会：
1. 起一个本地 capture server，记录上游请求收到的 x-session-affinity；
2. 用临时 CODEWHALE_HOME 起引擎，base_url 指向 capture server；
3. 建 T1/T2 两个线程，各发一条相同 prompt；T1 再发第二轮；
4. 断言 T1 两轮相同、T1 != T2。

退出码 0 表示通过。不依赖 hiq 仓库的其他脚本。
"""

from __future__ import annotations

import argparse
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
                "session_affinity": self.headers.get("x-session-affinity"),
                "model": body.get("model"),
                # Cache warm-up replays the real request with max_tokens=1.
                # It must not be counted as a user turn when checking that a
                # thread's affinity stays stable across turns.
                "max_tokens": body.get("max_tokens"),
                "message_count": len(body.get("messages", [])),
            }
        )
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        self.wfile.write(
            b'data: {"id":"chatcmpl-affinity","object":"chat.completion.chunk",'
            b'"choices":[{"index":0,"delta":{"role":"assistant","content":"ok"},'
            b'"finish_reason":null}]}\n\n'
        )
        self.wfile.write(
            b'data: {"id":"chatcmpl-affinity","object":"chat.completion.chunk",'
            b'"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],'
            b'"usage":{"prompt_tokens":10,"completion_tokens":1,"total_tokens":11}}\n\n'
        )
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
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.loads(resp.read() or b"{}")


def wait_health(base: str, child: subprocess.Popen, deadline: float) -> None:
    while time.time() < deadline:
        if child.poll() is not None:
            raise SystemExit(f"引擎提前退出，code={child.returncode}")
        try:
            with urllib.request.urlopen(base + "/health", timeout=1):
                return
        # A 1s read timeout is a retryable "not ready yet", not a failure:
        # right after a release build + packaged smoke the engine can take
        # longer than 1s to answer /health. The deadline still fails loudly.
        except (urllib.error.URLError, ConnectionError, TimeoutError):
            time.sleep(0.25)
    raise SystemExit("引擎健康检查超时")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", required=True)
    parser.add_argument("--capture-port", type=int, default=0)
    parser.add_argument("--engine-port", type=int, default=0)
    parser.add_argument("--home", default="")
    args = parser.parse_args()

    capture_port = args.capture_port or free_port()
    engine_port = args.engine_port or free_port()
    base = f"http://127.0.0.1:{engine_port}"
    temp_root = args.home or tempfile.mkdtemp(prefix="cw-affinity-")
    home = os.path.join(temp_root, "home")
    work = os.path.join(temp_root, "work")
    os.makedirs(home, exist_ok=True)
    os.makedirs(work, exist_ok=True)
    with open(os.path.join(home, "config.toml"), "w", encoding="utf-8") as fh:
        fh.write(
            "route_preferences_version = 1\n"
            'provider = "capture"\n\n'
            "[providers.capture]\n"
            'kind = "openai-compatible"\n'
            'model = "deepseek-v4.1-flash"\n'
            'api_key = "verify-only"\n'
            f'base_url = "http://127.0.0.1:{capture_port}/v1"\n'
            "context_window = 256000\n"
        )

    capture = ThreadingHTTPServer(("127.0.0.1", capture_port), CaptureHandler)
    threading.Thread(target=capture.serve_forever, daemon=True).start()

    env = os.environ.copy()
    env["CODEWHALE_HOME"] = home
    env["CODEWHALE_BASE_URL"] = f"http://127.0.0.1:{capture_port}/v1"
    log_path = os.path.join(temp_root, "engine.log")
    log = open(log_path, "w", encoding="utf-8")
    child = subprocess.Popen(
        [args.engine, "app-server", "--http", "--insecure-no-auth", "--port", str(engine_port)],
        env=env,
        stdout=log,
        stderr=subprocess.STDOUT,
    )
    try:
        # 45s was tight when this runs inside self-update, right after a full
        # release build and the packaged smoke test: the engine can spend
        # longer than that loading its catalog under memory pressure. 90s is
        # still bounded, and a real startup failure exits earlier via poll().
        wait_health(base, child, time.time() + 90)

        def new_thread() -> str:
            out = request(
                base,
                "POST",
                "/v1/threads",
                {
                    "workspace": work,
                    "mode": "agent",
                    "allow_shell": False,
                    "trust_mode": True,
                    "auto_approve": True,
                    "model_provider": "custom",
                    "model_provider_id": "capture",
                    "model": "deepseek-v4.1-flash",
                },
            )
            return out["id"]

        def turn(thread_id: str) -> None:
            request(
                base,
                "POST",
                f"/v1/threads/{thread_id}/turns",
                {"prompt": "same first prompt", "mode": "agent"},
            )

        t1 = new_thread()
        turn(t1)
        time.sleep(2)
        t2 = new_thread()
        turn(t2)
        time.sleep(2)
        turn(t1)
        time.sleep(3)
    finally:
        child.terminate()
        try:
            child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            child.kill()
        capture.shutdown()
        log.close()

    rows = [
        row
        for row in CAPTURED
        if row["path"].endswith("/chat/completions") and row["max_tokens"] != 1
    ]
    for row in rows:
        print(json.dumps(row, ensure_ascii=False))
    if len(rows) < 3:
        print(f"FAIL 只捕获到 {len(rows)} 个上游请求", file=sys.stderr)
        return 1
    affinities = [row["session_affinity"] for row in rows[:3]]
    if not affinities[0] or len(set(affinities)) != 2:
        print(f"FAIL affinity 不符合预期：{affinities}", file=sys.stderr)
        return 1
    if affinities[0] != affinities[2]:
        print(f"FAIL 同线程第二轮 affinity 漂移：{affinities}", file=sys.stderr)
        return 1
    print(
        f"PASS T1={affinities[0]} T2={affinities[1]} T1-second={affinities[2]}",
        file=sys.stderr,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
