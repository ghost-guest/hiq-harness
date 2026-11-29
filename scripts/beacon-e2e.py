#!/usr/bin/env python3
"""Real-model acceptance for HIQ's agent-beacon integration.

The test uses the packaged HIQ binaries, an isolated Dima daemon and an
isolated Beacon state directory. It asserts both the Go sidecar's JSONL event
chain and the model's ability to call a Beacon MCP tool during a real turn.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent
DEFAULT_APP = Path.home() / "Applications" / "HIQ.app"


def read_jsonl(path: Path) -> list[dict]:
    if not path.exists():
        return []
    return [
        json.loads(line)
        for line in path.read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]


class Bridge:
    def __init__(self, binary: Path, env: dict[str, str], cwd: Path):
        self.proc = subprocess.Popen(
            [str(binary), "--mode", "rpc"],
            cwd=cwd,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self.messages: list[dict] = []
        self.stderr: list[str] = []
        self.next_id = 0
        import threading

        self._threading = threading
        threading.Thread(target=self._read_stdout, daemon=True).start()
        threading.Thread(target=self._read_stderr, daemon=True).start()

    def _read_stdout(self) -> None:
        assert self.proc.stdout is not None
        for line in self.proc.stdout:
            try:
                self.messages.append(json.loads(line))
            except json.JSONDecodeError:
                continue

    def _read_stderr(self) -> None:
        assert self.proc.stderr is not None
        for line in self.proc.stderr:
            self.stderr.append(line.rstrip())

    def request(self, command: dict, timeout: float = 600) -> dict:
        self.next_id += 1
        request_id = str(self.next_id)
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps({"id": request_id, **command}) + "\n")
        self.proc.stdin.flush()
        deadline = time.time() + timeout
        while time.time() < deadline:
            for message in self.messages:
                if (
                    message.get("type") == "response"
                    and str(message.get("id")) == request_id
                ):
                    return message
            if self.proc.poll() is not None:
                raise RuntimeError(
                    "bridge exited:\n" + "\n".join(self.stderr[-80:])
                )
            time.sleep(0.05)
        raise TimeoutError(f"bridge response timed out: {command}")

    def wait_type(self, event_type: str, timeout: float = 600) -> dict:
        deadline = time.time() + timeout
        while time.time() < deadline:
            for message in self.messages:
                if message.get("type") == event_type:
                    return message
            if self.proc.poll() is not None:
                raise RuntimeError(
                    f"bridge exited waiting for {event_type}:\n"
                    + "\n".join(self.stderr[-80:])
                )
            time.sleep(0.05)
        raise TimeoutError(f"bridge event timed out: {event_type}")

    def close(self) -> None:
        if self.proc.stdin is not None:
            self.proc.stdin.close()
        try:
            self.proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=3)


def main() -> int:
    app = Path(os.environ.get("HIQ_APP", DEFAULT_APP))
    bridge_bin = app / "Contents/Resources/bin/dima-bridge"
    bindir = bridge_bin.parent
    for binary in ("dima-bridge", "dimcode", "hiq-beacon", "beacon", "beacon-hooks"):
        if not (bindir / binary).is_file():
            raise SystemExit(f"missing packaged binary: {bindir / binary}")

    work = Path(tempfile.mkdtemp(prefix="hiq-beacon-e2e."))
    home = work / "home"
    dim_root = work / "dim-root"
    dim_home = work / "dim-home"
    beacon_home = work / "beacon"
    workspace = work / "workspace"
    for directory in (home, dim_root, dim_home, beacon_home, workspace):
        directory.mkdir(parents=True, exist_ok=True)
    access_file = work / "access.json"
    access_file.write_text('{"mode":"full-access"}\n', encoding="utf-8")
    beacon_log = beacon_home / "runtime.jsonl"

    env = os.environ.copy()
    env.update(
        {
            "HIQ_HOME": str(home),
            "HIQ_DIM_ROOT": str(dim_root),
            "HIQ_DIM_HOME": str(dim_home),
            "HIQ_DIM_SOCKET": str(dim_root / "daemon.sock"),
            "HIQ_DIM_BIN": str(bindir / "dimcode"),
            "HIQ_DIM_MODEL_CONFIG": str(ROOT / "resources" / "dima-models.json"),
            "HIQ_DIM_RPC_TIMEOUT_SECS": "600",
            "HIQ_ACCESS_FILE": str(access_file),
            "HIQ_BEACON_HOME": str(beacon_home),
            "HIQ_BEACON_LOG": str(beacon_log),
            "DIM_USER_AGENT": "hiq/beacon-e2e",
        }
    )

    bridge = Bridge(bridge_bin, env, workspace)
    try:
        created = bridge.request({"type": "new_session"})
        if not created.get("success"):
            raise RuntimeError(f"new_session failed: {created}")
        session_id = created["data"]["sessionId"]
        bridge.messages.clear()

        prompt = (
            "这是 HIQ 的 Beacon 集成验收。必须真实调用工具，不要只回复文字：\n"
            "1. 调用 bash/exec 工具，运行 `printf 'beacon-e2e'`；\n"
            "2. 调用 Beacon MCP 的 get_memory_context 工具，参数 task 设为 "
            "`beacon-e2e`；\n"
            "完成后只回复 `BEACON-E2E-OK`。"
        )
        response = bridge.request({"type": "prompt", "message": prompt})
        if not response.get("success"):
            raise RuntimeError(f"prompt failed: {response}")
        bridge.wait_type("agent_settled", timeout=600)
        messages = list(bridge.messages)
        text = "".join(
            delta.get("assistantMessageEvent", {}).get("delta", "")
            for message in messages
            if message.get("type") == "message_update"
            for delta in [message]
            if delta.get("assistantMessageEvent", {}).get("type") == "text_delta"
        )
        if "BEACON-E2E-OK" not in text:
            raise AssertionError(f"unexpected assistant text: {text!r}")

        # Dima has no bridge "quit" request. A replacement session emits the
        # same session_shutdown fact the desktop emits when switching threads.
        replacement = bridge.request({"type": "new_session"})
        if not replacement.get("success"):
            raise RuntimeError(f"replacement new_session failed: {replacement}")
        deadline = time.time() + 10
        while time.time() < deadline:
            if any(
                row.get("session", {}).get("id") == session_id
                and row.get("event", {}).get("action") == "session.ended"
                for row in read_jsonl(beacon_log)
            ):
                break
            time.sleep(0.1)
    finally:
        bridge.close()

    tool_starts = [
        message for message in messages if message.get("type") == "tool_execution_start"
    ]
    bash_calls = [
        message
        for message in tool_starts
        if "beacon-e2e" in json.dumps(message.get("args", {}), ensure_ascii=False)
    ]
    beacon_calls = [
        message
        for message in tool_starts
        if '"task"' in json.dumps(message.get("args", {}), ensure_ascii=False)
        and "beacon-e2e"
        in json.dumps(message.get("args", {}), ensure_ascii=False)
    ]
    if not bash_calls:
        raise AssertionError(f"no bash call carrying beacon-e2e: {tool_starts}")
    if not beacon_calls:
        raise AssertionError(f"no Beacon get_memory_context call: {tool_starts}")

    events = [
        row
        for row in read_jsonl(beacon_log)
        if row.get("session", {}).get("id") == session_id
    ]
    actions = {row.get("event", {}).get("action") for row in events}
    required = {
        "session.started",
        "prompt.submitted",
        "tool.invoked",
        "token.usage",
        "session.ended",
    }
    missing = required - actions
    if missing:
        raise AssertionError(f"missing Beacon actions {sorted(missing)}; got {sorted(actions)}")

    print(
        json.dumps(
            {
                "session_id": session_id,
                "beacon_log": str(beacon_log),
                "actions": sorted(action for action in actions if action),
                "tool_calls": [message.get("toolName") for message in tool_starts],
            },
            ensure_ascii=False,
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
